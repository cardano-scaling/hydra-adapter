#![cfg(feature = "websocket")]

use futures_util::{SinkExt, StreamExt};
use hydra_adapter::{
    HeadInfo, HeadStatus, HydraConfig, HydraConnection, HydraError, ServerMessage,
    WebSocketClient as HydraClient,
};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

const GREETING: &str = r#"{
    "tag": "Greetings",
    "headStatus": "Idle",
    "hydraHeadId": null,
    "hydraNodeVersion": "2.5.0"
}"#;

async fn connection_pair() -> (HydraConnection, WebSocketStream<TcpStream>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let client = HydraClient::new(HydraConfig {
        node_url: format!("http://{address}"),
    })
    .unwrap();

    timeout(Duration::from_secs(5), async {
        let (connection, socket) = tokio::join!(client.connect(), async {
            let (tcp, _) = listener.accept().await.unwrap();
            accept_async(tcp).await.unwrap()
        });
        (connection.unwrap(), socket)
    })
    .await
    .expect("Local handshake timed out")
}

async fn next(connection: &mut HydraConnection) -> Result<Option<ServerMessage>, HydraError> {
    timeout(Duration::from_secs(5), connection.next_message())
        .await
        .expect("Local read timed out")
}

#[tokio::test]
async fn answers_ping_and_skips_control_messages_before_greeting() {
    let (mut connection, mut server) = connection_pair().await;
    let (message, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(next(&mut connection), async {
            server.send(Message::Pong(vec![9].into())).await.unwrap();
            server
                .send(Message::Ping(vec![1, 2, 3].into()))
                .await
                .unwrap();
            assert_eq!(
                server.next().await.unwrap().unwrap(),
                Message::Pong(vec![1, 2, 3].into())
            );
            server.send(Message::Text(GREETING.into())).await.unwrap();
        })
    })
    .await
    .expect("Ping/greeting exchange timed out");

    assert!(matches!(
        message,
        Ok(Some(ServerMessage::Greetings {
            head_status: HeadStatus::Idle,
            hydra_head_id: None,
            ..
        }))
    ));
}

#[tokio::test]
async fn invalid_json_and_unsupported_tags_return_decoding_errors() {
    let (mut connection, mut server) = connection_pair().await;
    for text in ["not json", r#"{"tag":"UnknownEvent"}"#] {
        server.send(Message::Text(text.into())).await.unwrap();
        assert!(matches!(
            next(&mut connection).await,
            Err(HydraError::InvalidMessage(_))
        ));
    }
}

#[tokio::test]
async fn binary_message_is_an_error_not_end_of_stream() {
    let (mut connection, mut server) = connection_pair().await;
    server
        .send(Message::Binary(vec![1, 2, 3].into()))
        .await
        .unwrap();
    assert!(matches!(
        next(&mut connection).await,
        Err(HydraError::UnsupportedMessage("binary"))
    ));
}

#[tokio::test]
async fn close_is_acknowledged_and_returns_none() {
    let (mut connection, mut server) = connection_pair().await;
    server.send(Message::Close(None)).await.unwrap();
    assert!(next(&mut connection).await.unwrap().is_none());
    let acknowledgement = timeout(Duration::from_secs(5), server.next())
        .await
        .expect("Close acknowledgement timed out")
        .unwrap()
        .unwrap();
    assert!(matches!(acknowledgement, Message::Close(_)));
    drop(server);
    assert!(next(&mut connection).await.unwrap().is_none());
}

#[tokio::test]
async fn abrupt_disconnect_returns_transport_error() {
    let (mut connection, server) = connection_pair().await;
    drop(server);
    assert!(matches!(
        next(&mut connection).await,
        Err(HydraError::Websocket(_))
    ));
}

#[tokio::test]
async fn greeting_initializes_head_info() {
    let (mut connection, mut server) = connection_pair().await;

    assert_eq!(connection.head_info(), None);

    server.send(Message::Text(GREETING.into())).await.unwrap();

    let message = next(&mut connection).await.unwrap();
    assert!(matches!(message, Some(ServerMessage::Greetings { .. })));

    assert_eq!(
        connection.head_info(),
        Some(&HeadInfo {
            status: HeadStatus::Idle,
            id: None,
        })
    );
}

