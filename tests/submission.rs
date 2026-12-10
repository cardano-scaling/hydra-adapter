use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::{Request, State},
    response::Response,
};
use futures_util::{SinkExt, StreamExt};
use hydra_adapter::{HeadId, HttpOptions, HydraClient, HydraConfig, QueryError, server};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Notify,
    task::{JoinHandle, JoinSet},
};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{Message, handshake::server::Request as WebSocketRequest},
};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/http/transaction.json")).unwrap()
}
fn request() -> Value {
    json!({"headId":"ab".repeat(28), "cborHex":fixture()["cborHex"]})
}
fn open_head() -> Value {
    json!({"tag":"Open", "contents":{"headId":"ab".repeat(28)}})
}
#[derive(Clone)]
struct Reply {
    status: u16,
    body: String,
    delay: Duration,
    broken_body: bool,
}
impl Reply {
    fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            body: value.to_string(),
            delay: Duration::ZERO,
            broken_body: false,
        }
    }
}
#[derive(Clone)]
struct Mock {
    head: Arc<Mutex<Reply>>,
    reply: Arc<Mutex<Reply>>,
    calls: Arc<Mutex<Vec<(String, String, Value)>>>,
    post_received: Arc<Notify>,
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
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    Running { url, task }
}
async fn handler(State(mock): State<Mock>, request: Request) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    assert_eq!(request.headers()["accept"], "application/json");
    let body = to_bytes(request.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    let value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap()
    };
    mock.calls
        .lock()
        .unwrap()
        .push((method.clone(), path.clone(), value));
    let reply = if path == "/prefix/head" && method == "GET" {
        mock.head.lock().unwrap().clone()
    } else if path == "/prefix/transaction" && method == "POST" {
        mock.post_received.notify_one();
        mock.reply.lock().unwrap().clone()
    } else {
        panic!("unexpected upstream request: {method} {path}")
    };
    tokio::time::sleep(reply.delay).await;
    let body = if reply.broken_body {
        Body::from_stream(futures_util::stream::once(async {
            Err::<Bytes, _>(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "simulated disconnect",
            ))
        }))
    } else {
        Body::from(reply.body)
    };
    Response::builder()
        .status(reply.status)
        .header("content-type", "application/json")
        .header("location", "/prefix/transaction")
        .body(body)
        .unwrap()
}
async fn setup(options: HttpOptions) -> (Mock, Running, Running) {
    let mock = Mock {
        head: Arc::new(Mutex::new(Reply::json(200, open_head()))),
        reply: Arc::new(Mutex::new(Reply::json(
            202,
            json!({"tag":"SubmitTxSubmitted"}),
        ))),
        calls: Arc::default(),
        post_received: Arc::default(),
    };
    let upstream = serve(Router::new().fallback(handler).with_state(mock.clone())).await;
    let client = HydraClient::with_options(
        HydraConfig {
            node_url: format!("{}/prefix", upstream.url),
        },
        options,
    )
    .unwrap();
    let app = serve(server::router(client)).await;
    (mock, upstream, app)
}
async fn post(app: &Running, body: Value) -> (u16, Value) {
    let response = reqwest::Client::new()
        .post(format!("{}/v1/transactions", app.url))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    (response.status().as_u16(), response.json().await.unwrap())
}
fn post_count(mock: &Mock) -> usize {
    mock.calls
        .lock()
        .unwrap()
        .iter()
        .filter(|x| x.0 == "POST")
        .count()
}

// Share one port between the existing HTTP mock and a scripted WebSocket.
async fn serve_observed(
    upstream: &Running,
    mock: &Mock,
    accepted: bool,
    disconnect: bool,
) -> Running {
    let events = if accepted {
        vec![text(json!({
            "tag": "TxValid",
            "headId": "ab".repeat(28),
            "transactionId": fixture()["txId"],
        }))]
    } else {
        vec![]
    };
    serve_scripted(
        upstream,
        mock,
        ObserverScript {
            events,
            disconnect,
            ..Default::default()
        },
    )
    .await
}

fn text(value: Value) -> Message {
    Message::Text(value.to_string().into())
}

