use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::StatusCode,
    response::Response,
};
use hydra_adapter::{HeadId, HttpOptions, HydraClient, HydraConfig, server};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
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
    fn json(body: Value) -> Self {
        Self {
            status: 200,
            body: body.to_string(),
            delay: Duration::ZERO,
        }
    }
}
#[derive(Clone, Default)]
struct Mock {
    replies: Arc<Mutex<HashMap<String, Reply>>>,
    requests: Arc<Mutex<Vec<(String, String)>>>,
}
impl Mock {
    fn set(&self, path: &str, reply: Reply) {
        self.replies.lock().unwrap().insert(path.into(), reply);
    }
    fn paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.0.clone())
            .collect()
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
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    Running { url, task }
}
async fn mock_handler(State(mock): State<Mock>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    mock.requests.lock().unwrap().push((
        path.clone(),
        request
            .headers()
            .get("accept")
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    ));
    let reply = mock
        .replies
        .lock()
        .unwrap()
        .get(&path)
        .cloned()
        .unwrap_or(Reply {
            status: 404,
            body: "missing mock route".into(),
            delay: Duration::ZERO,
        });
    tokio::time::sleep(reply.delay).await;
    Response::builder()
        .status(reply.status)
        .header("content-type", "application/json")
        .body(Body::from(reply.body))
        .unwrap()
}
async fn setup(options: HttpOptions, prefix: &str) -> (Mock, Running, Running) {
    let mock = Mock::default();
    let upstream = serve(
        Router::new()
            .fallback(mock_handler)
            .with_state(mock.clone()),
    )
    .await;
    let client = HydraClient::with_options(
        HydraConfig {
            node_url: format!("{}{prefix}", upstream.url),
        },
        options,
    )
    .unwrap();
    let app = serve(server::router(client)).await;
    (mock, upstream, app)
}
async fn get(app: &Running, path: &str) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .get(format!("{}{path}", app.url))
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let status = response.status();
    (status, response.json().await.unwrap())
}
fn heads() -> Value {
    serde_json::from_str(include_str!("fixtures/http/heads.json")).unwrap()
}
fn utxos() -> Value {
    serde_json::from_str(include_str!("fixtures/utxo.json")).unwrap()
}
fn params() -> Value {
    serde_json::from_str(include_str!("fixtures/http/protocol-parameters.json")).unwrap()
}
fn query(address: Option<&str>, asset: Option<&str>) -> String {
    let mut url = url::Url::parse("http://localhost/v1/utxos").unwrap();
    if let Some(a) = address {
        url.query_pairs_mut().append_pair("address", a);
    }
    if let Some(a) = asset {
        url.query_pairs_mut().append_pair("asset", a);
    }
    format!(
        "{}{}",
        url.path(),
        url.query().map(|q| format!("?{q}")).unwrap_or_default()
    )
}

#[tokio::test]
async fn head_queries_are_fresh_and_preserve_every_state() {
    let (mock, _upstream, app) = setup(HttpOptions::default(), "/proxy").await;
    for (kind, head) in heads().as_object().unwrap() {
        mock.set("/proxy/head", Reply::json(head.clone()));
        let (status, body) = get(&app, "/v1/head").await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["state"], *kind);
        assert_eq!(
            body["headId"],
            if kind == "Idle" {
                Value::Null
            } else {
                json!("ab".repeat(28))
            }
        );
        assert_eq!(body["readyToFanout"], head["contents"]["readyToFanoutSent"]);
    }
    for ready in [false, true] {
        let mut closed = heads()["Closed"].clone();
        closed["contents"]["readyToFanoutSent"] = json!(ready);
        mock.set("/proxy/head", Reply::json(closed));
        assert_eq!(get(&app, "/v1/head").await.1["readyToFanout"], ready);
    }
    assert_eq!(mock.paths(), vec!["/proxy/head"; 7]);
    assert!(
        mock.requests
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.1 == "application/json")
    );
}

