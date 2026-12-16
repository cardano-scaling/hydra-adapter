use crate::{HeadId, QueryError, TxId};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as WebSocketError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use url::Url;

#[derive(Debug, Deserialize, PartialEq, Eq)]
enum GreetingHeadStatus {
    Idle,
    Open,
    Closed,
    FanoutPossible,
    FanningOut,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "tag", rename_all_fields = "camelCase")]
enum ConfirmationEvent<Id = TxId> {
    SnapshotConfirmed {
        head_id: HeadId,
        snapshot: ConfirmationSnapshot<Id>,
    },

    Greetings {
        head_status: GreetingHeadStatus,
        hydra_head_id: Option<HeadId>,
    },
    TxValid {
        head_id: HeadId,
        transaction_id: Id,
    },
    TxInvalid {
        head_id: HeadId,
        transaction: TransactionReference<Id>,
        validation_error: ValidationFailure,
    },

    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct ConfirmationSnapshot<Id> {
    number: u64,
    confirmed: Vec<TransactionReference<Id>>,
}

#[derive(Debug, Deserialize)]
struct ValidationFailure {
    reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransactionReference<Id> {
    tx_id: Id,
}

impl<Id: Eq> ConfirmationEvent<Id> {
    fn confirmed_snapshot(&self, expected_head: HeadId, expected_tx: &Id) -> Option<u64> {
        match self {
            Self::SnapshotConfirmed { head_id, snapshot }
                if *head_id == expected_head
                    && snapshot.confirmed.iter().any(|tx| &tx.tx_id == expected_tx) =>
            {
                Some(snapshot.number)
            }
            _ => None,
        }
    }

    fn is_ready_greeting(&self, expected_head: HeadId) -> bool {
        match self {
            Self::Greetings {
                head_status,
                hydra_head_id,
            } => *head_status == GreetingHeadStatus::Open && *hydra_head_id == Some(expected_head),
            _ => false,
        }
    }

    fn accepts_transaction(&self, expected_head: HeadId, expected_tx: &Id) -> bool {
        match self {
            Self::TxValid {
                head_id,
                transaction_id,
            } => *head_id == expected_head && transaction_id == expected_tx,
            _ => false,
        }
    }

