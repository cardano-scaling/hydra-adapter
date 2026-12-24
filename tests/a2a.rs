use axum::{Router, body::Body, extract::State, response::Response, routing::get};
use hydra_adapter::{HeadId, HttpOptions, HydraClient, HydraConfig, TradeStore, server};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpListener, task::JoinHandle};

#[derive(Clone)]
struct Reply {
    status: u16,
    body: String,
    delay: Duration,
}

impl Reply {
    fn json(value: Value) -> Self {
        Self {
            status: 200,
            body: value.to_string(),
            delay: Duration::ZERO,
        }
    }
}

#[derive(Clone)]
struct Mock {
    reply: Arc<Mutex<Reply>>,
    utxo: Arc<Mutex<Reply>>,
    calls: Arc<AtomicUsize>,
}

impl Mock {
    fn set(&self, reply: Reply) {
        *self.reply.lock().unwrap() = reply;
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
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

async fn head(State(mock): State<Mock>) -> Response {
    mock.calls.fetch_add(1, Ordering::SeqCst);
    let reply = mock.reply.lock().unwrap().clone();
    tokio::time::sleep(reply.delay).await;
    Response::builder()
        .status(reply.status)
        .header("content-type", "application/json")
        .body(Body::from(reply.body))
        .unwrap()
}

async fn snapshot_utxo(State(mock): State<Mock>) -> Response {
    mock.calls.fetch_add(1, Ordering::SeqCst);
    let reply = mock.utxo.lock().unwrap().clone();
    tokio::time::sleep(reply.delay).await;
    Response::builder()
        .status(reply.status)
        .header("content-type", "application/json")
        .body(Body::from(reply.body))
        .unwrap()
}

fn open_head() -> Value {
    json!({"tag":"Open", "contents":{"headId":"ab".repeat(28)}})
}

async fn setup(options: HttpOptions) -> (Mock, Running, Running) {
    let mock = Mock {
        reply: Arc::new(Mutex::new(Reply::json(open_head()))),
        utxo: Arc::new(Mutex::new(Reply::json(json!({})))),
        calls: Arc::default(),
    };
    let upstream = serve(
        Router::new()
            .route("/head", get(head))
            .route("/snapshot/utxo", get(snapshot_utxo))
            .fallback(head)
            .with_state(mock.clone()),
    )
    .await;
    let client = HydraClient::with_options(
        HydraConfig {
            node_url: upstream.url.clone(),
        },
        options,
    )
    .unwrap();
    let trade_store = Arc::new(Mutex::new(TradeStore::default()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = server::router_with_a2a(client, &url, trade_store).unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (mock, upstream, Running { url, task })
}

fn request() -> Value {
    json!({"message": {
        "messageId":"head-request", "contextId":"head-conversation", "role":"ROLE_USER",
        "parts":[{"data":{"operation":"head-state"}}]
    }})
}

async fn send(app: &Running, body: &Value) -> (StatusCode, Value) {
    let response = Client::new()
        .post(format!("{}/message:send", app.url))
        .header("content-type", "application/a2a+json")
        .header("A2A-Version", "1.0")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let status = response.status();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body = response.json().await.unwrap();
    (status, body)
}

#[tokio::test]
async fn router_recreation_preserves_sessions_without_sharing_them_between_adapters() {
    let make_adapter = || {
        server::Adapter::new(
            HydraClient::new(HydraConfig {
                node_url: "http://127.0.0.1:1".into(),
            })
            .unwrap(),
            "http://127.0.0.1:8080",
            None,
            Arc::new(Mutex::new(TradeStore::default())),
            hydra_adapter::config::Network::Preview,
        )
        .unwrap()
    };
    let adapter = make_adapter();
    let first = serve(adapter.router()).await;
    let mut message = request();
    message["message"]["parts"][0]["data"] = json!({"operation":"menu"});
    let (status, response) = send(&first, &message).await;
    assert_eq!(status, 200);
    let token = response["message"]["parts"][0]["data"]["sessionToken"]
        .as_str()
        .unwrap();

    let second = serve(adapter.router()).await;
    message["message"]["parts"][0]["data"] =
        json!({"operation":"menu", "input":"4", "sessionToken":token});
    let (status, response) = send(&second, &message).await;
    assert_eq!(status, 200);
    let data = &response["message"]["parts"][0]["data"];
    assert_eq!(data["sessionToken"], token);
    assert_eq!(data["identity"]["status"], "notConnected");
    assert!(data.get("error").is_none());

    let unrelated = serve(make_adapter().router()).await;
    let (status, _) = send(&unrelated, &message).await;
    assert_eq!(status, 400);
    assert_eq!(
        adapter.shutdown(Duration::from_millis(10)).await,
        hydra_adapter::signing::ShutdownOutcome::Drained,
    );
}

#[tokio::test]
async fn discovery_and_fresh_head_queries_use_a2a_messages() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let response = Client::new()
        .get(format!("{}/.well-known/agent-card.json", app.url))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(
        response.headers()["cache-control"]
            .to_str()
            .unwrap()
            .contains("max-age")
    );
    let card: Value = response.json().await.unwrap();
    let skills = card["skills"].as_array().unwrap();
    assert_eq!(skills.len(), 2);
    assert!(skills.iter().any(|skill| skill["id"] == "head-state"));
    let menu = skills.iter().find(|skill| skill["id"] == "menu").unwrap();
    let examples: Vec<Value> = menu["examples"]
        .as_array()
        .unwrap()
        .iter()
        .map(|example| serde_json::from_str(example.as_str().unwrap()).unwrap())
        .collect();
    assert!(examples.contains(&json!({"operation":"menu"})));
    assert!(examples.contains(&json!({"operation":"menu","input":"1"})));
    assert_eq!(
        card["supportedInterfaces"][0]["url"]
            .as_str()
            .unwrap()
            .trim_end_matches('/'),
        app.url
    );
    assert_eq!(
        card["supportedInterfaces"][0]["protocolBinding"],
        "HTTP+JSON"
    );
    assert_eq!(card["supportedInterfaces"][0]["protocolVersion"], "1.0");
    assert_ne!(card["capabilities"]["streaming"], true);
    assert_eq!(mock.calls(), 0);

    let heads: Value = serde_json::from_str(include_str!("fixtures/http/heads.json")).unwrap();
    let mut ids = std::collections::HashSet::new();
    for (state, wire) in heads.as_object().unwrap() {
        mock.set(Reply::json(wire.clone()));
        let (status, body) = send(&app, &request()).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.get("task").is_none());
        let message = &body["message"];
        assert_eq!(message["role"], "ROLE_AGENT");
        assert_eq!(message["contextId"], "head-conversation");
        assert!(ids.insert(message["messageId"].as_str().unwrap().to_owned()));
        assert_eq!(message["parts"].as_array().unwrap().len(), 1);
        let data = &message["parts"][0]["data"];
        assert_eq!(data["state"], *state);
        assert_eq!(data["headId"], wire["contents"]["headId"]);
        assert_eq!(data["readyToFanout"], wire["contents"]["readyToFanoutSent"]);
    }
    assert_eq!(mock.calls(), heads.as_object().unwrap().len());
}

#[tokio::test]
async fn head_status_menu_is_fresh_for_guests_and_verified_sessions() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let mut message = request();
    message["message"]["parts"][0]["data"] = json!({"operation":"menu","input":"1"});
    let (status, response) = send(&app, &message).await;
    assert_eq!(status, 200);
    let data = &response["message"]["parts"][0]["data"];
    assert_eq!(data["head"]["status"], "available");
    assert_eq!(data["head"]["state"], "Open");
    assert_eq!(data["head"]["headId"], "ab".repeat(28));
    assert_eq!(data["options"][0]["label"], "[1] View Head status");
    assert_eq!(data["identity"]["status"], "notConnected");
    assert!(data.get("offers").is_none());
    assert!(data.get("funds").is_none());
    let options = data["options"].clone();
    message["message"]["contextId"] = response["message"]["contextId"].clone();
    message["message"]["parts"][0]["data"]["sessionToken"] = data["sessionToken"].clone();

    let heads: Value = serde_json::from_str(include_str!("fixtures/http/heads.json")).unwrap();
    for (state, wire) in heads.as_object().unwrap() {
        mock.set(Reply::json(wire.clone()));
        let (status, response) = send(&app, &message).await;
        assert_eq!(status, 200);
        let data = &response["message"]["parts"][0]["data"];
        assert_eq!(data["head"]["status"], "available");
        assert_eq!(data["head"]["state"], *state);
        assert_eq!(data["head"]["headId"], wire["contents"]["headId"]);
        assert_eq!(
            data["head"]["readyToFanout"],
            wire["contents"]["readyToFanoutSent"]
        );
        assert_eq!(data["options"], options);
    }
    mock.set(Reply {
        status: 503,
        ..Reply::json(json!({}))
    });
    let (status, response) = send(&app, &message).await;
    assert_eq!(status, 200);
    let data = &response["message"]["parts"][0]["data"];
    assert_eq!(data["head"]["status"], "unavailable");
    assert_eq!(data["head"]["code"], "upstream_error");
    assert!(data["head"].get("state").is_none());
    assert_eq!(data["options"], options);
    assert_eq!(
        data["sessionToken"],
        message["message"]["parts"][0]["data"]["sessionToken"]
    );

    mock.set(Reply::json(open_head()));
    let (mut verified, _) = verified_funds_request(&app).await;
    verified["message"]["parts"][0]["data"]["input"] = json!("1");
    let (status, response) = send(&app, &verified).await;
    assert_eq!(status, 200);
    let data = &response["message"]["parts"][0]["data"];
    assert_eq!(data["head"]["status"], "available");
    assert_eq!(data["head"]["state"], "Open");
    assert_eq!(data["identity"]["status"], "verified");
    assert_eq!(data["options"][0]["label"], "[1] View Head status");
    assert!(data.get("funds").is_none());
    assert_eq!(mock.calls(), heads.as_object().unwrap().len() + 3);
}

#[tokio::test]
async fn browsing_offers_keeps_the_action_menu_and_context() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let mut body = request();
    body["message"]["parts"][0]["data"] = json!({"operation":"menu"});
    let (status, initial) = send(&app, &body).await;
    assert_eq!(status, 200, "{initial}");
    let menu = &initial["message"]["parts"][0]["data"];
    assert_eq!(menu["options"].as_array().unwrap().len(), 11);
    assert_eq!(menu["options"][0]["number"].as_f64(), Some(1.0));
    assert_eq!(menu["options"][0]["description"], "View Head status");
    assert_eq!(menu["options"][0]["label"], "[1] View Head status");
    assert_eq!(menu["options"][1]["label"], "[2] Browse trade offers");
    assert_eq!(menu["options"][5]["label"], "[6] Deposit from L1");
    assert_eq!(menu["options"][6]["label"], "[7] Withdraw to L1 (decommit)");
    assert_eq!(menu["options"][6]["available"], false);
    assert!(menu["options"][6]["todo"].is_string());