#[tokio::test]
async fn errors_are_explicit_and_a_later_request_recovers() {
    let options = HttpOptions {
        timeout: Duration::from_millis(200),
        ..Default::default()
    };
    let (mock, _upstream, app) = setup(options, "").await;
    let cases = [
        (
            Reply {
                status: 500,
                body: "private upstream detail".into(),
                delay: Duration::ZERO,
            },
            502,
            "upstream_error",
        ),
        (
            Reply {
                status: 302,
                body: "redirect".into(),
                delay: Duration::ZERO,
            },
            502,
            "upstream_error",
        ),
        (
            Reply {
                status: 200,
                body: "not JSON".into(),
                delay: Duration::ZERO,
            },
            502,
            "invalid_upstream_response",
        ),
        (
            Reply::json(json!({"tag":"Unknown", "contents":{}})),
            502,
            "unsupported_head_state",
        ),
        (
            Reply::json(json!({"tag":"Open", "contents":{}})),
            502,
            "invalid_upstream_response",
        ),
        (
            Reply::json(json!({"tag":"Closed", "contents":{"headId":"ab".repeat(28)}})),
            502,
            "invalid_upstream_response",
        ),
        (
            Reply {
                delay: Duration::from_millis(600),
                ..Reply::json(heads()["Open"].clone())
            },
            504,
            "upstream_timeout",
        ),
    ];
    for (reply, status, code) in cases {
        mock.set("/head", reply);
        let result = get(&app, "/v1/head").await;
        assert_eq!(result.0.as_u16(), status, "{}", result.1);
        assert_eq!(result.1["error"]["code"], code);
        assert!(!result.1.to_string().contains("private upstream detail"));
        mock.set("/head", Reply::json(heads()["Open"].clone()));
        assert_eq!(get(&app, "/v1/head").await.0, 200);
    }
}

#[tokio::test]
async fn unavailable_upstream_does_not_break_liveness_or_return_cached_data() {
    let (mock, upstream, app) = setup(HttpOptions::default(), "").await;
    mock.set("/head", Reply::json(heads()["Open"].clone()));
    assert_eq!(get(&app, "/v1/head").await.0, 200);
    upstream.task.abort();
    tokio::task::yield_now().await;
    let result = get(&app, "/v1/head").await;
    assert_eq!(result.0, 503);
    assert_eq!(result.1["error"]["code"], "upstream_unavailable");
    assert_eq!(
        get(&app, "/health").await,
        (StatusCode::OK, json!({"status":"ok"}))
    );
}

#[tokio::test]
async fn expected_head_is_checked_for_all_information_routes() {
    let options = HttpOptions {
        expected_head_id: Some(HeadId::try_from("cd".repeat(28)).unwrap()),
        ..Default::default()
    };
    let (mock, _upstream, app) = setup(options, "").await;
    for state in ["Open", "Idle"] {
        mock.set("/head", Reply::json(heads()[state].clone()));
        for route in ["/v1/head", "/v1/utxos", "/v1/protocol-parameters"] {
            let (status, body) = get(&app, route).await;
            assert_eq!(status, 409);
            assert_eq!(body["error"]["code"], "head_mismatch");
            assert_eq!(body["error"]["expectedHeadId"], "cd".repeat(28));
            assert_eq!(
                body["error"]["actualHeadId"],
                if state == "Idle" {
                    Value::Null
                } else {
                    json!("ab".repeat(28))
                }
            );
        }
    }
    assert_eq!(mock.paths(), vec!["/head"; 6]);
    let mut head = heads()["Open"].clone();
    head["contents"]["headId"] = json!("cd".repeat(28));
    mock.set("/head", Reply::json(head));
    mock.set("/snapshot/utxo", Reply::json(json!({})));
    assert_eq!(
        get(&app, "/v1/utxos").await,
        (StatusCode::OK, json!({"utxos":[]}))
    );
    assert_eq!(&mock.paths()[6..], &["/head", "/snapshot/utxo"]);
}