fn confirmed_snapshot(number: u64) -> Value {
    json!({
        "tag": "SnapshotConfirmed",
        "headId": "ab".repeat(28),
        "snapshot": {
            "number": number,
            "confirmed": [{"txId": fixture()["txId"]}],
        },
    })
}

#[derive(Clone)]
struct ObserverScript {
    greeting: Option<Message>,
    events: Vec<Message>,
    event_delay: Duration,
    disconnect: bool,
}

impl Default for ObserverScript {
    fn default() -> Self {
        Self {
            greeting: Some(text(json!({
                "tag": "Greetings",
                "headStatus": "Open",
                "hydraHeadId": "ab".repeat(28),
            }))),
            events: vec![],
            event_delay: Duration::ZERO,
            disconnect: false,
        }
    }
}

async fn serve_scripted(upstream: &Running, mock: &Mock, script: ObserverScript) -> Running {
    let backend = upstream.url.strip_prefix("http://").unwrap().to_owned();
    let post_received = mock.post_received.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                connection = listener.accept() => {
                    let (mut stream, _) = connection.unwrap();
                    let backend = backend.clone();
                    let post_received = post_received.clone();
                    let script = script.clone();
                    connections.spawn(async move {
                        let mut prefix = [0; 4096];
                        let websocket = loop {
                            let n = stream.peek(&mut prefix).await.unwrap();
                            assert!(n > 0, "connection closed before request");
                            if prefix[..n].windows(2).any(|bytes| bytes == b"\r\n") {
                                break prefix[..n].starts_with(b"GET /prefix/?");
                            }
                            tokio::task::yield_now().await;
                        };
                        if !websocket {
                            let mut target = TcpStream::connect(backend).await.unwrap();
                            let _ = tokio::io::copy_bidirectional(&mut stream, &mut target).await;
                            return;
                        }

                        let mut socket = accept_hdr_async(stream, |request: &WebSocketRequest, response| {
                            assert_eq!(request.uri().path(), "/prefix/");
                            assert_eq!(request.uri().query(), Some("history=no&snapshot-utxo=no&encoding=json"));
                            Ok(response)
                        }).await.unwrap();
                        if let Some(greeting) = script.greeting {
                            socket.send(greeting).await.unwrap();
                            post_received.notified().await;
                            tokio::time::sleep(script.event_delay).await;
                            for event in script.events {
                                socket.send(event).await.unwrap();
                            }
                        }
                        if script.disconnect {
                            socket.send(Message::Close(None)).await.unwrap();
                        }
                        while let Some(message) = socket.next().await {
                            if message.is_err() || matches!(message, Ok(Message::Close(_))) {
                                break;
                            }
                        }
                    });
                }
                result = connections.join_next(), if !connections.is_empty() => {
                    result.unwrap().unwrap();
                }
            }
        }
    });
    Running { url, task }
}

#[tokio::test]
async fn waiting_submission_finishes_with_pending_or_unknown() {
    // HTTP acceptance, WebSocket acceptance, observer disconnects (otherwise times out).
    for (http_accepted, ws_accepted, disconnect) in [
        (true, false, false),
        (true, false, true),
        (false, true, false),
        (false, true, true),
        (false, false, false),
        (false, false, true),
    ] {
        let (mock, upstream, _app) = setup(HttpOptions::default()).await;
        *mock.reply.lock().unwrap() = if http_accepted {
            Reply::json(
                202,
                json!({"tag":"SubmitTxSubmitted", "timeoutMessage":"node wait expired"}),
            )
        } else {
            Reply::json(500, json!({"error":"upstream failed"}))
        };
        let observed = serve_observed(&upstream, &mock, ws_accepted, disconnect).await;
        let client = HydraClient::new(HydraConfig {
            node_url: format!("{}/prefix", observed.url),
        })
        .unwrap();
        let request = serde_json::from_value(request()).unwrap();
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            client.submit_transaction_and_wait(&request, Duration::from_millis(100)),
        )
        .await
        .expect("submission did not finish")
        .unwrap();
        let outcome = serde_json::to_value(outcome).unwrap();
        assert_eq!(outcome["headId"], "ab".repeat(28));
        assert_eq!(outcome["txId"], fixture()["txId"]);
        if http_accepted || ws_accepted {
            assert_eq!(outcome["status"], "pending");
            assert_eq!(outcome["waitTimedOut"], !disconnect);
        } else {
            assert_eq!(outcome["status"], "unknown");
            assert_eq!(outcome["reason"], "unexpectedStatus");
            assert_eq!(outcome["upstreamStatus"], 500);
        }
        assert_eq!(post_count(&mock), 1);
    }
}