    for input in ["2", " 2\n"] {
        body["message"]["parts"][0]["data"] = json!({"operation":"menu","input":input});
        let (status, reply) = send(&app, &body).await;
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["message"]["contextId"], "head-conversation");
        let data = &reply["message"]["parts"][0]["data"];
        assert_eq!(data["offers"], json!([]));
        assert_eq!(data["options"], menu["options"]);
        assert_eq!(data["prompt"], menu["prompt"]);
        assert!(data.get("error").is_none());
    }
    assert_eq!(mock.calls(), 0);
}

#[tokio::test]
async fn menu_replies_include_only_the_fields_for_the_current_request() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let mut message = request();
    message["message"]["parts"][0]["data"] = json!({"operation": "menu"});
    let (_, response) = send(&app, &message).await;
    let menu = &response["message"]["parts"][0]["data"];
    let token = menu["sessionToken"].as_str().unwrap();
    assert_eq!(
        menu,
        &json!({
            "sessionToken": token,
            "identity": {"status": "notConnected"},
            "prompt": "Select an action:",
            "options": menu["options"],
        })
    );
    assert_eq!(
        menu["options"][0],
        json!({
            "number": 1.0, "description": "View Head status",
            "label": "[1] View Head status", "available": true,
        })
    );

    let mut expected = menu.clone();
    for (input, identity, fields) in [
        ("2", "notConnected", &["offers"][..]),
        ("bad", "notConnected", &["error"]),
        (
            "3",
            "pending",
            &["verificationUrl", "verificationExpiresAt"],
        ),
        ("4", "pending", &[]),
    ] {
        message["message"]["parts"][0]["data"] =
            json!({"operation": "menu", "input": input, "sessionToken": token});
        let (status, reply) = send(&app, &message).await;
        assert_eq!(status, 200);
        let mut data = reply["message"]["parts"][0]["data"].clone();
        for field in fields {
            assert!(data.as_object_mut().unwrap().remove(*field).is_some());
        }
        expected["identity"]["status"] = json!(identity);
        assert_eq!(data, expected, "input {input:?}");
    }
    assert_eq!(mock.calls(), 0);
}

