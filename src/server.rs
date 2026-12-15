//! Public A2A boundary. Hydra query and submission methods stay inside the service.
use std::{
    future::{Future, IntoFuture},
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::{
    HydraClient,
    agent_api::{discovery_router, request_router},
    config::{Network, ServiceEndpoint},
    identity::IdentitySessions,
    signing::{ShutdownOutcome, SigningSession},
    trade_store::TradeStore,
};
use axum::{
    Json, Router,
    extract::Request,
    http::{Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use serde_json::json;
use tokio::{net::TcpListener, sync::oneshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpShutdownOutcome {
    Drained,
    TimedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShutdownReport {
    pub http: HttpShutdownOutcome,
    pub submission: ShutdownOutcome,
}

/// Owns one adapter's long-lived dependencies independently of its HTTP routers.
pub struct Adapter {
    client: HydraClient,
    endpoint: ServiceEndpoint,
    signing: Option<SigningSession>,
    trades: Arc<Mutex<TradeStore>>,
    identities: IdentitySessions,
}

impl Adapter {
    pub fn new(
        client: HydraClient,
        endpoint_url: &str,
        signing: Option<SigningSession>,
        trades: Arc<Mutex<TradeStore>>,
        network: Network,
    ) -> Result<Self, String> {
        let endpoint = ServiceEndpoint::parse(endpoint_url)?;
        let identities = IdentitySessions::new(endpoint.base_url(), network)?;
        Ok(Self {
            client,
            endpoint,
            signing,
            trades,
            identities,
        })
    }

    /// Router recreation retains identity, trade and signing state.
    pub fn router(&self) -> Router {
        let onboarding = self.identities.router();
        let browser = self
            .signing
            .as_ref()
            .map(|session| session.router(self.client.clone()));
        let agents = discovery_router(self.endpoint.base_url(), self.signing.is_some())
            .merge(request_router(
                self.client.clone(),
                self.signing.clone(),
                Arc::clone(&self.trades),
                self.identities.clone(),
            ))
            .layer(middleware::from_fn(agent_boundary));
        let app = agents.merge(onboarding);
        match browser {
            Some(browser) => app.merge(browser),
            None => app,
        }
    }

    /// Serve until signalled, then stop admission and drain HTTP and submission
    /// work concurrently. The two timeouts start at shutdown, not in sequence.
    ///
    /// On an HTTP timeout, this stops waiting for Axum's accepted connections;
    /// callers that retain the runtime must account for those connection tasks.
    /// Signing admission is closed and its tracked submission is drained before
    /// returning, regardless of whether HTTP requests complete.
    pub async fn serve<F>(
        &self,
        listener: TcpListener,
        shutdown: F,
        http_timeout: Duration,
        submission_timeout: Duration,
    ) -> io::Result<ShutdownReport>
    where
        F: Future<Output = ()>,
    {
        let (stop_http, stopped) = oneshot::channel();
        let server = axum::serve(listener, self.router())
            .with_graceful_shutdown(async move {
                let _ = stopped.await;
            })
            .into_future();
        tokio::pin!(server, shutdown);

        tokio::select! {
            () = &mut shutdown => {}
            result = &mut server => {
                let submission = self.shutdown(submission_timeout).await;
                result?;
                return Ok(ShutdownReport { http: HttpShutdownOutcome::Drained, submission });
            }
        }
        let _ = stop_http.send(());
        let http = async {
            match tokio::time::timeout(http_timeout, &mut server).await {
                Ok(result) => result.map(|()| HttpShutdownOutcome::Drained),
                Err(_) => Ok(HttpShutdownOutcome::TimedOut),
            }
        };
        let (http, submission) = tokio::join!(http, self.shutdown(submission_timeout));
        Ok(ShutdownReport {
            http: http?,
            submission,
        })
    }

    /// Close signing admission and drain its job before dropping the runtime.
    pub async fn shutdown(&self, timeout: Duration) -> ShutdownOutcome {
        match &self.signing {
            Some(signing) => signing.shutdown(timeout).await,
            None => ShutdownOutcome::Drained,
        }
    }
}

pub fn router_with_a2a(
    client: HydraClient,
    endpoint_url: &str,
    trade_store: Arc<Mutex<TradeStore>>,
) -> Result<Router, String> {
    router_with_signing(client, endpoint_url, None, trade_store, Network::Preview)
}

pub fn router_with_signing(
    client: HydraClient,
    endpoint_url: &str,
    signing: Option<SigningSession>,
    trade_store: Arc<Mutex<TradeStore>>,
    network: Network,
) -> Result<Router, String> {
    Ok(Adapter::new(client, endpoint_url, signing, trade_store, network)?.router())
}

async fn agent_boundary(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let allowed = match path {
        "/.well-known/agent-card.json" => "GET, HEAD",
        "/message:send" => "POST",
        _ => return error_response(StatusCode::NOT_FOUND, "not_found", "route not found"),
    };
    let method_allowed = match path {
        "/.well-known/agent-card.json" => matches!(*request.method(), Method::GET | Method::HEAD),
        _ => request.method() == Method::POST,
    };
    if !method_allowed {
        let mut response = error_response(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            "method not allowed",
        );
        response
            .headers_mut()
            .insert(header::ALLOW, allowed.parse().unwrap());
        return response;
    }
    if request.uri().query().is_some() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "query parameters are not supported; use A2A headers and message data",
        );
    }
    let discovery = path == "/.well-known/agent-card.json";
    let mut response = next.run(request).await;
    if !discovery {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    }
    response
}

fn error_response(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error": {"code": code, "message": message}})),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HydraConfig;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn stalled_request_body_cannot_block_adapter_shutdown() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let adapter = Adapter::new(
            HydraClient::new(HydraConfig {
                node_url: "http://127.0.0.1:1".into(),
            })
            .unwrap(),
            &format!("http://{address}"),
            None,
            Arc::new(Mutex::new(TradeStore::default())),
            Network::Preview,
        )
        .unwrap();
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(async move {
            adapter
                .serve(
                    listener,
                    async move {
                        let _ = stopped.await;
                    },
                    Duration::from_millis(25),
                    Duration::from_millis(25),
                )
                .await
        });
        let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
        client
            .write_all(
                format!(
                    "POST /message:send HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/a2a+json\r\nA2A-Version: 1.0\r\nContent-Length: 1000\r\nExpect: 100-continue\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        // Receiving 100 Continue proves the handler is waiting for this body,
        // rather than racing shutdown before the connection has been accepted.
        let mut interim = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !interim.ends_with(b"\r\n\r\n") {
                interim.push(client.read_u8().await.unwrap());
            }
        })
        .await
        .unwrap();
        assert!(
            String::from_utf8(interim)
                .unwrap()
                .starts_with("HTTP/1.1 100")
        );
        stop.send(()).unwrap();
        let report = tokio::time::timeout(Duration::from_secs(1), server)
            .await
            .expect("stalled HTTP body prevented bounded shutdown")
            .unwrap()
            .unwrap();
        assert_eq!(report.http, HttpShutdownOutcome::TimedOut);
        assert_eq!(report.submission, ShutdownOutcome::Drained);
        drop(client);
    }
}