#[tokio::test]
async fn greeting_initializes_utxo() {
    let (mut connection, mut server) = connection_pair().await;
    assert!(connection.utxo().is_none());

    let expected: hydra_adapter::Utxo =
        serde_json::from_str(include_str!("fixtures/utxo.json")).unwrap();

    let mut greeting: serde_json::Value = serde_json::from_str(GREETING).unwrap();
    greeting["snapshotUtxo"] = serde_json::from_str(include_str!("fixtures/utxo.json")).unwrap();

    server
        .send(Message::Text(greeting.to_string().into()))
        .await
        .unwrap();

    let message = next(&mut connection).await.unwrap();
    assert!(matches!(message, Some(ServerMessage::Greetings { .. })));
    assert_eq!(connection.utxo(), Some(&expected));
}

#[tokio::test]
async fn greeting_retains_empty_utxo() {
    let (mut connection, mut server) = connection_pair().await;

    let mut greeting: serde_json::Value = serde_json::from_str(GREETING).unwrap();
    greeting["snapshotUtxo"] = serde_json::json!({});

    server
        .send(Message::Text(greeting.to_string().into()))
        .await
        .unwrap();

    next(&mut connection).await.unwrap();

    let utxo = connection.utxo().expect("snapshot should be available");
    assert!(utxo.is_empty());
}

#[tokio::test]
async fn confirmed_snapshot_replaces_cached_utxo() {
    let (mut connection, mut server) = connection_pair().await;
    let head_id = "ab".repeat(28);
    let utxo: serde_json::Value = serde_json::from_str(include_str!("fixtures/utxo.json")).unwrap();

    let greeting = serde_json::json!({
        "tag": "Greetings",
        "headStatus": "Open",
        "hydraHeadId": head_id.clone(),
        "hydraNodeVersion": "2.5.0",
        "snapshotUtxo": utxo,
    });

    server
        .send(Message::Text(greeting.to_string().into()))
        .await
        .unwrap();
    next(&mut connection).await.unwrap();
    assert!(!connection.utxo().unwrap().is_empty());

    let confirmed = serde_json::json!({
        "tag": "SnapshotConfirmed",
        "headId": head_id,
        "snapshot": {
            "number": 1,
            "utxo": {},
        },
    });

    server
        .send(Message::Text(confirmed.to_string().into()))
        .await
        .unwrap();

    let message = next(&mut connection).await.unwrap();
    assert!(matches!(
        message,
        Some(ServerMessage::SnapshotConfirmed { .. })
    ));
    assert!(connection.utxo().unwrap().is_empty());
}

#[tokio::test]
async fn confirmed_snapshot_without_utxo_clears_cache() {
    let (mut connection, mut server) = connection_pair().await;
    let head_id = "ab".repeat(28);
    let utxo: serde_json::Value = serde_json::from_str(include_str!("fixtures/utxo.json")).unwrap();

    let greeting = serde_json::json!({
        "tag": "Greetings",
        "headStatus": "Open",
        "hydraHeadId": head_id.clone(),
        "hydraNodeVersion": "2.5.0",
        "snapshotUtxo": utxo,
    });

    server
        .send(Message::Text(greeting.to_string().into()))
        .await
        .unwrap();
    next(&mut connection).await.unwrap();
    assert!(!connection.utxo().unwrap().is_empty());

    let confirmed = serde_json::json!({
        "tag": "SnapshotConfirmed",
        "headId": head_id,
        "snapshot": {
            "number": 1,
        },
    });

    server
        .send(Message::Text(confirmed.to_string().into()))
        .await
        .unwrap();

    let message = next(&mut connection).await.unwrap();
    assert!(matches!(
        message,
        Some(ServerMessage::SnapshotConfirmed { .. })
    ));
    assert!(connection.utxo().is_none());
}

