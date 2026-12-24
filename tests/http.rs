use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    response::Response,
};
use hydra_adapter::{HeadId, HttpOptions, HydraClient, HydraConfig, UtxoFilter};
use pallas_addresses::Address;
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

async fn setup(options: HttpOptions, prefix: &str) -> (Mock, Running, HydraClient) {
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
    (mock, upstream, client)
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

fn value(output: impl serde::Serialize) -> Value {
    serde_json::to_value(output).unwrap()
}

#[tokio::test]
async fn head_queries_are_fresh_and_preserve_every_state() {
    let (mock, _upstream, client) = setup(HttpOptions::default(), "/proxy").await;
    for (kind, head) in heads().as_object().unwrap() {
        mock.set("/proxy/head", Reply::json(head.clone()));
        let output = value(client.head().await.unwrap());
        assert_eq!(output["state"], *kind);
        assert_eq!(output["headId"], head["contents"]["headId"]);
        assert_eq!(
            output["readyToFanout"],
            head["contents"]["readyToFanoutSent"]
        );
    }
    for ready in [false, true] {
        let mut closed = heads()["Closed"].clone();
        closed["contents"]["readyToFanoutSent"] = json!(ready);
        mock.set("/proxy/head", Reply::json(closed));
        assert_eq!(value(client.head().await.unwrap())["readyToFanout"], ready);
    }
    assert_eq!(mock.paths(), vec!["/proxy/head"; 7]);
    assert!(
        mock.requests
            .lock()
            .unwrap()
            .iter()
            .all(|(_, accept)| accept == "application/json")
    );
}

#[tokio::test]
async fn errors_are_explicit_and_a_later_request_recovers() {
    let (mock, upstream, client) = setup(
        HttpOptions {
            timeout: Duration::from_millis(100),
            ..Default::default()
        },
        "",
    )
    .await;
    for (reply, code) in [
        (
            Reply {
                status: 500,
                body: "private upstream detail".into(),
                delay: Duration::ZERO,
            },
            "upstream_error",
        ),
        (
            Reply {
                status: 302,
                body: "redirect".into(),
                delay: Duration::ZERO,
            },
            "upstream_error",
        ),
        (
            Reply {
                status: 200,
                body: "not JSON".into(),
                delay: Duration::ZERO,
            },
            "invalid_upstream_response",
        ),
        (
            Reply::json(json!({"tag":"Unknown", "contents":{}})),
            "unsupported_head_state",
        ),
        (
            Reply::json(json!({"tag":"Open", "contents":{}})),
            "invalid_upstream_response",
        ),
        (
            Reply::json(json!({"tag":"Closed", "contents":{"headId":"ab".repeat(28)}})),
            "invalid_upstream_response",
        ),
        (
            Reply {
                delay: Duration::from_millis(400),
                ..Reply::json(heads()["Open"].clone())
            },
            "upstream_timeout",
        ),
    ] {
        mock.set("/head", reply);
        let error = client.head().await.unwrap_err();
        assert_eq!(error.code(), code);
        assert!(!error.to_string().contains("private upstream detail"));
        mock.set("/head", Reply::json(heads()["Open"].clone()));
        assert!(client.head().await.is_ok());
    }
    upstream.task.abort();
    tokio::task::yield_now().await;
    assert_eq!(
        client.head().await.unwrap_err().code(),
        "upstream_unavailable"
    );
}

#[tokio::test]
async fn expected_head_is_checked_for_all_information_methods() {
    let (mock, _upstream, client) = setup(
        HttpOptions {
            expected_head_id: Some(HeadId::try_from("cd".repeat(28)).unwrap()),
            ..Default::default()
        },
        "",
    )
    .await;
    for state in ["Open", "Idle"] {
        mock.set("/head", Reply::json(heads()[state].clone()));
        for result in [
            client.head().await.map(value),
            client.utxos(&UtxoFilter::default()).await.map(value),
            client.protocol_parameters().await.map(value),
        ] {
            match result.unwrap_err() {
                hydra_adapter::QueryError::HeadMismatch { expected, actual } => {
                    assert_eq!(expected, "cd".repeat(28));
                    assert_eq!(
                        actual,
                        if state == "Idle" {
                            None
                        } else {
                            Some("ab".repeat(28))
                        }
                    );
                }
                error => panic!("unexpected error: {error:?}"),
            }
        }
    }
    assert_eq!(mock.paths(), vec!["/head"; 6]);
    let mut head = heads()["Open"].clone();
    head["contents"]["headId"] = json!("cd".repeat(28));
    mock.set("/head", Reply::json(head));
    mock.set("/snapshot/utxo", Reply::json(json!({})));
    assert!(
        client
            .utxos(&UtxoFilter::default())
            .await
            .unwrap()
            .utxos
            .is_empty()
    );
    assert_eq!(&mock.paths()[6..], &["/head", "/snapshot/utxo"]);
}

#[tokio::test]
async fn utxos_preserve_exact_values_and_filter_without_hiding_invalid_outputs() {
    let (mock, _upstream, client) = setup(HttpOptions::default(), "").await;
    let mut source = utxos();
    let keys: Vec<_> = source.as_object().unwrap().keys().cloned().collect();
    let address = source[&keys[0]]["address"].as_str().unwrap().to_owned();
    let owner = address.parse::<Address>().unwrap();
    let policy = "ab".repeat(28);
    source[&keys[0]]["value"]["lovelace"] = json!(u64::MAX);
    source[&keys[0]]["datum"] =
        serde_json::from_str(r#"{"int":123456789012345678901234567890}"#).unwrap();
    source[&keys[0]]["value"][&policy] = json!({"":1, "ff00":2});
    mock.set("/snapshot/utxo", Reply::json(source.clone()));
    let result = value(client.utxos(&UtxoFilter::default()).await.unwrap());
    for output in result["utxos"].as_array().unwrap() {
        let raw = &source[output["txIn"].as_str().unwrap()];
        assert_eq!(output["lovelace"], raw["value"]["lovelace"].to_string());
        assert_eq!(output["address"], raw["address"]);
        assert_eq!(output["inlineDatumCbor"], raw["inlineDatumRaw"]);
        assert_eq!(output["datumHash"], raw["datumhash"]);
        assert_eq!(output["referenceScript"], raw["referenceScript"]);
        let expected_assets: usize = raw["value"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(name, _)| name.as_str() != "lovelace")
            .map(|(_, names)| names.as_object().unwrap().len())
            .sum();
        assert_eq!(output["assets"].as_array().unwrap().len(), expected_assets);
        for asset in output["assets"].as_array().unwrap() {
            assert_eq!(
                asset["quantity"],
                raw["value"][asset["policyId"].as_str().unwrap()]
                    [asset["assetName"].as_str().unwrap()]
                .to_string()
            );
        }
    }
    assert_eq!(
        result["utxos"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["txIn"] == keys[0])
            .unwrap()["datum"]["int"],
        "123456789012345678901234567890"
    );
    for name in ["", "FF00"] {
        let asset = format!("{}.{name}", policy.to_uppercase());
        for addr in [None, Some(&owner)] {
            let filter = UtxoFilter::new(addr, Some(&asset)).unwrap();
            let output = client.utxos(&filter).await.unwrap();
            assert_eq!(output.utxos.len(), 1);
            assert_eq!(output.utxos[0].tx_in, keys[0]);
        }
    }
    let other = UtxoFilter::new(None, Some(&format!("{}.01", "cd".repeat(28)))).unwrap();
    assert!(client.utxos(&other).await.unwrap().utxos.is_empty());
    let address_only = client
        .utxos(&UtxoFilter::new(Some(&owner), None).unwrap())
        .await
        .unwrap();
    assert_eq!(
        address_only.utxos.len(),
        source
            .as_object()
            .unwrap()
            .values()
            .filter(|o| o["address"] == address)
            .count()
    );
    assert!("bad".parse::<Address>().is_err());
    for asset in ["bad", "aa.ff"] {
        assert!(UtxoFilter::new(None, Some(asset)).is_err());
    }
    source[&keys[1]]["address"] = json!("invalid");
    mock.set("/snapshot/utxo", Reply::json(source));
    assert_eq!(
        client.utxos(&other).await.unwrap_err().code(),
        "invalid_upstream_response"
    );
    let mut aliases = utxos();
    let (hash, index) = keys[0].split_once('#').unwrap();
    aliases[format!("{hash}#0{index}")] = aliases[&keys[0]].clone();
    mock.set("/snapshot/utxo", Reply::json(aliases));
    assert!(client.utxos(&UtxoFilter::default()).await.is_err());
    mock.set("/snapshot/utxo", Reply::json(json!({})));
    assert!(
        client
            .utxos(&UtxoFilter::default())
            .await
            .unwrap()
            .utxos
            .is_empty()
    );
    mock.set(
        "/snapshot/utxo",
        Reply {
            status: 404,
            body: "missing".into(),
            delay: Duration::ZERO,
        },
    );
    assert_eq!(
        client
            .utxos(&UtxoFilter::default())
            .await
            .unwrap_err()
            .code(),
        "snapshot_unavailable"
    );
}

#[tokio::test]
async fn parameters_preserve_numbers_and_reject_invalid_data() {
    let (mock, _upstream, client) = setup(HttpOptions::default(), "").await;
    let mut source = params();
    source["extra"] = serde_json::from_str(r#"{"huge":123456789012345678901234567890,"fraction":0.12345678901234567890123456789,"array":[-900,true,null,"keep"]}"#).unwrap();
    mock.set("/protocol-parameters", Reply::json(source.clone()));
    let output = client.protocol_parameters().await.unwrap().parameters;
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
        let expected: Vec<_> = coefficients
            .as_array()
            .unwrap()
            .iter()
            .map(Value::to_string)
            .collect();
        assert_eq!(output["costModels"][language], json!(expected));
    }
    for field in [
        "costModels",
        "executionUnitPrices",
        "maxTxExecutionUnits",
        "protocolVersion",
        "maxTxSize",
    ] {
        let mut invalid = source.clone();
        invalid[field] = Value::Null;
        mock.set("/protocol-parameters", Reply::json(invalid));
        assert_eq!(
            client.protocol_parameters().await.unwrap_err().code(),
            "invalid_upstream_response"
        );
    }
    for invalid in [json!({}), json!([]), json!({"costModels":null})] {
        mock.set("/protocol-parameters", Reply::json(invalid));
        assert!(client.protocol_parameters().await.is_err());
    }
    let mut negative = params();
    negative["executionUnitPrices"]["priceMemory"] = json!(-1);
    mock.set("/protocol-parameters", Reply::json(negative));
    assert!(client.protocol_parameters().await.is_err());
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
        assert_eq!(client.head().await.unwrap_err().code(), expected);
    }
}