#[tokio::test]
async fn utxos_preserve_assets_datums_scripts_and_exact_amounts() {
    let (mock, _upstream, app) = setup(HttpOptions::default(), "").await;
    let mut source = utxos();
    let key = source.as_object().unwrap().keys().next().unwrap().clone();
    source[&key]["value"]["lovelace"] = json!(u64::MAX);
    source[&key]["datum"] =
        serde_json::from_str(r#"{"int":123456789012345678901234567890}"#).unwrap();
    mock.set("/snapshot/utxo", Reply::json(source.clone()));
    let (status, result) = get(&app, "/v1/utxos").await;
    assert_eq!(status, 200, "{result}");
    assert_eq!(
        result["utxos"].as_array().unwrap().len(),
        source.as_object().unwrap().len()
    );
    for output in result["utxos"].as_array().unwrap() {
        let raw = &source[output["txIn"].as_str().unwrap()];
        assert_eq!(output["lovelace"], raw["value"]["lovelace"].to_string());
        assert_eq!(output["address"], raw["address"]);
        assert_eq!(output["inlineDatumCbor"], raw["inlineDatumRaw"]);
        assert_eq!(output["datumHash"], raw["datumhash"]);
        assert_eq!(output["referenceScript"], raw["referenceScript"]);
        let asset_count: usize = raw["value"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.as_str() != "lovelace")
            .map(|(_, v)| v.as_object().unwrap().len())
            .sum();
        assert_eq!(output["assets"].as_array().unwrap().len(), asset_count);
        for asset in output["assets"].as_array().unwrap() {
            assert_eq!(
                asset["quantity"],
                raw["value"][asset["policyId"].as_str().unwrap()]
                    [asset["assetName"].as_str().unwrap()]
                .to_string()
            );
        }
    }
    let first = result["utxos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["txIn"] == key)
        .unwrap();
    assert_eq!(first["datum"]["int"], "123456789012345678901234567890");
    mock.set("/snapshot/utxo", Reply::json(json!({})));
    assert_eq!(get(&app, "/v1/utxos").await.1, json!({"utxos":[]}));
    mock.set(
        "/snapshot/utxo",
        Reply {
            status: 404,
            body: "missing".into(),
            delay: Duration::ZERO,
        },
    );
    let result = get(&app, "/v1/utxos").await;
    assert_eq!(result.0, 404);
    assert_eq!(result.1["error"]["code"], "snapshot_unavailable");
}

#[tokio::test]
async fn filters_use_and_semantics_and_validate_before_querying() {
    let (mock, _upstream, app) = setup(HttpOptions::default(), "").await;
    let mut source = utxos();
    let keys: Vec<String> = source.as_object().unwrap().keys().cloned().collect();
    let address = source[&keys[0]]["address"].as_str().unwrap().to_owned();
    let policy = "ab".repeat(28);
    source[&keys[0]]["value"][&policy] = json!({"":1, "ff00":2});
    mock.set("/snapshot/utxo", Reply::json(source.clone()));
    for name in ["", "FF00"] {
        let asset = format!("{}.{name}", policy.to_uppercase());
        for addr in [None, Some(address.as_str())] {
            let result = get(&app, &query(addr, Some(&asset))).await;
            assert_eq!(result.0, 200);
            assert_eq!(result.1["utxos"].as_array().unwrap().len(), 1);
            assert_eq!(result.1["utxos"][0]["txIn"], keys[0]);
        }
    }
    let result = get(&app, &query(Some(&address), None)).await;
    let expected = source
        .as_object()
        .unwrap()
        .values()
        .filter(|o| o["address"] == address)
        .count();
    assert_eq!(result.1["utxos"].as_array().unwrap().len(), expected);
    assert_eq!(
        get(&app, &query(None, Some(&format!("{}.01", "cd".repeat(28)))))
            .await
            .1,
        json!({"utxos":[]})
    );
    let before = mock.paths().len();
    for route in [
        "/v1/utxos?address=bad",
        "/v1/utxos?asset=bad",
        "/v1/utxos?asset=aa.ff",
        "/v1/utxos?address=a&address=b",
        "/v1/utxos?unknown=x",
        "/v1/head?unknown=x",
        "/v1/protocol-parameters?unknown=x",
    ] {
        let result = get(&app, route).await;
        assert_eq!(result.0, 400, "{route}: {}", result.1);
        assert_eq!(result.1["error"]["code"], "invalid_query");
    }
    assert_eq!(mock.paths().len(), before);
    // A filter cannot conceal invalid outputs elsewhere in the snapshot.
    source[&keys[1]]["address"] = json!("invalid");
    mock.set("/snapshot/utxo", Reply::json(source));
    assert_eq!(
        get(&app, &query(None, Some(&format!("{policy}.ff00"))))
            .await
            .0,
        502
    );
}

#[tokio::test]
async fn parameters_preserve_all_fields_and_numbers_without_float_conversion() {
    let (mock, _upstream, app) = setup(HttpOptions::default(), "").await;
    let mut source = params();
    source["extra"] = serde_json::from_str(r#"{"huge":123456789012345678901234567890,"fraction":0.12345678901234567890123456789,"array":[-900,true,null,"keep"]}"#).unwrap();
    mock.set("/protocol-parameters", Reply::json(source.clone()));
    let result = get(&app, "/v1/protocol-parameters").await;
    assert_eq!(result.0, 200, "{}", result.1);
    let output = &result.1["parameters"];
    assert_eq!(
        output.as_object().unwrap().len(),
        source.as_object().unwrap().len()
    );
    assert_eq!(output["extra"]["huge"], "123456789012345678901234567890");
    assert_eq!(
        output["extra"]["fraction"],
        "0.12345678901234567890123456789"
    );
    assert_eq!(
        output["extra"]["array"],
        json!(["-900", true, null, "keep"])
    );
    for (language, coefficients) in source["costModels"].as_object().unwrap() {
        let exact: Vec<String> = coefficients
            .as_array()
            .unwrap()
            .iter()
            .map(Value::to_string)
            .collect();
        assert_eq!(output["costModels"][language], json!(exact));
    }
    for malformed in [json!({}), json!([]), json!({"costModels":null})] {
        mock.set("/protocol-parameters", Reply::json(malformed));
        assert_eq!(get(&app, "/v1/protocol-parameters").await.0, 502);
    }
}

#[tokio::test]
async fn body_limit_and_route_errors_have_json_envelopes() {
    let (mock, _upstream, app) = setup(
        HttpOptions {
            max_response_bytes: 10,
            ..Default::default()
        },
        "",
    )
    .await;
    mock.set("/head", Reply::json(heads()["Open"].clone()));
    let result = get(&app, "/v1/head").await;
    assert_eq!(result.0, 502);
    assert_eq!(result.1["error"]["code"], "upstream_response_too_large");
    assert_eq!(get(&app, "/missing").await.1["error"]["code"], "not_found");
    let response = reqwest::Client::new()
        .post(format!("{}/v1/head", app.url))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 405);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["code"],
        "method_not_allowed"
    );
}

#[test]
fn configuration_rejects_ambiguous_urls_and_zero_limits() {
    for url in [
        "ftp://localhost",
        "not a URL",
        "http://user:pass@localhost",
        "http://localhost?x=y",
        "http://localhost#fragment",
    ] {
        assert!(
            HydraClient::new(HydraConfig {
                node_url: url.into()
            })
            .is_err()
        );
    }
    for options in [
        HttpOptions {
            timeout: Duration::ZERO,
            ..Default::default()
        },
        HttpOptions {
            max_response_bytes: 0,
            ..Default::default()
        },
    ] {
        assert!(
            HydraClient::with_options(
                HydraConfig {
                    node_url: "http://localhost".into()
                },
                options
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn malformed_ledger_data_is_rejected_instead_of_partially_served() {
    let (mock, _upstream, app) = setup(HttpOptions::default(), "").await;
    for field in [
        "costModels",
        "executionUnitPrices",
        "maxTxExecutionUnits",
        "protocolVersion",
        "maxTxSize",
    ] {
        let mut invalid = params();
        invalid[field] = Value::Null;
        mock.set("/protocol-parameters", Reply::json(invalid));
        assert_eq!(
            get(&app, "/v1/protocol-parameters").await.1["error"]["code"],
            "invalid_upstream_response"
        );
    }
    let mut negative = params();
    negative["executionUnitPrices"]["priceMemory"] = json!(-1);
    mock.set("/protocol-parameters", Reply::json(negative));
    assert_eq!(get(&app, "/v1/protocol-parameters").await.0, 502);
    let mut aliases = utxos();
    let (key, value) = aliases.as_object().unwrap().iter().next().unwrap();
    let (hash, index) = key.split_once('#').unwrap();
    let alias = format!("{hash}#0{index}");
    let value = value.clone();
    aliases[alias] = value;
    mock.set("/snapshot/utxo", Reply::json(aliases));
    assert_eq!(get(&app, "/v1/utxos").await.0, 502);
}

#[tokio::test]
async fn timeout_and_size_limits_include_streamed_bodies() {
    use axum::{body::Bytes, routing::get as route};
    use std::convert::Infallible;
    for (delay, size, expected) in [
        (Duration::from_millis(600), 10, "upstream_timeout"),
        (Duration::ZERO, 4096, "upstream_response_too_large"),
    ] {
        let upstream = serve(Router::new().route(
            "/head",
            route(move || async move {
                let chunks = futures_util::stream::once(async move {
                    tokio::time::sleep(delay).await;
                    Ok::<_, Infallible>(Bytes::from(vec![b' '; size]))
                });
                Response::builder()
                    .header("content-type", "application/json")
                    .body(Body::from_stream(chunks))
                    .unwrap()
            }),
        ))
        .await;
        let client = HydraClient::with_options(
            HydraConfig {
                node_url: upstream.url.clone(),
            },
            HttpOptions {
                timeout: Duration::from_millis(200),
                max_response_bytes: 1024,
                ..Default::default()
            },
        )
        .unwrap();
        let app = serve(server::router(client)).await;
        assert_eq!(get(&app, "/v1/head").await.1["error"]["code"], expected);
    }
}

#[test]
fn server_cli_reports_configuration_errors_without_starting() {
    for args in [
        vec!["--node-url", "ftp://localhost"],
        vec!["--node-url", "http://localhost", "--timeout-ms", "0"],
        vec![
            "--node-url",
            "http://localhost",
            "--expected-head-id",
            "bad",
        ],
        vec![
            "--node-url",
            "http://localhost",
            "--max-response-bytes",
            "0",
        ],
        vec!["--node-url", "http://localhost", "--listen", "bad"],
    ] {
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_server"))
            .env_remove("HYDRA_NODE_URL")
            .env_remove("HYDRA_LISTEN")
            .env_remove("HYDRA_TIMEOUT_MS")
            .env_remove("HYDRA_EXPECTED_HEAD_ID")
            .env_remove("HYDRA_MAX_RESPONSE_BYTES")
            .args(args)
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(!result.stderr.is_empty());
    }
}