#[tokio::test]
async fn snapshot_for_another_head_preserves_cached_utxo() {
    let (mut connection, mut server) = connection_pair().await;
    let head_id = "ab".repeat(28);
    let utxo: serde_json::Value = serde_json::from_str(include_str!("fixtures/utxo.json")).unwrap();

    let greeting = serde_json::json!({
        "tag": "Greetings",
        "headStatus": "Open",
        "hydraHeadId": head_id.clone(),
        "hydraNodeVersion": "2.5.0",
        "snapshotUtxo": utxo,
    });

    server
        .send(Message::Text(greeting.to_string().into()))
        .await
        .unwrap();
    next(&mut connection).await.unwrap();
    assert!(!connection.utxo().unwrap().is_empty());
    let previous_utxo = connection.utxo().unwrap().clone();

    let confirmed = serde_json::json!({
        "tag": "SnapshotConfirmed",
        "headId": "cd".repeat(28),
        "snapshot": {
            "number": 1,
            "utxo": {},
        },
    });

    server
        .send(Message::Text(confirmed.to_string().into()))
        .await
        .unwrap();

    let message = next(&mut connection).await.unwrap();
    assert!(matches!(
        message,
        Some(ServerMessage::SnapshotConfirmed { .. })
    ));
    assert_eq!(connection.utxo(), Some(&previous_utxo));
}

#[tokio::test]
async fn opening_another_head_updates_info_and_clears_utxo() {
    let (mut connection, mut server) = connection_pair().await;
    let utxo: serde_json::Value = serde_json::from_str(include_str!("fixtures/utxo.json")).unwrap();
    let greeting = serde_json::json!({
        "tag": "Greetings",
        "headStatus": "Closed",
        "hydraHeadId": "ab".repeat(28),
        "hydraNodeVersion": "2.5.0",
        "snapshotUtxo": utxo,
    });

    server
        .send(Message::Text(greeting.to_string().into()))
        .await
        .unwrap();
    next(&mut connection).await.unwrap();
    assert!(!connection.utxo().unwrap().is_empty());
    assert_eq!(
        connection.head_info(),
        Some(&HeadInfo {
            status: HeadStatus::Closed,
            id: Some(hydra_adapter::HeadId::try_from("ab".repeat(28)).unwrap()),
        })
    );

    let opened = serde_json::json!({
        "tag": "HeadIsOpen",
        "headId": "cd".repeat(28),
        "parties": [],
    });

    server
        .send(Message::Text(opened.to_string().into()))
        .await
        .unwrap();

    let message = next(&mut connection).await.unwrap();
    assert!(matches!(message, Some(ServerMessage::HeadIsOpen { .. })));
    assert_eq!(
        connection.head_info(),
        Some(&HeadInfo {
            status: HeadStatus::Open,
            id: Some(hydra_adapter::HeadId::try_from("cd".repeat(28)).unwrap()),
        })
    );
    assert!(connection.utxo().is_none());
}

async fn connection_with_cached_utxo() -> (HydraConnection, WebSocketStream<TcpStream>) {
    let (mut connection, mut server) = connection_pair().await;
    let utxo: serde_json::Value = serde_json::from_str(include_str!("fixtures/utxo.json")).unwrap();
    let greeting = serde_json::json!({
        "tag": "Greetings",
        "headStatus": "Open",
        "hydraHeadId": "ab".repeat(28),
        "hydraNodeVersion": "2.5.0",
        "snapshotUtxo": utxo,
    });
    server
        .send(Message::Text(greeting.to_string().into()))
        .await
        .unwrap();
    next(&mut connection).await.unwrap();
    assert!(!connection.utxo().unwrap().is_empty());
    (connection, server)
}

