use axum::{Json, Router, routing::post};
use hydra_adapter::{
    HttpOptions, HydraClient, HydraConfig, TradeStore, server,
    signing::{PreparedSigningRequest, SigningSession},
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpListener, task::JoinHandle};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/signing.json")).unwrap()
}

struct Running {
    url: String,
    task: JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(app: Router) -> Running {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Running { url, task }
}

async fn setup(
    target: Value,
    reply_status: u16,
    reply: Value,
) -> (Running, Running, SigningSession, Arc<Mutex<Vec<Value>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let capture = calls.clone();
    let upstream = serve(
        Router::new()
            .route(
                "/cardano-transaction",
                post(move |Json(body): Json<Value>| {
                    let calls = capture.clone();
                    let reply = reply.clone();
                    async move {
                        calls.lock().unwrap().push(body);
                        (
                            axum::http::StatusCode::from_u16(reply_status).unwrap(),
                            Json(reply),
                        )
                    }
                }),
            )
            .route(
                "/head",
                axum::routing::get(|| async { Json(json!({"tag":"Idle"})) }),
            ),
    )
    .await;
    let client = HydraClient::with_options(
        HydraConfig {
            node_url: upstream.url.clone(),
        },
        HttpOptions {
            timeout: Duration::from_secs(1),
            ..Default::default()
        },
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let request: PreparedSigningRequest = serde_json::from_value(json!({"cborHex":fixture()["cborHex"], "network":"preview", "target":target, "expectedSigners":[fixture()["signerHashes"][0]]})).unwrap();
    let session = SigningSession::new(request, &url, Duration::from_secs(60)).unwrap();
    let trade_store = Arc::new(Mutex::new(TradeStore::default()));
    let app = server::router_with_signing(
        client,
        &url,
        Some(session.clone()),
        trade_store,
        hydra_adapter::signing::SigningNetwork::Preview,
    )
    .unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (upstream, Running { url, task }, session, calls)
}

async fn finished(session: &SigningSession) -> Value {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let status = session.status();
            if status["phase"] == "finished" {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn signing_http_validates_origin_body_and_signature_then_submits_l1_once() {
    let (_upstream, app, session, calls) = setup(
        json!({"layer":"l1"}),
        200,
        json!({"tag":"TransactionSubmitted"}),
    )
    .await;
    let http = reqwest::Client::new();
    let link = session.status()["signingLinks"][0]["url"]
        .as_str()
        .unwrap()
        .to_owned();
    for asset in [
        "",
        "request",
        "app.js",
        "api.js",
        "signer.js",
        "csl.js",
        "csl.wasm",
        "worker.js",
        "style.css",
        "license.txt",
    ] {
        let response = http.get(format!("{link}{asset}")).send().await.unwrap();
        assert_eq!(response.status(), 200, "{asset}");
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(response.headers()["referrer-policy"], "no-referrer");
        assert!(response.headers().contains_key("content-security-policy"));
    }
    assert_eq!(
        http.get(format!("{link}identity.js"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let endpoint = format!("{link}request");
    assert_eq!(
        http.post(&endpoint)
            .json(&json!({"cborHex":fixture()["signedA"]}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    for body in [
        json!({"cborHex":fixture()["signedOther"]}),
        json!({"cborHex":fixture()["signedA"],"target":{"layer":"l2"}}),
    ] {
        assert!(
            http.post(&endpoint)
                .header("origin", &app.url)
                .json(&body)
                .send()
                .await
                .unwrap()
                .status()
                .is_client_error()
        );
    }
    assert!(calls.lock().unwrap().is_empty());
    let submit = || {
        http.post(&endpoint)
            .header("origin", &app.url)
            .json(&json!({"cborHex":fixture()["signedA"]}))
            .send()
    };
    let (a, b) = tokio::join!(submit(), submit());
    let statuses = [a.unwrap().status().as_u16(), b.unwrap().status().as_u16()];
    assert!(statuses.contains(&202));
    assert!(statuses.contains(&410));
    assert_eq!(
        finished(&session).await["outcome"]["status"],
        "submittedToL1"
    );
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert_eq!(calls.lock().unwrap()[0]["type"], "Tx ConwayEra");
    for asset in ["", "request", "csl.wasm"] {
        assert_eq!(
            http.get(format!("{link}{asset}"))
                .send()
                .await
                .unwrap()
                .status(),
            410
        );
    }
    for route in [
        "/v1/transactions",
        "/transaction",
        "/signing/nope/",
        "/signing/new",
    ] {
        assert_eq!(
            http.get(format!("{}{route}", app.url))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
    }
}

#[tokio::test]
async fn a2a_exposes_only_prepared_links_and_read_only_status() {
    let (_upstream, app, session, _) = setup(
        json!({"layer":"l1"}),
        200,
        json!({"tag":"TransactionSubmitted"}),
    )
    .await;
    let http = reqwest::Client::new();
    let message = |data| json!({"message":{"messageId":"signing-test", "role":"ROLE_USER", "parts":[{"data":data}]}});
    let response: Value = http
        .post(format!("{}/message:send", app.url))
        .header("A2A-Version", "1.0")
        .header("content-type", "application/a2a+json")
        .json(&message(json!({"operation":"signing-status"})))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        response["message"]["parts"][0]["data"]["signingLinks"],
        session.status()["signingLinks"]
    );
    assert!(
        http.post(format!("{}/message:send", app.url))
            .header("A2A-Version", "1.0")
            .header("content-type", "application/a2a+json")
            .json(&message(
                json!({"operation":"signing-status","cborHex":fixture()["cborHex"]})
            ))
            .send()
            .await
            .unwrap()
            .status()
            .is_client_error()
    );
}

#[tokio::test]
async fn l1_unknown_and_rejection_are_not_reported_as_confirmation() {
    for (status, reply, expected) in [
        (400, json!({"tag":"FailedToPostTx"}), "rejected"),
        (200, json!({"unexpected":true}), "unknown"),
        (503, json!({}), "unknown"),
    ] {
        let (_upstream, app, session, calls) = setup(json!({"layer":"l1"}), status, reply).await;
        let link = session.status()["signingLinks"][0]["url"]
            .as_str()
            .unwrap()
            .to_owned();
        reqwest::Client::new()
            .post(format!("{link}request"))
            .header("origin", app.url.clone())
            .json(&json!({"cborHex":fixture()["signedA"]}))
            .send()
            .await
            .unwrap();
        assert_eq!(finished(&session).await["outcome"]["status"], expected);
        assert_eq!(calls.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn l2_head_mismatch_does_not_submit_to_either_layer() {
    let (_upstream, app, session, calls) = setup(
        json!({"layer":"l2","headId":"ab".repeat(28)}),
        200,
        json!({"tag":"TransactionSubmitted"}),
    )
    .await;
    let link = session.status()["signingLinks"][0]["url"]
        .as_str()
        .unwrap()
        .to_owned();
    reqwest::Client::new()
        .post(format!("{link}request"))
        .header("origin", app.url.clone())
        .json(&json!({"cborHex":fixture()["signedA"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        finished(&session).await["outcome"]["status"],
        "notSubmitted"
    );
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn completed_l2_request_uses_newtx_http_and_reports_confirmation() {
    use futures_util::{SinkExt, StreamExt};
    use tokio::net::TcpStream;
    use tokio_tungstenite::{accept_async, tungstenite::Message};
    let calls = Arc::new(Mutex::new(Vec::<Value>::new()));
    let capture = calls.clone();
    let backend = serve(
        Router::new()
            .route(
                "/head",
                axum::routing::get(|| async {
                    Json(json!({"tag":"Open","contents":{"headId":"ab".repeat(28)}}))
                }),
            )
            .route(
                "/transaction",
                post(move |Json(body): Json<Value>| {
                    let calls = capture.clone();
                    async move {
                        calls.lock().unwrap().push(body);
                        Json(json!({"tag":"SubmitTxConfirmed","snapshotNumber":42}))
                    }
                }),
            ),
    )
    .await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let node_url = format!("http://{}", listener.local_addr().unwrap());
    let destination = backend.url.trim_start_matches("http://").to_owned();
    let proxy = Running {
        url: node_url.clone(),
        task: tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let destination = destination.clone();
                connections.spawn(async move {
                let mut bytes=[0;8192];
                let websocket=loop {
                    let n=socket.peek(&mut bytes).await.unwrap();
                    if n==0 {return;}
                    let header=String::from_utf8_lossy(&bytes[..n]).to_lowercase();
                    if header.contains("\r\n\r\n") {break header.contains("upgrade: websocket");}
                    tokio::task::yield_now().await;
                };
                if websocket {
                    let mut ws=accept_async(socket).await.unwrap();
                    ws.send(Message::Text(json!({"tag":"Greetings","headStatus":"Open","hydraHeadId":"ab".repeat(28)}).to_string().into())).await.unwrap();
                    while ws.next().await.is_some() {}
                } else {
                    let mut upstream=TcpStream::connect(destination).await.unwrap();
                    let _=tokio::io::copy_bidirectional(&mut socket,&mut upstream).await;
                }
            });
            }
        }),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let manifest=serde_json::from_value(json!({"cborHex":fixture()["cborHex"],"network":"preview","target":{"layer":"l2","headId":"ab".repeat(28)},"expectedSigners":[fixture()["signerHashes"][0]]})).unwrap();
    let session = SigningSession::new(manifest, &url, Duration::from_secs(60)).unwrap();
    let client = HydraClient::new(HydraConfig {
        node_url: proxy.url.clone(),
    })
    .unwrap();
    let trade_store = Arc::new(Mutex::new(TradeStore::default()));
    let app = server::router_with_signing(
        client,
        &url,
        Some(session.clone()),
        trade_store,
        hydra_adapter::signing::SigningNetwork::Preview,
    )
    .unwrap();
    let _running = Running {
        url: url.clone(),
        task: tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }),
    };
    let link = session.status()["signingLinks"][0]["url"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        reqwest::Client::new()
            .post(format!("{link}request"))
            .header("origin", url)
            .json(&json!({"cborHex":fixture()["signedA"]}))
            .send()
            .await
            .unwrap()
            .status(),
        202
    );
    let outcome = finished(&session).await;
    assert_eq!(outcome["outcome"]["status"], "confirmed");
    assert_eq!(outcome["outcome"]["snapshotNumber"], "42");
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert_eq!(calls.lock().unwrap()[0]["type"], "Tx ConwayEra");
}