#[tokio::test]
async fn observer_disconnect_still_allows_http_confirmation() {
    let (mock, upstream, _app) = setup(HttpOptions::default()).await;
    *mock.reply.lock().unwrap() = Reply {
        delay: Duration::from_millis(200),
        ..Reply::json(200, json!({"tag":"SubmitTxConfirmed", "snapshotNumber":42}))
    };
    let observed = serve_observed(&upstream, &mock, false, true).await;
    let client = HydraClient::new(HydraConfig {
        node_url: format!("{}/prefix", observed.url),
    })
    .unwrap();
    let request = serde_json::from_value(request()).unwrap();
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        client.submit_transaction_and_wait(&request, Duration::from_millis(100)),
    )
    .await
    .expect("submission did not finish")
    .unwrap();
    let outcome = serde_json::to_value(outcome).unwrap();
    assert_eq!(outcome["status"], "confirmed");
    assert_eq!(outcome["snapshotNumber"], "42");
    assert_eq!(post_count(&mock), 1);
}

async fn observe_result(
    node: &Running,
    options: HttpOptions,
    confirmation_timeout: Duration,
) -> Result<Value, QueryError> {
    let client = HydraClient::with_options(
        HydraConfig {
            node_url: format!("{}/prefix", node.url),
        },
        options,
    )
    .unwrap();
    let request = serde_json::from_value(request()).unwrap();
    tokio::time::timeout(
        Duration::from_secs(3),
        client.submit_transaction_and_wait(&request, confirmation_timeout),
    )
    .await
    .expect("waiting submission stalled")
    .map(|outcome| serde_json::to_value(outcome).unwrap())
}