    fn invalidity_reason(&self, expected_head: HeadId, expected_tx: &Id) -> Option<&str> {
        match self {
            Self::TxInvalid {
                head_id,
                transaction,
                validation_error,
            } => {
                if *head_id == expected_head && &transaction.tx_id == expected_tx {
                    Some(validation_error.reason.as_str())
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

fn websocket_url(node_url: &Url) -> Result<Url, QueryError> {
    let scheme = match node_url.scheme() {
        "http" => "ws",
        "https" => "wss",
        _ => {
            return Err(QueryError::Configuration(
                "node url must use HTTP(S)".into(),
            ));
        }
    };
    let mut url = node_url.clone();

    url.set_scheme(scheme)
        .map_err(|_| QueryError::Configuration("could not set Websocket url schema".into()))?;

    url.query_pairs_mut()
        .clear()
        .append_pair("history", "no")
        .append_pair("snapshot-utxo", "no")
        .append_pair("encoding", "json");

    Ok(url)
}

type ConfirmationSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub(crate) struct ConfirmationObserver<Id = TxId> {
    socket: ConfirmationSocket,
    ledger: std::marker::PhantomData<fn() -> Id>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TransactionUpdate {
    Accepted,
    Confirmed { snapshot_number: u64 },
    Invalid { reason: String },
}

impl<Id: Eq + serde::de::DeserializeOwned> ConfirmationObserver<Id> {
    async fn connect(
        node_url: &Url,
        connect_timeout: Duration,
        max_message_bytes: usize,
    ) -> Result<Self, QueryError> {
        if connect_timeout.is_zero() || max_message_bytes == 0 {
            return Err(QueryError::Configuration(
                "connection timeout and message limit must be positive".into(),
            ));
        }
        let url = websocket_url(node_url)?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(max_message_bytes))
            .max_frame_size(Some(max_message_bytes));
        let result = timeout(
            connect_timeout,
            connect_async_with_config(url.as_str(), Some(config), false),
        )
        .await;
        match result {
            Ok(connection_result) => match connection_result {
                Ok((socket, _)) => Ok(Self {
                    socket,
                    ledger: std::marker::PhantomData,
                }),
                Err(_) => Err(QueryError::Unavailable),
            },
            Err(_) => Err(QueryError::Timeout),
        }
    }

    async fn next_event(&mut self) -> Result<ConfirmationEvent<Id>, QueryError> {
        loop {
            let message = match self.socket.next().await {
                Some(result) => result.map_err(|error| match error {
                    WebSocketError::Capacity(_) => QueryError::ResponseTooLarge,
                    _ => QueryError::Unavailable,
                })?,
                None => return Err(QueryError::Unavailable),
            };

            match message {
                Message::Text(text) => {
                    return serde_json::from_str::<ConfirmationEvent<Id>>(text.as_str()).map_err(
                        |_| QueryError::InvalidResponse("invalid Hydra websocket event".into()),
                    );
                }
                Message::Ping(_) => {
                    self.socket
                        .flush()
                        .await
                        .map_err(|_| QueryError::Unavailable)?;
                }
                Message::Pong(_) => {}
                Message::Close(_) => {
                    let _ = self.socket.flush().await;
                    return Err(QueryError::Unavailable);
                }
                Message::Binary(_) | Message::Frame(_) => {
                    return Err(QueryError::InvalidResponse("expected a JSON event".into()));
                }
            }
        }
    }

    async fn wait_for_greeting(
        &mut self,
        expected_head: HeadId,
        ready_timeout: Duration,
    ) -> Result<(), QueryError> {
        let result = timeout(ready_timeout, async {
            loop {
                let event = self.next_event().await?;
                if event.is_ready_greeting(expected_head) {
                    return Ok(());
                }
                if let ConfirmationEvent::Greetings {
                    head_status,
                    hydra_head_id,
                } = event
                {
                    if hydra_head_id != Some(expected_head) {
                        return Err(QueryError::HeadMismatch {
                            expected: expected_head.to_string(),
                            actual: hydra_head_id.map(|id| id.to_string()),
                        });
                    }
                    return Err(QueryError::HeadNotOpen(format!("{head_status:?}")));
                }
            }
        })
        .await;

        match result {
            Ok(outcome) => outcome,
            Err(_) => Err(QueryError::Timeout),
        }
    }

    pub(crate) async fn connect_ready(
        node_url: &Url,
        expected_head: HeadId,
        setup_timeout: Duration,
        max_message_bytes: usize,
    ) -> Result<Self, QueryError> {
        let result = timeout(setup_timeout, async {
            let mut observer = Self::connect(node_url, setup_timeout, max_message_bytes).await?;

            observer
                .wait_for_greeting(expected_head, setup_timeout)
                .await?;

            Ok(observer)
        })
        .await;
        match result {
            Ok(outcome) => outcome,
            Err(_) => Err(QueryError::Timeout),
        }
    }

    pub(crate) async fn next_update(
        &mut self,
        expected_head: HeadId,
        expected_tx: &Id,
        deadline: Instant,
    ) -> Result<TransactionUpdate, QueryError> {
        let result = timeout_at(deadline, async {
            loop {
                let event = self.next_event().await?;
                if let Some(snapshot_number) = event.confirmed_snapshot(expected_head, expected_tx)
                {
                    return Ok(TransactionUpdate::Confirmed { snapshot_number });
                }

                if let Some(reason) = event.invalidity_reason(expected_head, expected_tx) {
                    return Ok(TransactionUpdate::Invalid {
                        reason: reason.to_owned(),
                    });
                }

                if event.accepts_transaction(expected_head, expected_tx) {
                    return Ok(TransactionUpdate::Accepted);
                }
            }
        })
        .await;

        match result {
            Ok(outcome) => outcome,
            Err(_) => Err(QueryError::Timeout),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    #[tokio::test]
    async fn observes_non_cardano_transaction_ids_without_changing_head_matching() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let head = HeadId::try_from("ab".repeat(28)).unwrap();
        let transaction = "test-ledger/transaction-1".to_owned();
        let server = async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            for event in [
                json!({"tag": "Greetings", "headStatus": "Open", "hydraHeadId": head}),
                json!({"tag": "TxValid", "headId": head, "transactionId": "another-transaction"}),
                json!({"tag": "TxValid", "headId": head, "transactionId": transaction}),
                json!({"tag": "SnapshotConfirmed", "headId": "cd".repeat(28), "snapshot": {"number": 1, "confirmed": [{"txId": transaction}]}}),
                json!({"tag": "SnapshotConfirmed", "headId": head, "snapshot": {"number": 2, "confirmed": [{"txId": transaction}]}}),
            ] {
                socket
                    .send(Message::Text(event.to_string().into()))
                    .await
                    .unwrap();
            }
        };
        let client = async {
            let mut observer = ConfirmationObserver::<String>::connect_ready(
                &url,
                head,
                Duration::from_secs(2),
                4096,
            )
            .await
            .unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            assert_eq!(
                observer
                    .next_update(head, &transaction, deadline)
                    .await
                    .unwrap(),
                TransactionUpdate::Accepted
            );
            assert_eq!(
                observer
                    .next_update(head, &transaction, deadline)
                    .await
                    .unwrap(),
                TransactionUpdate::Confirmed { snapshot_number: 2 }
            );
        };
        timeout(Duration::from_secs(5), async {
            tokio::join!(server, client);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn next_update_times_out_while_unrelated_events_arrive() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let head = HeadId::try_from("ab".repeat(28)).unwrap();
        let tx = TxId::try_from("cd".repeat(32).as_str()).unwrap();

        let server = async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            loop {
                let message = Message::Text(json!({"tag": "PeerConnected"}).to_string().into());
                if socket.send(message).await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };

        let client = async {
            let mut observer =
                ConfirmationObserver::<TxId>::connect(&url, Duration::from_secs(2), 4096)
                    .await
                    .unwrap();
            let deadline = Instant::now() + Duration::from_millis(40);

            match observer.next_update(head, &tx, deadline).await {
                Err(QueryError::Timeout) => {}
                other => panic!("expected Timeout, got {other:?}"),
            }
        };

        timeout(Duration::from_secs(5), async {
            tokio::join!(server, client);
        })
        .await
        .expect("WebSocket test timed out");
    }

    #[test]
    fn decodes_confirmed_snapshot_without_utxo() {
        let head_id = "ab".repeat(28);
        let tx_id = "cd".repeat(32);

        let event: ConfirmationEvent = serde_json::from_value(json!({
            "tag": "SnapshotConfirmed",
            "headId": head_id,
            "snapshot": {
                "number": 42,
                "confirmed": [
                    {"txId": tx_id}
                ]
            }
        }))
        .unwrap();

        let ConfirmationEvent::SnapshotConfirmed {
            head_id: actual_head_id,
            snapshot,
        } = event
        else {
            panic!("expected SnapshotConfirmed");
        };

        assert_eq!(actual_head_id.to_string(), head_id);
        assert_eq!(snapshot.number, 42);
        assert_eq!(snapshot.confirmed.len(), 1);
        assert_eq!(snapshot.confirmed[0].tx_id.to_string(), tx_id);
    }

    #[test]
    fn ignores_unrelated_events() {
        let event: ConfirmationEvent = serde_json::from_value(json!({
            "tag": "PeerConnected",
            "peer": "some-peer"
        }))
        .unwrap();

        assert!(matches!(event, ConfirmationEvent::Other));
    }

    #[test]
    fn rejects_snapshot_without_confirmed_transactions_field() {
        let result = serde_json::from_value::<ConfirmationEvent>(json!({
            "tag": "SnapshotConfirmed",
            "headId": "ab".repeat(28),
            "snapshot": {
                "number": 42
            }
        }));

        assert!(result.is_err());
    }

    #[test]
    fn confirmation_requires_matching_head_and_transaction() {
        let head = HeadId::try_from("ab".repeat(28)).unwrap();
        let other_head = HeadId::try_from("ef".repeat(28)).unwrap();

        let tx = TxId::try_from("cd".repeat(32).as_str()).unwrap();
        let other_tx = TxId::try_from("12".repeat(32).as_str()).unwrap();

        let event = ConfirmationEvent::SnapshotConfirmed {
            head_id: head,
            snapshot: ConfirmationSnapshot {
                number: 42,
                confirmed: vec![
                    TransactionReference { tx_id: other_tx },
                    TransactionReference { tx_id: tx },
                ],
            },
        };

        assert_eq!(event.confirmed_snapshot(head, &tx), Some(42));
        assert_eq!(event.confirmed_snapshot(other_head, &tx), None);

        let absent_tx = TxId::try_from("34".repeat(32).as_str()).unwrap();
        assert_eq!(event.confirmed_snapshot(head, &absent_tx), None);

        assert_eq!(ConfirmationEvent::Other.confirmed_snapshot(head, &tx), None);
    }
    #[test]
    fn empty_snapshot_does_not_confirm_transaction() {
        let head = HeadId::try_from("ab".repeat(28)).unwrap();
        let tx = TxId::try_from("cd".repeat(32).as_str()).unwrap();

        let event: ConfirmationEvent = serde_json::from_value(json!({
            "tag": "SnapshotConfirmed",
            "headId": head.to_string(),
            "snapshot": {
                "number": 42,
                "confirmed": []
            }
        }))
        .unwrap();

        assert_eq!(event.confirmed_snapshot(head, &tx), None);
    }

    #[test]
    fn open_greeting_requires_expected_head() {
        let head = HeadId::try_from("ab".repeat(28)).unwrap();
        let other_head = HeadId::try_from("cd".repeat(28)).unwrap();

        let event: ConfirmationEvent = serde_json::from_value(json!({
            "tag": "Greetings",
            "headStatus": "Open",
            "hydraHeadId": head.to_string()
        }))
        .unwrap();

        assert!(event.is_ready_greeting(head));
        assert!(!event.is_ready_greeting(other_head));
        assert!(!ConfirmationEvent::<TxId>::Other.is_ready_greeting(head));
    }
    #[test]
    fn non_open_greetings_are_not_ready() {
        let head = HeadId::try_from("ab".repeat(28)).unwrap();

        for status in ["Idle", "Closed", "FanoutPossible", "FanningOut"] {
            let event: ConfirmationEvent = serde_json::from_value(json!({
                "tag": "Greetings",
                "headStatus": status,
                "hydraHeadId": head.to_string()
            }))
            .unwrap();

            assert!(!event.is_ready_greeting(head), "{status} was ready");
        }
    }

    #[test]
    fn greeting_without_head_id_is_not_ready() {
        let head = HeadId::try_from("ab".repeat(28)).unwrap();

        for payload in [
            json!({"tag": "Greetings", "headStatus": "Open"}),
            json!({
                "tag": "Greetings",
                "headStatus": "Open",
                "hydraHeadId": null
            }),
        ] {
            let event: ConfirmationEvent = serde_json::from_value(payload).unwrap();

            assert!(!event.is_ready_greeting(head));
        }
    }

    #[test]
    fn decodes_tx_valid_without_treating_it_as_confirmation() {
        let head = HeadId::try_from("ab".repeat(28)).unwrap();
        let tx = TxId::try_from("cd".repeat(32).as_str()).unwrap();

        let event: ConfirmationEvent = serde_json::from_value(json!({
            "tag": "TxValid",
            "headId": head.to_string(),
            "transactionId": tx.to_string()
        }))
        .unwrap();

        assert_eq!(event.confirmed_snapshot(head, &tx), None);

        match event {
            ConfirmationEvent::TxValid {
                head_id,
                transaction_id,
            } => {
                assert_eq!(head_id, head);
                assert_eq!(transaction_id, tx);
            }
            _ => panic!("expected TxValid"),
        }
    }

    #[test]
    fn decodes_tx_invalid_with_reason() {
        let head = HeadId::try_from("ab".repeat(28)).unwrap();
        let tx = TxId::try_from("cd".repeat(32).as_str()).unwrap();

        let event: ConfirmationEvent = serde_json::from_value(json!({
            "tag": "TxInvalid",
            "headId": head.to_string(),
            "transaction": {
                "txId": tx.to_string()
            },
            "validationError": {
                "reason": "input already spent"
            }
        }))
        .unwrap();

        match event {
            ConfirmationEvent::TxInvalid {
                head_id,
                transaction,
                validation_error,
            } => {
                assert_eq!(head_id, head);
                assert_eq!(transaction.tx_id, tx);
                assert_eq!(validation_error.reason, "input already spent");
            }
            _ => panic!("expected TxInvalid"),
        }
    }

    #[test]
    fn transaction_results_require_matching_head_and_id() {
        let head = HeadId::try_from("ab".repeat(28)).unwrap();
        let other_head = HeadId::try_from("ef".repeat(28)).unwrap();
        let tx = TxId::try_from("cd".repeat(32).as_str()).unwrap();
        let other_tx = TxId::try_from("12".repeat(32).as_str()).unwrap();

        let valid = ConfirmationEvent::TxValid {
            head_id: head,
            transaction_id: tx,
        };

        let invalid = ConfirmationEvent::TxInvalid {
            head_id: head,
            transaction: TransactionReference { tx_id: tx },
            validation_error: ValidationFailure {
                reason: "input already spent".to_owned(),
            },
        };

        assert!(valid.accepts_transaction(head, &tx));
        assert_eq!(
            invalid.invalidity_reason(head, &tx),
            Some("input already spent")
        );

        for (expected_head, expected_tx) in [(other_head, tx), (head, other_tx)] {
            assert!(!valid.accepts_transaction(expected_head, &expected_tx));
            assert_eq!(invalid.invalidity_reason(expected_head, &expected_tx), None);
        }

        assert_eq!(valid.invalidity_reason(head, &tx), None);
        assert!(!invalid.accepts_transaction(head, &tx));
        assert!(!ConfirmationEvent::Other.accepts_transaction(head, &tx));
        assert_eq!(ConfirmationEvent::Other.invalidity_reason(head, &tx), None);
    }

    #[test]
    fn derives_websocket_url_without_changing_original() {
        for (input, expected) in [
            ("http://localhost:4001/", "ws://localhost:4001/"),
            (
                "https://example.com:8443/hydra/",
                "wss://example.com:8443/hydra/",
            ),
        ] {
            let original = Url::parse(input).unwrap();
            let result = websocket_url(&original).unwrap();

            assert_eq!(
                result.as_str(),
                format!("{expected}?history=no&snapshot-utxo=no&encoding=json")
            );
            assert_eq!(original.as_str(), input);
        }
    }

    #[test]
    fn rejects_non_http_websocket_source_url() {
        let url = Url::parse("ftp://example.com/").unwrap();

        match websocket_url(&url) {
            Err(QueryError::Configuration(_)) => {}
            other => panic!("expected configuration error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn answers_ping_and_reads_greeting() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();

        let head = HeadId::try_from("ab".repeat(28)).unwrap();

        let server = async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();

            socket
                .send(Message::Ping(vec![1, 2, 3].into()))
                .await
                .unwrap();

            let response = socket.next().await.unwrap().unwrap();

            match response {
                Message::Pong(payload) => {
                    assert_eq!(payload.as_ref(), &[1, 2, 3]);
                }
                other => panic!("expected Pong, got {other:?}"),
            }

            socket
                .send(Message::Text(
                    json!({"tag": "PeerConnected"}).to_string().into(),
                ))
                .await
                .unwrap();

            let greeting = json!({
                "tag": "Greetings",
                "headStatus": "Open",
                "hydraHeadId": head.to_string()
            });

            socket
                .send(Message::Text(greeting.to_string().into()))
                .await
                .unwrap();
        };

        let client = async {
            let mut observer =
                ConfirmationObserver::<TxId>::connect(&url, Duration::from_secs(2), 4096)
                    .await
                    .unwrap();

            observer
                .wait_for_greeting(head, Duration::from_secs(2))
                .await
                .unwrap();
        };

        timeout(Duration::from_secs(5), async {
            tokio::join!(server, client);
        })
        .await
        .expect("WebSocket test timed out");
    }

    #[tokio::test]
    async fn rejects_invalid_websocket_events() {
        for message in [
            Message::Text("{".into()),
            Message::Text(r#"{"tag":"SnapshotConfirmed"}"#.into()),
            Message::Binary(vec![1, 2, 3].into()),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();

            let server = async {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = accept_async(stream).await.unwrap();

                socket.send(message).await.unwrap();
            };

            let client = async {
                let mut observer =
                    ConfirmationObserver::<TxId>::connect(&url, Duration::from_secs(2), 4096)
                        .await
                        .unwrap();

                match observer.next_event().await {
                    Err(QueryError::InvalidResponse(_)) => {}
                    other => panic!("expected InvalidResponse, got {other:?}"),
                }
            };

            timeout(Duration::from_secs(5), async {
                tokio::join!(server, client);
            })
            .await
            .expect("WebSocket test timed out");
        }
    }

    #[tokio::test]
    async fn reports_closed_connection_as_unavailable() {
        for graceful in [true, false] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();

            let server = async {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = accept_async(stream).await.unwrap();

                if graceful {
                    socket.send(Message::Close(None)).await.unwrap();

                    // Keep the connection open for the close acknowledgment.
                    let _ = socket.next().await;
                }
                // Otherwise, dropping the socket disconnects abruptly.
            };

            let client = async {
                let mut observer =
                    ConfirmationObserver::<TxId>::connect(&url, Duration::from_secs(2), 4096)
                        .await
                        .unwrap();

                match observer.next_event().await {
                    Err(QueryError::Unavailable) => {}
                    other => panic!("expected Unavailable, got {other:?}"),
                }
            };

            timeout(Duration::from_secs(5), async {
                tokio::join!(server, client);
            })
            .await
            .expect("WebSocket test timed out");
        }
    }
}