#[tokio::test]
async fn invalid_menu_input_returns_the_same_choices_without_executing_an_action() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let mut body = request();
    body["message"]["parts"][0]["data"] = json!({"operation":"menu"});
    let (status, initial) = send(&app, &body).await;
    assert_eq!(status, 200, "{initial}");
    let menu = &initial["message"]["parts"][0]["data"];

    for input in [
        "", " ", "5", "6", "7", "8", "9", "10", "11", "01", "1 please", "buy",
    ] {
        body["message"]["parts"][0]["data"] = json!({"operation":"menu","input":input});
        let (status, reply) = send(&app, &body).await;
        assert_eq!(status, 200, "input {input:?}: {reply}");
        assert_eq!(reply["message"]["contextId"], "head-conversation");
        let data = &reply["message"]["parts"][0]["data"];
        assert_eq!(data["options"], menu["options"]);
        assert_eq!(data["prompt"], menu["prompt"]);
        assert_eq!(data["error"], "Choose one of the available numbers");
        assert!(data.get("offers").is_none());
    }
    assert_eq!(mock.calls(), 0);
}

#[tokio::test]
async fn address_onboarding_is_scoped_single_use_and_never_calls_hydra() {
    use pallas_addresses::{Network, ShelleyAddress, ShelleyDelegationPart, ShelleyPaymentPart};
    use pallas_crypto::{hash::Hasher, key::ed25519::SecretKey};
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let mut message = request();
    message["message"]["parts"][0]["data"] = json!({"operation":"menu","input":"3"});
    let (status, response) = send(&app, &message).await;
    assert_eq!(status, 200);
    let data = &response["message"]["parts"][0]["data"];
    let session = data["sessionToken"].as_str().unwrap();
    let link = data["verificationUrl"].as_str().unwrap();
    assert!(!link.contains(session));
    let client = Client::new();
    let page = client.get(link).send().await.unwrap();
    assert_eq!(page.status(), 200);
    assert_eq!(page.headers()["referrer-policy"], "no-referrer");
    assert_eq!(page.headers()["cache-control"], "no-store");
    assert!(
        page.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
    for path in [
        "identity.js",
        "api.js",
        "signer.js",
        "worker.js",
        "csl.js",
        "csl.wasm",
        "style.css",
        "license.txt",
    ] {
        assert_eq!(
            client
                .get(format!("{link}{path}"))
                .send()
                .await
                .unwrap()
                .status(),
            200,
            "{path}"
        );
    }
    assert_eq!(
        client
            .get(format!("{link}app.js"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let key = SecretKey::from([17; 32]);
    let address = ShelleyAddress::new(
        Network::Testnet,
        ShelleyPaymentPart::Key(Hasher::<224>::hash(key.public_key().as_ref())),
        ShelleyDelegationPart::Null,
    )
    .to_bech32()
    .unwrap();
    let endpoint = format!("{link}challenge");
    assert_eq!(
        client
            .post(&endpoint)
            .json(&json!({"address":address}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(&endpoint)
            .header("origin", "https://other.example")
            .json(&json!({"address":address}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(&endpoint)
            .header("origin", &app.url)
            .json(&json!({"address":address,"secretKey":"never accept this"}))
            .send()
            .await
            .unwrap()
            .status(),
        422
    );
    let challenge: Value = client
        .post(&endpoint)
        .header("origin", &app.url)
        .json(&json!({"address":address}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let payload = hex::decode(challenge["payloadHex"].as_str().unwrap()).unwrap();
    let proof = json!({"kind":"keyFile","publicKey":hex::encode(key.public_key().as_ref()),"signature":hex::encode(key.sign(payload).as_ref())});
    assert_eq!(
        client
            .post(format!("{link}proof"))
            .header("origin", &app.url)
            .json(&proof)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        client
            .post(format!("{link}proof"))
            .header("origin", &app.url)
            .json(&proof)
            .send()
            .await
            .unwrap()
            .status(),
        410
    );
    for path in ["", "request", "csl.wasm", "identity.js"] {
        assert_eq!(
            client
                .get(format!("{link}{path}"))
                .send()
                .await
                .unwrap()
                .status(),
            410
        );
    }
    message["message"]["parts"][0]["data"] =
        json!({"operation":"menu","input":"4","sessionToken":session});
    let (status, verified) = send(&app, &message).await;
    assert_eq!(status, 200);
    assert_eq!(
        verified["message"]["parts"][0]["data"]["identity"]["address"],
        address
    );
    message["message"]["contextId"] = json!("different-context");
    assert!(send(&app, &message).await.0.is_client_error());
    message["message"]["parts"][0]["data"] = json!({"operation":"menu","input":"4"});
    let (_, anonymous) = send(&app, &message).await;
    assert_eq!(
        anonymous["message"]["parts"][0]["data"]["identity"]["status"],
        "notConnected"
    );
    assert_eq!(mock.calls(), 0);
}

#[tokio::test]
async fn only_discovery_and_message_send_are_public() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    for path in [
        "/health",
        "/v1/head",
        "/v1/utxos",
        "/v1/protocol-parameters",
        "/v1/transactions",
        "/v1/transactions/stream",
        "/transaction",
        "/head",
        "/message/send",
        "/message:stream",
        "/message/stream",
        "/tasks",
        "/tasks/any",
        "/tasks/any:cancel",
        "/tasks/any:subscribe",
        "/tasks/any/cancel",
        "/tasks/any/subscribe",
        "/extendedAgentCard",
        "/agent-card/extended",
        "/tasks/any/pushNotificationConfigs",
        "/tasks/any/push-configs",
        "/tenant/message:send",
        "/tenant/tasks",
        "/tenant/message:stream",
        "/tenant/extendedAgentCard",
        "/%6dessage:send",
    ] {
        for method in [Method::GET, Method::POST] {
            let response = Client::new()
                .request(method.clone(), format!("{}{path}", app.url))
                .json(&request())
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 404, "{method} {path}");
        }
    }
    for (method, path) in [
        (Method::GET, "/message:send"),
        (Method::POST, "/.well-known/agent-card.json"),
    ] {
        assert_eq!(
            Client::new()
                .request(method, format!("{}{path}", app.url))
                .send()
                .await
                .unwrap()
                .status(),
            405
        );
    }
    assert_eq!(mock.calls(), 0);
}

#[tokio::test]
async fn invalid_operations_and_messages_never_contact_hydra() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    for parts in [
        json!([]),
        json!([{"text":"head-state"}]),
        json!([{"data":{"operation":"head-state"}}, {"data":{"operation":"head-state"}}]),
        json!([{"data":{}}]),
        json!([{"data":{"operation":"submit-transaction","cborHex":"00"}}]),
        json!([{"data":{"operation":"utxos"}}]),
        json!([{"data":{"operation":"head-state","cborHex":"00"}}]),
        json!([{"data":{"operation":"head-state","nodeUrl":"http://untrusted"}}]),
        json!([{"data":{"operation":"menu","input":1}}]),
        json!([{"data":{"operation":"menu","input":true}}]),
        json!([{"data":{"operation":"menu","input":"1","tradeId":"unexpected"}}]),
        json!([{"data":{"operation":123}}]),
        json!([{"data":{"operation":"head-state"},"mediaType":"text/plain"}]),
    ] {
        let mut body = request();
        body["message"]["parts"] = parts;
        let (status, error) = send(&app, &body).await;
        assert!(status.is_client_error(), "{body}: {status} {error}");
        assert!(error.get("error").is_some());
    }
    let mut body = request();
    body["message"]["role"] = json!("ROLE_AGENT");
    assert!(send(&app, &body).await.0.is_client_error());
    assert!(send(&app, &json!({})).await.0.is_client_error());
    assert_eq!(mock.calls(), 0);
}

#[tokio::test]
async fn protocol_errors_and_queries_do_not_execute_operations() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    for (path, body, version) in [
        ("/message:send", "{".to_owned(), "1.0"),
        ("/message:send", request().to_string(), "99.0"),
        (
            "/message:send?operation=submit",
            request().to_string(),
            "1.0",
        ),
    ] {
        let response = Client::new()
            .post(format!("{}{path}", app.url))
            .header("content-type", "application/a2a+json")
            .header("A2A-Version", version)
            .body(body)
            .send()
            .await
            .unwrap();
        assert!(
            response.status().is_client_error(),
            "{path}: {}",
            response.status()
        );
    }
    assert_eq!(mock.calls(), 0);
}

#[tokio::test]
async fn upstream_errors_are_a2a_errors_and_recovery_is_fresh() {
    let (mock, upstream, app) = setup(HttpOptions {
        timeout: Duration::from_millis(100),
        max_response_bytes: 1024,
        ..Default::default()
    })
    .await;
    for reply in [
        Reply {
            status: 500,
            body: "private node diagnostic".into(),
            delay: Duration::ZERO,
        },
        Reply {
            status: 200,
            body: "private invalid JSON".into(),
            delay: Duration::ZERO,
        },
        Reply::json(json!({"tag":"FutureState","private":"secret"})),
        Reply::json(json!({"tag":"Open","contents":{}})),
        Reply::json(json!({"padding":"x".repeat(2048)})),
        Reply {
            delay: Duration::from_millis(400),
            ..Reply::json(open_head())
        },
    ] {
        mock.set(reply);
        let (status, body) = send(&app, &request()).await;
        assert!(status.is_server_error(), "{status} {body}");
        assert!(body.get("message").is_none());
        assert!(body.get("error").is_some());
        assert!(!body.to_string().contains("private"));
        mock.set(Reply::json(open_head()));
        assert_eq!(send(&app, &request()).await.0, 200);
    }
    upstream.task.abort();
    tokio::task::yield_now().await;
    assert!(send(&app, &request()).await.0.is_server_error());
}

#[tokio::test]
async fn expected_head_mismatch_is_not_reported_as_success() {
    let (_mock, _upstream, app) = setup(HttpOptions {
        expected_head_id: Some(HeadId::try_from("cd".repeat(28)).unwrap()),
        ..Default::default()
    })
    .await;
    let (status, body) = send(&app, &request()).await;
    assert!(status.is_server_error());
    assert!(body.get("message").is_none());
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("does not match")
    );
}

#[test]
fn cli_requires_agent_endpoint_and_rejects_invalid_configuration() {
    for (extra, expected) in [
        (vec![], "--a2a-url"),
        (vec!["--a2a-url", "ftp://localhost"], "scheme"),
        (
            vec!["--a2a-url", "http://user:pass@localhost"],
            "credentials",
        ),
        (vec!["--a2a-url", "http://localhost/?x=1"], "server root"),
        (
            vec!["--a2a-url", "http://localhost/#fragment"],
            "server root",
        ),
        (vec!["--a2a-url", "http://localhost/custom"], "server root"),
        (
            vec!["--a2a-url", "http://localhost", "--timeout-ms", "0"],
            "timeout-ms",
        ),
        (
            vec!["--a2a-url", "http://localhost", "--expected-head-id", "bad"],
            "Error",
        ),
        (
            vec!["--a2a-url", "http://localhost", "--max-response-bytes", "0"],
            "positive",
        ),
    ] {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_server"))
            .env_remove("HYDRA_A2A_URL")
            .env_remove("HYDRA_EXPECTED_HEAD_ID")
            .env_remove("HYDRA_TIMEOUT_MS")
            .env_remove("HYDRA_MAX_RESPONSE_BYTES")
            .args([
                "--node-url",
                "http://127.0.0.1:1",
                "--listen",
                "127.0.0.1:0",
            ])
            .args(extra)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if std::time::Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("invalid configuration started the server instead of reporting {expected}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success());
        assert!(stderr.contains(expected), "expected {expected}: {stderr}");
        assert!(!stderr.contains("listening"));
    }
}

async fn verified_funds_request(app: &Running) -> (Value, String) {
    use pallas_addresses::{Network, ShelleyAddress, ShelleyDelegationPart, ShelleyPaymentPart};
    use pallas_crypto::{hash::Hasher, key::ed25519::SecretKey};

    let mut message = request();
    message["message"]["parts"][0]["data"] = json!({"operation":"menu","input":"3"});
    let (status, response) = send(app, &message).await;
    assert_eq!(status, 200);
    let data = &response["message"]["parts"][0]["data"];
    let link = data["verificationUrl"].as_str().unwrap();
    let key = SecretKey::from([21; 32]);
    let address = ShelleyAddress::new(
        Network::Testnet,
        ShelleyPaymentPart::Key(Hasher::<224>::hash(key.public_key().as_ref())),
        ShelleyDelegationPart::Null,
    )
    .to_bech32()
    .unwrap();
    let client = Client::new();
    let challenge: Value = client
        .post(format!("{link}challenge"))
        .header("origin", &app.url)
        .json(&json!({"address":address}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let payload = hex::decode(challenge["payloadHex"].as_str().unwrap()).unwrap();
    client
        .post(format!("{link}proof"))
        .header("origin", &app.url)
        .json(
            &json!({"kind":"keyFile","publicKey":hex::encode(key.public_key().as_ref()),
            "signature":hex::encode(key.sign(payload).as_ref())}),
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    message["message"]["contextId"] = response["message"]["contextId"].clone();
    message["message"]["parts"][0]["data"] =
        json!({"operation":"menu","input":"5","sessionToken":data["sessionToken"]});
    (message, address)
}

#[tokio::test]
async fn funds_are_fresh_and_scoped_to_the_verified_address() {
    use pallas_addresses::{Network, ShelleyAddress, ShelleyDelegationPart, ShelleyPaymentPart};

    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let (message, address) = verified_funds_request(&app).await;
    let other = ShelleyAddress::new(
        Network::Testnet,
        ShelleyPaymentPart::Key([3; 28].into()),
        ShelleyDelegationPart::Null,
    )
    .to_bech32()
    .unwrap();
    let own_input = format!("{}#0", "aa".repeat(32));
    let policy = "cc".repeat(28);
    *mock.utxo.lock().unwrap() = Reply::json(json!({
        own_input.clone():{"address":address,"value":{"lovelace":5000000,policy.clone():{"746f6b656e":9007199254740993_u64}}},
        format!("{}#1", "aa".repeat(32)):{"address":other,"value":{"lovelace":1000000}},
    }));
    let (status, response) = send(&app, &message).await;
    assert_eq!(status, 200, "{response}");
    let data = &response["message"]["parts"][0]["data"];
    assert!(data.get("error").is_none());
    assert_eq!(data["funds"]["address"], address);
    assert_eq!(data["funds"]["l1"]["status"], "notConfigured");
    assert!(data["funds"]["l1"].get("utxos").is_none());
    assert_eq!(data["funds"]["l2"]["status"], "available");
    assert_eq!(data["funds"]["l2"]["headId"], "ab".repeat(28));
    let outputs = data["funds"]["l2"]["utxos"].as_array().unwrap();
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0]["txIn"], own_input);
    assert_eq!(outputs[0]["lovelace"], "5000000");
    assert_eq!(
        outputs[0]["assets"],
        json!([{
            "policyId":policy,"assetName":"746f6b656e","quantity":"9007199254740993",
        }])
    );
    let options = data["options"].as_array().unwrap();
    assert_eq!(
        options.iter().map(|o| &o["label"]).collect::<Vec<_>>(),
        vec![
            "[1] View Head status",
            "[2] Browse trade offers",
            "[4] Check address status",
            "[5] View my funds",
            "[6] Deposit from L1",
            "[7] Withdraw to L1 (decommit)",
            "[8] Create an offer",
            "[9] Accept an offer",
            "[10] View my trades",
            "[11] Cancel a trade",
        ]
    );
    assert!(
        options
            .iter()
            .any(|o| o["number"].as_f64() == Some(5.0) && o["available"] == true)
    );
    assert!(
        options
            .iter()
            .filter(|o| o.get("todo").is_some())
            .all(|o| o["available"] == false)
    );
    assert_eq!(mock.calls(), 2);

    *mock.utxo.lock().unwrap() = Reply::json(json!({}));
    let (_, response) = send(&app, &message).await;
    assert_eq!(
        response["message"]["parts"][0]["data"]["funds"]["l2"],
        json!({"status":"available","headId":"ab".repeat(28),"utxos":[]})
    );
    assert_eq!(mock.calls(), 4);

    for input in ["6", "7", "9", "10", "11"] {
        let mut blocked = message.clone();
        blocked["message"]["parts"][0]["data"]["input"] = json!(input);
        let (_, response) = send(&app, &blocked).await;
        let data = &response["message"]["parts"][0]["data"];
        assert!(data.get("error").is_some());
        assert!(data.get("funds").is_none());
    }
    let mut wrong_context = message.clone();
    wrong_context["message"]["contextId"] = json!("another-user");
    assert!(send(&app, &wrong_context).await.0.is_client_error());
    let mut injected_address = message;
    injected_address["message"]["parts"][0]["data"]["address"] = json!(other);
    assert!(send(&app, &injected_address).await.0.is_client_error());
    assert_eq!(mock.calls(), 4);
}

#[tokio::test]
async fn create_offer_shows_only_owned_assets_and_back_restores_the_main_menu() {
    use pallas_addresses::{Network, ShelleyAddress, ShelleyDelegationPart, ShelleyPaymentPart};

    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let (mut message, address) = verified_funds_request(&app).await;
    let other = ShelleyAddress::new(
        Network::Testnet,
        ShelleyPaymentPart::Key([3; 28].into()),
        ShelleyDelegationPart::Null,
    )
    .to_bech32()
    .unwrap();
    let policy = "cc".repeat(28);
    *mock.utxo.lock().unwrap() = Reply::json(json!({
        format!("{}#0", "aa".repeat(32)): {"address":address,"value":{"lovelace":5000000,policy.clone():{"ab":2}}},
        format!("{}#1", "aa".repeat(32)): {"address":address,"value":{"lovelace":2000000,policy.clone():{"ab":3}}},
        format!("{}#2", "aa".repeat(32)): {"address":other,"value":{"lovelace":2000000,policy.clone():{"ab":7,"cd":8}}},
    }));
    message["message"]["parts"][0]["data"]["input"] = json!("8");
    let (status, reply) = send(&app, &message).await;
    assert_eq!(status, 200, "{reply}");
    let menu = &reply["message"]["parts"][0]["data"];
    assert_eq!(menu["prompt"], "Select an asset:");
    assert!(menu.get("error").is_none());
    let options = menu["options"].as_array().unwrap();
    assert_eq!(options.len(), 2);
    assert_eq!(
        options[0]["label"],
        format!("[1] {policy} Name: ab quantity: 5")
    );
    assert_eq!(options[1]["label"], "[2] Back to main menu");
    assert_eq!(mock.calls(), 2);

    // The displayed inventory stays bound to this session even if Hydra changes.
    *mock.utxo.lock().unwrap() = Reply::json(json!({}));
    for input in ["0", "5"] {
        message["message"]["parts"][0]["data"]["input"] = json!(input);
        let (_, reply) = send(&app, &message).await;
        let invalid = &reply["message"]["parts"][0]["data"];
        assert!(invalid.get("error").is_some());
        assert_eq!(invalid["options"], menu["options"]);
        assert!(invalid.get("funds").is_none());
        assert!(invalid.get("head").is_none());
        assert_eq!(mock.calls(), 2);
    }

    message["message"]["parts"][0]["data"]["input"] = json!("1");
    let (_, reply) = send(&app, &message).await;
    let quantity = &reply["message"]["parts"][0]["data"];
    assert_eq!(quantity["sessionToken"], menu["sessionToken"]);
    assert!(quantity["prompt"].as_str().unwrap().contains("quantity"));
    assert!(quantity["prompt"].as_str().unwrap().contains("all"));
    assert_eq!(quantity["options"], json!([]));
    assert!(quantity.get("error").is_none());
    assert_eq!(mock.calls(), 2);

    for input in [
        "",
        "0",
        "-1",
        "1.5",
        "6",
        "340282366920938463463374607431768211456",
    ] {
        message["message"]["parts"][0]["data"]["input"] = json!(input);
        let (_, reply) = send(&app, &message).await;
        let invalid = &reply["message"]["parts"][0]["data"];
        assert_eq!(invalid["prompt"], quantity["prompt"]);
        assert!(invalid["error"].as_str().unwrap().contains("quantity"));
    }

    // 5 is the full available quantity here, even though it means View funds on the main menu.
    message["message"]["parts"][0]["data"]["input"] = json!(" 5 ");
    let (_, reply) = send(&app, &message).await;
    let draft = &reply["message"]["parts"][0]["data"];
    assert!(
        draft["prompt"]
            .as_str()
            .unwrap()
            .contains("Draft quantity 5")
    );
    assert!(draft.get("error").is_none());
    assert!(draft.get("funds").is_none());
    assert!(draft.get("offers").is_none());
    assert!(draft["prompt"].as_str().unwrap().contains("all"));
    message["message"]["parts"][0]["data"]["input"] = json!("2");
    let (_, reply) = send(&app, &message).await;
    let partial = &reply["message"]["parts"][0]["data"];
    assert!(
        partial["prompt"]
            .as_str()
            .unwrap()
            .contains("Draft quantity 2")
    );
    message["message"]["parts"][0]["data"]["input"] = json!("all");
    let (_, reply) = send(&app, &message).await;
    assert_eq!(&reply["message"]["parts"][0]["data"], draft);
    message["message"]["parts"][0]["data"]["input"] = Value::Null;
    let (_, reply) = send(&app, &message).await;
    assert_eq!(&reply["message"]["parts"][0]["data"], draft);

    message["message"]["parts"][0]["data"]["input"] = json!("back");
    let (_, reply) = send(&app, &message).await;
    assert_eq!(&reply["message"]["parts"][0]["data"], menu);
    assert_eq!(mock.calls(), 2);

    message["message"]["parts"][0]["data"]["input"] = json!("2");
    let (_, reply) = send(&app, &message).await;
    let main = &reply["message"]["parts"][0]["data"];
    assert_eq!(main["prompt"], "Select an action:");
    assert_eq!(main["sessionToken"], menu["sessionToken"]);
    assert!(main.get("error").is_none());
    assert!(main.get("offers").is_none());
    assert_eq!(mock.calls(), 2);

    let (_, reply) = send(&app, &message).await;
    assert_eq!(reply["message"]["parts"][0]["data"]["offers"], json!([]));
}

#[tokio::test]
async fn readable_asset_names_appear_in_offer_menus_and_drafts_but_funds_keep_hex() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let (mut message, address) = verified_funds_request(&app).await;
    let policy = "cc".repeat(28);
    *mock.utxo.lock().unwrap() = Reply::json(json!({
        format!("{}#0", "aa".repeat(32)): {
            "address":address, "value":{"lovelace":5000000,policy.clone():{"4859445241":1000}}
        }
    }));
    let (_, reply) = send(&app, &message).await;
    let funds = &reply["message"]["parts"][0]["data"]["funds"];
    assert_eq!(
        funds["l2"]["utxos"][0]["assets"][0]["assetName"],
        "4859445241"
    );

    for input in ["8", "1", "1", "next", "5"] {
        message["message"]["parts"][0]["data"]["input"] = json!(input);
        let (status, reply) = send(&app, &message).await;
        assert_eq!(status, 200, "{reply}");
        let data = &reply["message"]["parts"][0]["data"];
        assert!(data.get("error").is_none(), "{data}");
        let text = match input {
            "8" => &data["options"][0]["label"],
            _ => &data["prompt"],
        };
        let text = text.as_str().unwrap();
        assert!(
            text.contains("\"HYDRA\"") && text.contains(&policy),
            "{text}"
        );
        if input == "next" {
            assert!(text.contains("Quantity 1."), "{text}");
            assert!(text.contains("Enter the total in ADA"), "{text}");
            assert!(!text.contains("1 units"), "{text}");
        }
        if input == "5" {
            assert!(text.contains("4859445241"), "{text}");
            assert!(text.contains("Total requested 5 ADA"), "{text}");
        } else {
            assert!(!text.contains("4859445241"), "{text}");
        }
    }
}

#[tokio::test]
async fn offer_review_is_editable_private_and_uses_the_original_inventory() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let (message, address) = verified_funds_request(&app).await;
    let policy = "cc".repeat(28);
    *mock.utxo.lock().unwrap() = Reply::json(json!({
        format!("{}#0", "aa".repeat(32)): {
            "address":address, "value":{"lovelace":5000000,policy.clone():{"00ff":7}}
        }
    }));

    let enter = async |input: Option<&str>| {
        let mut request = message.clone();
        request["message"]["parts"][0]["data"]["input"] = json!(input);
        let (status, reply) = send(&app, &request).await;
        assert_eq!(status, 200, "{reply}");
        let data = &reply["message"]["parts"][0]["data"];
        assert_eq!(
            data["sessionToken"],
            message["message"]["parts"][0]["data"]["sessionToken"]
        );
        assert_eq!(mock.calls(), 2);
        data.clone()
    };

    let assets = enter(Some("8")).await;
    let selected = enter(Some("1")).await;
    assert!(
        selected["prompt"]
            .as_str()
            .unwrap()
            .contains("Available balance 7")
    );
    let premature = enter(Some("next")).await;
    assert_eq!(premature["prompt"], selected["prompt"]);
    assert!(premature["error"].is_string());

    let quantity = enter(Some("3")).await;
    assert!(quantity["prompt"].as_str().unwrap().contains("next"));
    let price = enter(Some(" NeXt ")).await;
    let prompt = price["prompt"].as_str().unwrap();
    assert!(prompt.contains("Quantity 3"));
    assert!(prompt.contains("Enter the total in ADA"));
    assert!(!prompt.contains("Type next"));
    assert_eq!(enter(None).await, price);
    for invalid in ["next", "0", "all", "1.0000001", "-1", "not a number"] {
        let reply = enter(Some(invalid)).await;
        assert_eq!(reply["prompt"], price["prompt"]);
        assert!(reply["error"].as_str().unwrap().contains("ADA"));
    }

    let review = enter(Some("2.500000")).await;
    let prompt = review["prompt"].as_str().unwrap();
    assert!(prompt.contains(&"ab".repeat(28)));
    assert!(prompt.contains(&policy));
    assert!(prompt.contains("00ff"));
    assert!(prompt.contains("Quantity 3"));
    assert!(prompt.contains("Total requested 2.5 ADA"));
    assert_eq!(review["options"], json!([]));
    assert!(review.get("error").is_none());
    assert_eq!(enter(None).await, review);
    let rejected = enter(Some("publish")).await;
    assert!(rejected["error"].is_string());
    assert_eq!(rejected["prompt"], review["prompt"]);

    let mut other = message.clone();
    other["message"]["contextId"] = json!("another-context");
    assert!(send(&app, &other).await.0.is_client_error());
    assert_eq!(enter(None).await, review);

    let editing = enter(Some("back")).await;
    let prompt = editing["prompt"].as_str().unwrap();
    assert!(prompt.contains("Current total 2.5 ADA"));
    assert!(prompt.contains("Type next to keep it or enter a new total"));
    assert_eq!(enter(Some("0")).await["prompt"], editing["prompt"]);
    assert_eq!(enter(Some(" NeXt ")).await, review);
    assert_eq!(enter(Some("back")).await, editing);
    let revised = enter(Some("0.000001")).await;
    assert!(
        revised["prompt"]
            .as_str()
            .unwrap()
            .contains("Total requested 0.000001 ADA")
    );
    let editing = enter(Some("back")).await;
    assert!(
        editing["prompt"]
            .as_str()
            .unwrap()
            .contains("Current total 0.000001 ADA")
    );
    assert_eq!(enter(Some("back")).await, quantity);
    enter(Some("all")).await;
    let price = enter(Some("next")).await;
    let prompt = price["prompt"].as_str().unwrap();
    assert!(prompt.contains("Quantity 7"));
    assert!(prompt.contains("Enter the total in ADA"));
    assert!(!prompt.contains("Current total"));
    assert!(!prompt.contains("Type next"));
    let missing_price = enter(Some("next")).await;
    assert_eq!(missing_price["prompt"], price["prompt"]);
    assert!(missing_price["error"].as_str().unwrap().contains("ADA"));
    enter(Some("back")).await;
    assert_eq!(enter(Some("back")).await, assets);
    enter(Some("2")).await;
    assert_eq!(enter(Some("2")).await["offers"], json!([]));
}

#[tokio::test]
async fn unavailable_inventory_keeps_the_verified_main_menu() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let (mut message, _) = verified_funds_request(&app).await;
    mock.set(Reply::json(json!({"tag":"Idle","contents":{}})));
    message["message"]["parts"][0]["data"]["input"] = json!("8");
    let (status, reply) = send(&app, &message).await;
    assert_eq!(status, 200, "{reply}");
    let data = &reply["message"]["parts"][0]["data"];
    assert_eq!(data["inventoryUnavailable"]["code"], "head_not_open");
    assert!(data.get("error").is_none());
    assert_eq!(data["prompt"], "Select an action:");
    assert_eq!(mock.calls(), 1);
}

#[tokio::test]
async fn funds_failures_do_not_report_empty_balances() {
    let (mock, _upstream, app) = setup(HttpOptions::default()).await;
    let (message, _) = verified_funds_request(&app).await;
    for (head, snapshot, code) in [
        (
            json!({"tag":"Idle","contents":{}}),
            Reply::json(json!({})),
            "head_not_open",
        ),
        (
            open_head(),
            Reply {
                status: 503,
                ..Reply::json(json!({}))
            },
            "upstream_error",
        ),
        (
            open_head(),
            Reply::json(json!({"invalid":"output"})),
            "invalid_upstream_response",
        ),
    ] {
        mock.set(Reply::json(head));
        *mock.utxo.lock().unwrap() = snapshot;
        let (status, response) = send(&app, &message).await;
        assert_eq!(status, 200);
        let data = &response["message"]["parts"][0]["data"];
        assert!(data.get("options").is_some());
        assert_eq!(data["funds"]["l1"]["status"], "notConfigured");
        assert_eq!(data["funds"]["l2"]["status"], "unavailable");
        assert_eq!(data["funds"]["l2"]["code"], code);
        assert!(data["funds"]["l2"].get("utxos").is_none());
    }
}