#[tokio::test]
async fn snapshot_confirmation_arrives_before_http_response() {
    let (mock, upstream, _app) = setup(HttpOptions::default()).await;
    *mock.reply.lock().unwrap() = Reply {
        delay: Duration::from_secs(10),
        ..Reply::json(202, json!({"tag":"SubmitTxSubmitted"}))
    };
    let observed = serve_scripted(
        &upstream,
        &mock,
        ObserverScript {
            events: vec![text(confirmed_snapshot(9007199254740993))],
            ..Default::default()
        },
    )
    .await;
    let outcome = observe_result(&observed, HttpOptions::default(), Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(outcome["status"], "confirmed");
    assert_eq!(outcome["snapshotNumber"], "9007199254740993");
    assert_eq!(outcome["txId"], fixture()["txId"]);
    assert_eq!(outcome["headId"], "ab".repeat(28));
    assert_eq!(post_count(&mock), 1);
}

#[tokio::test]
async fn stream_reports_snapshot_confirmation() {
    let (mock, upstream, _app) = setup(HttpOptions::default()).await;
    *mock.reply.lock().unwrap() = Reply {
        delay: Duration::from_secs(10),
        ..Reply::json(202, json!({"tag":"SubmitTxSubmitted"}))
    };
    let observed = serve_scripted(
        &upstream,
        &mock,
        ObserverScript {
            events: vec![text(confirmed_snapshot(9007199254740993))],
            ..Default::default()
        },
    )
    .await;
    let client = HydraClient::with_options(
        HydraConfig {
            node_url: format!("{}/prefix", observed.url),
        },
        HttpOptions::default(),
    )
    .unwrap();
    let app = serve(server::router(client)).await;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let response = http
        .post(format!("{}/v1/transactions/stream", app.url))
        .json(&request())
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert_eq!(response.headers()["cache-control"], "no-store");

    // The snapshot completes the stream before the delayed submission reply.
    let body = response.text().await.unwrap();
    assert!(body.ends_with("\n\n"), "incomplete SSE event: {body:?}");
    let events: Vec<_> = body
        .lines()
        .filter_map(|line| line.strip_prefix("event:"))
        .map(str::trim)
        .collect();
    assert_eq!(events, ["outcome"]);
    let data: Vec<_> = body
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .collect();
    assert_eq!(data.len(), 1, "expected one outcome: {body:?}");
    let outcome: Value = serde_json::from_str(data[0]).unwrap();
    assert_eq!(outcome["status"], "confirmed");
    assert_eq!(outcome["snapshotNumber"], "9007199254740993");
    assert_eq!(outcome["txId"], fixture()["txId"]);
    assert_eq!(outcome["headId"], "ab".repeat(28));
    assert_eq!(post_count(&mock), 1);
}

#[tokio::test]
async fn unrelated_updates_do_not_finish_confirmation_wait() {
    let (mock, upstream, _app) = setup(HttpOptions::default()).await;
    let mut wrong_head_snapshot = confirmed_snapshot(7);
    wrong_head_snapshot["headId"] = json!("cd".repeat(28));
    let mut wrong_tx_snapshot = confirmed_snapshot(8);
    wrong_tx_snapshot["snapshot"]["confirmed"] = json!([{"txId":"ef".repeat(32)}]);
    let mut empty_snapshot = confirmed_snapshot(9);
    empty_snapshot["snapshot"]["confirmed"] = json!([]);
    let observed = serve_scripted(&upstream, &mock, ObserverScript {
        events: vec![
            text(json!({"tag":"PeerConnected"})),
            text(json!({"tag":"TxInvalid", "headId":"cd".repeat(28),
                "transaction":{"txId":fixture()["txId"]}, "validationError":{"reason":"other Head"}})),
            text(json!({"tag":"TxInvalid", "headId":"ab".repeat(28),
                "transaction":{"txId":"ef".repeat(32)}, "validationError":{"reason":"other transaction"}})),
            text(wrong_head_snapshot),
            text(wrong_tx_snapshot),
            text(empty_snapshot),
            text(json!({"tag":"TxValid", "headId":"ab".repeat(28), "transactionId":fixture()["txId"]})),
            text(confirmed_snapshot(42)),
        ],
        ..Default::default()
    }).await;
    let outcome = observe_result(&observed, HttpOptions::default(), Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(outcome["status"], "confirmed");
    assert_eq!(outcome["snapshotNumber"], "42");
    assert_eq!(post_count(&mock), 1);
}

#[tokio::test]
async fn websocket_validation_failure_returns_invalid_outcome() {
    let (mock, upstream, _app) = setup(HttpOptions::default()).await;
    let observed = serve_scripted(
        &upstream,
        &mock,
        ObserverScript {
            events: vec![text(json!({
                "tag":"TxInvalid", "headId":"ab".repeat(28),
                "transaction":{"txId":fixture()["txId"]},
                "validationError":{"reason":"input already spent"},
            }))],
            ..Default::default()
        },
    )
    .await;
    let outcome = observe_result(&observed, HttpOptions::default(), Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(outcome["status"], "invalid");
    assert_eq!(outcome["validationError"], "input already spent");
    assert_eq!(outcome["txId"], fixture()["txId"]);
    assert_eq!(post_count(&mock), 1);
}

#[tokio::test]
async fn http_timeout_does_not_prevent_later_snapshot_confirmation() {
    let (mock, upstream, _app) = setup(HttpOptions::default()).await;
    *mock.reply.lock().unwrap() = Reply {
        delay: Duration::from_secs(10),
        ..Reply::json(202, json!({"tag":"SubmitTxSubmitted"}))
    };
    let observed = serve_scripted(
        &upstream,
        &mock,
        ObserverScript {
            events: vec![text(confirmed_snapshot(42))],
            event_delay: Duration::from_millis(400),
            ..Default::default()
        },
    )
    .await;
    let outcome = observe_result(
        &observed,
        HttpOptions {
            timeout: Duration::from_millis(200),
            ..Default::default()
        },
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    assert_eq!(outcome["status"], "confirmed");
    assert_eq!(outcome["snapshotNumber"], "42");
    assert_eq!(post_count(&mock), 1);
}

#[tokio::test]
async fn readiness_failures_never_submit_transactions() {
    for (greeting, error_code) in [
        (
            Some(text(
                json!({"tag":"Greetings", "headStatus":"Open", "hydraHeadId":"cd".repeat(28)}),
            )),
            "head_mismatch",
        ),
        (
            Some(text(json!({"tag":"Greetings", "headStatus":"Open"}))),
            "head_mismatch",
        ),
        (
            Some(text(
                json!({"tag":"Greetings", "headStatus":"Closed", "hydraHeadId":"ab".repeat(28)}),
            )),
            "head_not_open",
        ),
        (
            Some(text(
                json!({"tag":"Greetings", "hydraHeadId":"ab".repeat(28)}),
            )),
            "invalid_upstream_response",
        ),
        (Some(Message::Text("{".into())), "invalid_upstream_response"),
        (None, "upstream_timeout"),
    ] {
        let (mock, upstream, _app) = setup(HttpOptions::default()).await;
        let observed = serve_scripted(
            &upstream,
            &mock,
            ObserverScript {
                greeting,
                ..Default::default()
            },
        )
        .await;
        let error = observe_result(
            &observed,
            HttpOptions {
                timeout: Duration::from_millis(200),
                ..Default::default()
            },
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code(), error_code);
        assert_eq!(post_count(&mock), 0);
    }
}

#[tokio::test]
async fn zero_confirmation_timeout_makes_no_upstream_requests() {
    let (mock, upstream, _app) = setup(HttpOptions::default()).await;
    let error = observe_result(&upstream, HttpOptions::default(), Duration::ZERO)
        .await
        .unwrap_err();
    assert_eq!(error.code(), "invalid_configuration");
    assert!(mock.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn definitive_http_outcomes_do_not_wait_for_websocket_updates() {
    for (status, response, expected) in [
        (
            200,
            json!({"tag":"SubmitTxConfirmed", "snapshotNumber":42}),
            "confirmed",
        ),
        (
            400,
            json!({"tag":"SubmitTxInvalid", "validationError":"bad input"}),
            "invalid",
        ),
        (
            503,
            json!({"tag":"SubmitTxRejected", "reason":"broadcast stalled"}),
            "rejected",
        ),
    ] {
        let (mock, upstream, _app) = setup(HttpOptions::default()).await;
        *mock.reply.lock().unwrap() = Reply::json(status, response);
        let observed = serve_scripted(&upstream, &mock, ObserverScript::default()).await;
        let outcome = observe_result(&observed, HttpOptions::default(), Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(outcome["status"], expected);
        assert_eq!(post_count(&mock), 1);
    }
}

#[tokio::test]
async fn malformed_or_oversized_events_preserve_known_acceptance() {
    for event in [
        Message::Text("{".into()),
        Message::Text("x".repeat(2048).into()),
    ] {
        let (mock, upstream, _app) = setup(HttpOptions::default()).await;
        let observed = serve_scripted(
            &upstream,
            &mock,
            ObserverScript {
                events: vec![event],
                ..Default::default()
            },
        )
        .await;
        let outcome = observe_result(
            &observed,
            HttpOptions {
                max_response_bytes: 1024,
                ..Default::default()
            },
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        assert_eq!(outcome["status"], "pending");
        assert_eq!(outcome["waitTimedOut"], false);
        assert_eq!(post_count(&mock), 1);
    }
}

#[tokio::test]
async fn maps_hydra_outcomes_and_forwards_original_transaction_once() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let cases = [
        (
            200,
            json!({"tag":"SubmitTxConfirmed","snapshotNumber":9007199254740993u64}),
            "confirmed",
        ),
        (202, json!({"tag":"SubmitTxSubmitted"}), "pending"),
        (
            202,
            json!({"tag":"SubmitTxSubmitted","timeoutMessage":"timed out"}),
            "pending",
        ),
        (
            400,
            json!({"tag":"SubmitTxInvalid","validationError":"ValueNotConservedUTxO"}),
            "invalid",
        ),
        (
            503,
            json!({"tag":"SubmitTxRejected","reason":"broadcast stalled"}),
            "rejected",
        ),
    ];
    let mut submitted = request();
    submitted["cborHex"] = json!(submitted["cborHex"].as_str().unwrap().to_uppercase());
    for (index, (status, body, outcome)) in cases.into_iter().enumerate() {
        *mock.reply.lock().unwrap() = Reply::json(status, body.clone());
        let (actual, result) = post(&app, submitted.clone()).await;
        assert_eq!(actual, status, "{result}");
        assert_eq!(result["status"], outcome);
        assert_eq!(result["txId"], fixture()["txId"]);
        assert_eq!(result["headId"], submitted["headId"]);
        match outcome {
            "confirmed" => assert_eq!(result["snapshotNumber"], "9007199254740993"),
            "pending" => assert_eq!(result["waitTimedOut"], body.get("timeoutMessage").is_some()),
            "invalid" => assert_eq!(result["validationError"], body["validationError"]),
            "rejected" => assert_eq!(result["reason"], body["reason"]),
            _ => unreachable!(),
        }
        assert_eq!(post_count(&mock), index + 1);
    }
    let calls = mock.calls.lock().unwrap();
    let (pairs, remainder) = calls.as_chunks::<2>();
    assert!(
        remainder.is_empty(),
        "expected one GET/POST pair per submission"
    );
    for pair in pairs {
        assert_eq!(pair[0].0, "GET");
        assert_eq!(pair[0].1, "/prefix/head");
        assert_eq!(pair[1].1, "/prefix/transaction");
        assert_eq!(
            pair[1].2,
            json!({"type":"Tx ConwayEra","description":"","cborHex":submitted["cborHex"]})
        );
    }
}

#[tokio::test]
async fn preflight_requires_requested_and_configured_head_to_be_open() {
    let options = HttpOptions {
        expected_head_id: Some(HeadId::try_from("ab".repeat(28)).unwrap()),
        ..Default::default()
    };
    let (mock, _upstream, app) = setup(options).await;
    for state in ["Closed", "FanoutProgress", "Finalized"] {
        *mock.head.lock().unwrap() = Reply::json(
            200,
            json!({"tag":state,"contents":{"headId":"ab".repeat(28),"readyToFanoutSent":true}}),
        );
        let (status, result) = post(&app, request()).await;
        assert_eq!(status, 409);
        assert_eq!(result["error"]["code"], "head_not_open");
        assert_eq!(result["error"]["actualState"], state);
    }
    for head in [
        json!({"tag":"Idle","contents":{}}),
        json!({"tag":"Open","contents":{"headId":"cd".repeat(28)}}),
    ] {
        *mock.head.lock().unwrap() = Reply::json(200, head);
        let (status, result) = post(&app, request()).await;
        assert_eq!(status, 409);
        assert_eq!(result["error"]["code"], "head_mismatch");
    }
    *mock.head.lock().unwrap() = Reply::json(200, open_head());
    let mut different = request();
    different["headId"] = json!("cd".repeat(28));
    assert_eq!(post(&app, different).await.0, 409);
    *mock.head.lock().unwrap() = Reply::json(500, json!("internal upstream error"));
    assert_eq!(post(&app, request()).await.0, 502);
    assert_eq!(post_count(&mock), 0);
}

#[tokio::test]
async fn request_head_is_required_even_without_global_configuration() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let mut different = request();
    different["headId"] = json!("cd".repeat(28));
    let (status, result) = post(&app, different).await;
    assert_eq!(status, 409);
    assert_eq!(result["error"]["code"], "head_mismatch");
    assert_eq!(post_count(&mock), 0);
}

#[tokio::test]
async fn malformed_requests_never_reach_hydra() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    for cbor in [
        "".into(),
        "not hex".into(),
        "0".into(),
        "00".into(),
        format!("{}00", fixture()["cborHex"].as_str().unwrap()),
    ] {
        let mut body = request();
        body["cborHex"] = json!(cbor);
        let (status, result) = post(&app, body).await;
        assert_eq!(status, 400);
        assert_eq!(result["error"]["code"], "invalid_transaction");
    }
    for body in [
        json!({}),
        json!({"cborHex":fixture()["cborHex"]}),
        json!({"headId":"bad","cborHex":"00"}),
        json!({"headId":"ab".repeat(28),"cborHex":123}),
        json!({"headId":"ab".repeat(28),"cborHex":fixture()["cborHex"],"unknown":1}),
    ] {
        let result = post(&app, body).await;
        assert_eq!(result.0, 400);
        assert_eq!(result.1["error"]["code"], "invalid_request");
    }
    let response = reqwest::Client::new()
        .post(format!("{}/v1/transactions", app.url))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 415);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["code"],
        "unsupported_media_type"
    );
    let response = reqwest::Client::new()
        .post(format!("{}/v1/transactions", app.url))
        .header("content-type", "application/json")
        .body(" ".repeat(1024 * 1024 + 1024 + 1))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 413);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["code"],
        "request_too_large"
    );
    let response = reqwest::Client::new()
        .post(format!("{}/v1/transactions?retry=true", app.url))
        .json(&request())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
    assert!(mock.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn transaction_size_cap_leaves_room_for_json_fields() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    for (bytes, message) in [
        (512 * 1024, "expected a complete Conway transaction in CBOR"),
        (512 * 1024 + 1, "transaction exceeds 512 KiB"),
    ] {
        let body = json!({"headId":"ab".repeat(28),"cborHex":"00".repeat(bytes)});
        let (status, result) = post(&app, body).await;
        // Both JSON envelopes fit; CBOR validation or its size cap rejects them.
        assert_eq!(status, 400);
        assert_eq!(result["error"]["code"], "invalid_transaction");
        assert_eq!(result["error"]["message"], message);
    }
    assert!(mock.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn incompatible_responses_are_unknown_and_never_retried_or_redirected() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let cases = [
        Reply::json(200, json!({"tag":"SubmitTxSubmitted"})),
        Reply::json(200, json!({"tag":"SubmitTxConfirmed","snapshotNumber":-1})),
        Reply::json(200, json!({"tag":"SubmitTxConfirmed","snapshotNumber":"1"})),
        Reply::json(400, json!({"tag":"SubmitTxInvalid"})),
        Reply::json(503, json!({"tag":"SubmitTxRejected","reason":null})),
        Reply::json(202, json!({"tag":"SubmitTxSubmitted","timeoutMessage":123})),
        Reply::json(202, json!({"tag":"NewUnknownTag"})),
        Reply::json(307, json!({"tag":"SubmitTxSubmitted"})),
        Reply::json(500, json!({"private":"do not forward"})),
        Reply {
            body: "not JSON".into(),
            ..Reply::json(200, json!(null))
        },
    ];
    for (index, reply) in cases.into_iter().enumerate() {
        *mock.reply.lock().unwrap() = reply;
        let (status, result) = post(&app, request()).await;
        assert_eq!(status, 502, "{result}");
        assert_eq!(result["status"], "unknown");
        assert_eq!(result["txId"], fixture()["txId"]);
        assert!(!result.to_string().contains("do not forward"));
        assert_eq!(post_count(&mock), index + 1);
    }
}

#[tokio::test]
async fn timeout_and_connection_loss_after_receipt_are_unknown() {
    let (mock, _upstream, app) = setup(HttpOptions {
        timeout: Duration::from_millis(200),
        ..Default::default()
    })
    .await;
    for (index, (reply, status, reason)) in [
        (
            Reply {
                delay: Duration::from_millis(600),
                ..Reply::json(200, json!({"tag":"SubmitTxConfirmed","snapshotNumber":1}))
            },
            504,
            "timeout",
        ),
        (
            Reply {
                broken_body: true,
                ..Reply::json(200, json!(null))
            },
            503,
            "transport",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        *mock.reply.lock().unwrap() = reply;
        let (actual, result) = post(&app, request()).await;
        assert_eq!(actual, status, "{result}");
        assert_eq!(result["status"], "unknown");
        assert_eq!(result["reason"], reason);
        assert_eq!(result["txId"], fixture()["txId"]);
        assert_eq!(post_count(&mock), index + 1);
    }
}

#[tokio::test]
async fn oversized_response_is_unknown_after_a_single_post() {
    let (mock, _upstream, app) = setup(HttpOptions {
        max_response_bytes: 1024,
        ..Default::default()
    })
    .await;
    *mock.reply.lock().unwrap() = Reply::json(
        202,
        json!({"tag":"SubmitTxSubmitted","timeoutMessage":"x".repeat(2048)}),
    );
    let (status, result) = post(&app, request()).await;
    assert_eq!(status, 502);
    assert_eq!(result["status"], "unknown");
    assert_eq!(result["reason"], "responseTooLarge");
    assert_eq!(post_count(&mock), 1);
}