#[tokio::test]
async fn closure_clears_utxo_and_later_snapshots_cannot_restore_it() {
    let (mut connection, mut server) = connection_with_cached_utxo().await;
    let closed = serde_json::json!({
        "tag": "HeadIsClosed",
        "headId": "ab".repeat(28),
        "snapshotNumber": 1,
        "contestationDeadline": "2026-12-08T12:00:00Z",
    });
    server
        .send(Message::Text(closed.to_string().into()))
        .await
        .unwrap();
    let message = next(&mut connection).await.unwrap();
    assert!(matches!(message, Some(ServerMessage::HeadIsClosed { .. })));
    let expected = HeadInfo {
        status: HeadStatus::Closed,
        id: Some(hydra_adapter::HeadId::try_from("ab".repeat(28)).unwrap()),
    };
    assert_eq!(connection.head_info(), Some(&expected));
    assert!(connection.utxo().is_none());

    let utxo: serde_json::Value = serde_json::from_str(include_str!("fixtures/utxo.json")).unwrap();
    let confirmed = serde_json::json!({
        "tag": "SnapshotConfirmed",
        "headId": "ab".repeat(28),
        "snapshot": { "number": 2, "utxo": utxo },
    });
    server
        .send(Message::Text(confirmed.to_string().into()))
        .await
        .unwrap();
    let message = next(&mut connection).await.unwrap();
    assert!(matches!(
        message,
        Some(ServerMessage::SnapshotConfirmed { .. })
    ));
    assert_eq!(connection.head_info(), Some(&expected));
    assert!(connection.utxo().is_none());
}

#[tokio::test]
async fn closure_for_another_head_preserves_info_and_utxo() {
    let (mut connection, mut server) = connection_with_cached_utxo().await;
    let previous_utxo = connection.utxo().unwrap().clone();
    let closed = serde_json::json!({
        "tag": "HeadIsClosed",
        "headId": "cd".repeat(28),
        "snapshotNumber": 1,
        "contestationDeadline": "2026-12-08T12:00:00Z",
    });
    server
        .send(Message::Text(closed.to_string().into()))
        .await
        .unwrap();
    let message = next(&mut connection).await.unwrap();
    assert!(matches!(message, Some(ServerMessage::HeadIsClosed { .. })));
    assert_eq!(
        connection.head_info(),
        Some(&HeadInfo {
            status: HeadStatus::Open,
            id: Some(hydra_adapter::HeadId::try_from("ab".repeat(28)).unwrap()),
        })
    );
    assert_eq!(connection.utxo(), Some(&previous_utxo));
}

#[tokio::test]
async fn ready_to_fanout_updates_closed_head_and_clears_utxo() {
    let (mut connection, mut server) = connection_pair().await;
    let utxo: serde_json::Value = serde_json::from_str(include_str!("fixtures/utxo.json")).unwrap();
    let greeting = serde_json::json!({
        "tag": "Greetings",
        "headStatus": "Closed",
        "hydraHeadId": "ab".repeat(28),
        "hydraNodeVersion": "2.5.0",
        "snapshotUtxo": utxo,
    });
    server
        .send(Message::Text(greeting.to_string().into()))
        .await
        .unwrap();
    next(&mut connection).await.unwrap();
    assert_eq!(connection.head_info().unwrap().status, HeadStatus::Closed);
    assert!(!connection.utxo().unwrap().is_empty());

    let ready = serde_json::json!({
        "tag": "ReadyToFanout",
        "headId": "ab".repeat(28),
    });
    server
        .send(Message::Text(ready.to_string().into()))
        .await
        .unwrap();
    let message = next(&mut connection).await.unwrap();
    assert!(matches!(message, Some(ServerMessage::ReadyToFanout { .. })));
    assert_eq!(
        connection.head_info(),
        Some(&HeadInfo {
            status: HeadStatus::FanoutPossible,
            id: Some(hydra_adapter::HeadId::try_from("ab".repeat(28)).unwrap()),
        })
    );
    assert!(connection.utxo().is_none());
}

#[tokio::test]
async fn ready_to_fanout_for_another_head_preserves_info_and_utxo() {
    let (mut connection, mut server) = connection_with_cached_utxo().await;
    let previous_utxo = connection.utxo().unwrap().clone();
    let ready = serde_json::json!({
        "tag": "ReadyToFanout",
        "headId": "cd".repeat(28),
    });
    server
        .send(Message::Text(ready.to_string().into()))
        .await
        .unwrap();
    let message = next(&mut connection).await.unwrap();
    assert!(matches!(message, Some(ServerMessage::ReadyToFanout { .. })));
    assert_eq!(
        connection.head_info(),
        Some(&HeadInfo {
            status: HeadStatus::Open,
            id: Some(hydra_adapter::HeadId::try_from("ab".repeat(28)).unwrap()),
        })
    );
    assert_eq!(connection.utxo(), Some(&previous_utxo));
}

