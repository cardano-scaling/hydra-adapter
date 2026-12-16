//! Exercise the production client with a ledger that uses neither Cardano IDs,
//! output maps nor CBOR transaction envelopes.
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use hydra_adapter::{
    HeadId, HttpOptions, HydraConfig, LedgerClient, QueryError, SubmissionOutcome, ledger::Ledger,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::{net::TcpListener, task::JoinHandle};

struct TestLedger;

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Output {
    owner: String,
    quantity: u64,
}

struct Transaction {
    id: String,
    outputs: Vec<u64>,
}

impl Ledger for TestLedger {
    type Transaction = Transaction;
    type TransactionId = String;
    type Utxo = Vec<Output>;
    type UtxoFilter = str;
    type UtxoInformation = Vec<Output>;
    type ProtocolParameters = u64;

    fn decode_utxo(json: Value) -> Result<Self::Utxo, QueryError> {
        serde_json::from_value(json).map_err(|error| QueryError::InvalidResponse(error.to_string()))
    }
    fn utxo_information(utxo: Self::Utxo, owner: &str) -> Result<Vec<Output>, QueryError> {
        Ok(utxo
            .into_iter()
            .filter(|output| output.owner == owner)
            .collect())
    }
    fn protocol_parameters(json: Value) -> Result<u64, QueryError> {
        json["limit"]
            .as_u64()
            .ok_or_else(|| QueryError::InvalidResponse("missing limit".into()))
    }
    fn transaction_id(transaction: &Transaction) -> String {
        transaction.id.clone()
    }
    fn transaction_payload(transaction: &Transaction) -> Value {
        json!({"id": transaction.id, "outputs": transaction.outputs})
    }
}

#[derive(Clone)]
struct Mock {
    snapshot: Arc<Mutex<Value>>,
    submitted: Arc<Mutex<Vec<Value>>>,
}

struct Running(JoinHandle<()>);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn head_id() -> HeadId {
    "ab".repeat(28).try_into().unwrap()
}

async fn setup(snapshot: Value) -> (Mock, Running, LedgerClient<TestLedger>) {
    let mock = Mock {
        snapshot: Arc::new(Mutex::new(snapshot)),
        submitted: Arc::default(),
    };
    let router =
        Router::new()
            .route(
                "/head",
                get(|| async { Json(json!({"tag": "Open", "contents": {"headId": head_id()}})) }),
            )
            .route(
                "/snapshot/utxo",
                get(|State(mock): State<Mock>| async move {
                    Json(mock.snapshot.lock().unwrap().clone())
                }),
            )
            .route(
                "/protocol-parameters",
                get(|| async { Json(json!({"limit": 37})) }),
            )
            .route(
                "/transaction",
                post(
                    |State(mock): State<Mock>, Json(body): Json<Value>| async move {
                        mock.submitted.lock().unwrap().push(body);
                        (
                            StatusCode::ACCEPTED,
                            Json(json!({"tag": "SubmitTxSubmitted"})),
                        )
                    },
                ),
            )
            .with_state(mock.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = LedgerClient::with_options(
        HydraConfig {
            node_url: format!("http://{}", listener.local_addr().unwrap()),
        },
        HttpOptions {
            expected_head_id: Some(head_id()),
            ..Default::default()
        },
    )
    .unwrap();
    let server = Running(tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    }));
    (mock, server, client)
}

#[tokio::test]
async fn client_uses_the_selected_ledgers_outputs_parameters_and_transaction_envelope() {
    let (mock, _server, client) = setup(json!([
        {"owner": "alice", "quantity": 5},
        {"owner": "bob", "quantity": 7},
        {"owner": "alice", "quantity": 12}
    ]))
    .await;
    let client = client.clone();
    assert_eq!(
        client.utxos("alice").await.unwrap(),
        vec![
            Output {
                owner: "alice".into(),
                quantity: 5
            },
            Output {
                owner: "alice".into(),
                quantity: 12
            },
        ]
    );
    assert_eq!(client.protocol_parameters().await.unwrap(), 37);
    let transaction = Transaction {
        id: "test-ledger/transaction-1".into(),
        outputs: vec![10, 7],
    };
    let outcome = client.submit(head_id(), &transaction).await.unwrap();
    assert_eq!(
        outcome,
        SubmissionOutcome::Pending {
            head_id: head_id(),
            tx_id: transaction.id.clone(),
            wait_timed_out: false,
        }
    );
    assert_eq!(
        *mock.submitted.lock().unwrap(),
        vec![json!({
            "id": "test-ledger/transaction-1", "outputs": [10, 7]
        })]
    );
}

#[tokio::test]
async fn selected_ledger_rejects_malformed_outputs_before_filtering() {
    let (_mock, _server, client) = setup(json!([
        {"owner": "alice", "quantity": 5},
        {"owner": "bob", "quantity": "invalid"}
    ]))
    .await;
    assert!(matches!(
        client.utxos("alice").await,
        Err(QueryError::InvalidResponse(_))
    ));
}

#[tokio::test]
async fn generic_submission_keeps_the_head_preflight_and_never_posts_on_mismatch() {
    let (mock, _server, client) = setup(json!([])).await;
    let transaction = Transaction {
        id: "test-ledger/transaction-2".into(),
        outputs: vec![1],
    };
    let other_head = "cd".repeat(28).try_into().unwrap();
    assert!(matches!(
        client.submit(other_head, &transaction).await,
        Err(QueryError::HeadMismatch { .. })
    ));
    assert!(mock.submitted.lock().unwrap().is_empty());
}
