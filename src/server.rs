//! Public A2A boundary. Hydra query and submission methods stay inside the service.
use std::sync::{Arc, Mutex};

use crate::{
    HydraClient,
    agent_api::{discovery_router, request_router},
    identity::IdentitySessions,
    signing::SigningNetwork,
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

pub fn router_with_a2a(
    client: HydraClient,
    endpoint_url: &str,
    trade_store: Arc<Mutex<TradeStore>>,
) -> Result<Router, String> {
    router_with_signing(
        client,
        endpoint_url,
        None,
        trade_store,
        SigningNetwork::Preview,
    )
}

pub fn router_with_signing(
    client: HydraClient,
    endpoint_url: &str,
    signing: Option<crate::signing::SigningSession>,
    trade_store: Arc<Mutex<TradeStore>>,
    network: SigningNetwork,
) -> Result<Router, String> {
    let identities = IdentitySessions::new(endpoint_url, network)?;
    let onboarding = identities.router();
    let browser = signing
        .as_ref()
        .map(|session| session.router(client.clone()));
    let agents = discovery_router(endpoint_url, signing.is_some())
        .merge(request_router(client, signing, trade_store, identities))
        .layer(middleware::from_fn(agent_boundary));
    let app = agents.merge(onboarding);
    Ok(match browser {
        Some(browser) => app.merge(browser),
        None => app,
    })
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