#[tokio::test]
async fn finalization_returns_idle_and_clears_head_identity_and_utxo() {
    for status in ["FanoutPossible", "FanningOut"] {
        let (mut connection, mut server) = connection_pair().await;
        let utxo: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/utxo.json")).unwrap();
        let expected_utxo: hydra_adapter::Utxo = serde_json::from_value(utxo.clone()).unwrap();
        let head_id = hydra_adapter::HeadId::try_from("ab".repeat(28)).unwrap();
        let greeting = serde_json::json!({
            "tag": "Greetings",
            "headStatus": status,
            "hydraHeadId": "ab".repeat(28),
            "hydraNodeVersion": "2.5.0",
            "snapshotUtxo": utxo.clone(),
        });
        server
            .send(Message::Text(greeting.to_string().into()))
            .await
            .unwrap();
        next(&mut connection).await.unwrap();
        assert_eq!(connection.head_info().unwrap().id, Some(head_id));
        assert!(!connection.utxo().unwrap().is_empty());

        let finalized = serde_json::json!({
            "tag": "HeadIsFinalized",
            "headId": "ab".repeat(28),
            "finalizedUTxO": utxo.clone(),
        });
        server
            .send(Message::Text(finalized.to_string().into()))
            .await
            .unwrap();
        let message = next(&mut connection).await.unwrap();
        let Some(ServerMessage::HeadIsFinalized {
            head_id: event_head_id,
            finalized_utxo,
        }) = message
        else {
            panic!("expected HeadIsFinalized");
        };
        assert_eq!(event_head_id, head_id);
        assert_eq!(finalized_utxo, expected_utxo);
        assert_eq!(
            connection.head_info(),
            Some(&HeadInfo {
                status: HeadStatus::Idle,
                id: None
            })
        );
        assert!(connection.utxo().is_none());

        let confirmed = serde_json::json!({
            "tag": "SnapshotConfirmed",
            "headId": "ab".repeat(28),
            "snapshot": { "number": 2, "utxo": utxo },
        });
        server
            .send(Message::Text(confirmed.to_string().into()))
            .await
            .unwrap();
        assert!(matches!(
            next(&mut connection).await.unwrap(),
            Some(ServerMessage::SnapshotConfirmed { .. })
        ));
        assert_eq!(
            connection.head_info(),
            Some(&HeadInfo {
                status: HeadStatus::Idle,
                id: None
            })
        );
        assert!(connection.utxo().is_none());
    }
}

#[tokio::test]
async fn finalization_for_another_head_preserves_info_and_utxo() {
    let (mut connection, mut server) = connection_with_cached_utxo().await;
    let previous_utxo = connection.utxo().unwrap().clone();
    let finalized = serde_json::json!({
        "tag": "HeadIsFinalized",
        "headId": "cd".repeat(28),
        "finalizedUTxO": {},
    });
    server
        .send(Message::Text(finalized.to_string().into()))
        .await
        .unwrap();
    let message = next(&mut connection).await.unwrap();
    let Some(ServerMessage::HeadIsFinalized {
        head_id,
        finalized_utxo,
    }) = message
    else {
        panic!("expected HeadIsFinalized");
    };
    assert_eq!(
        head_id,
        hydra_adapter::HeadId::try_from("cd".repeat(28)).unwrap()
    );
    assert!(finalized_utxo.is_empty());
    assert_eq!(
        connection.head_info(),
        Some(&HeadInfo {
            status: HeadStatus::Open,
            id: Some(hydra_adapter::HeadId::try_from("ab".repeat(28)).unwrap()),
        })
    );
    assert_eq!(connection.utxo(), Some(&previous_utxo));
}
