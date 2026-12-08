mod client;
#[cfg(feature = "websocket")]
mod connection;
mod error;
mod information;
pub mod server;
mod submission;
pub use submission::{SubmissionOutcome, SubmissionRequest, SubmissionUncertainty};
mod types;
mod utxo;
#[cfg(feature = "websocket")]
mod websocket;
pub use utxo::{DatumOption, LedgerTxOut, ScriptRef, TxOut, Utxo, Value};

pub use client::{HttpOptions, HydraClient};
#[cfg(feature = "websocket")]
pub use connection::HydraConnection;
pub use error::QueryError;
pub use information::{
    AssetAmount, HeadInformation, HeadStateKind, OutputInformation, ProtocolParameters, UtxoFilter,
    UtxoInformation,
};
#[cfg(feature = "websocket")]
pub use types::HydraSocket;
pub use types::{
    HeadId, HeadInfo, HeadStatus, HydraConfig, HydraError, ServerMessage, Snapshot, TxId, TxIn,
    TxInParseError,
};
#[cfg(feature = "websocket")]
pub use websocket::WebSocketClient;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_http_url() {
        let config = HydraConfig {
            node_url: "http://localhost:4001".to_owned(),
        };

        assert!(HydraClient::new(config).is_ok());
    }

    #[test]
    fn rejects_invalid_url() {
        let config = HydraConfig {
            node_url: "not a url".to_owned(),
        };

        let result = HydraClient::new(config);

        assert!(matches!(result, Err(QueryError::Configuration(_))));
    }

    #[test]
    fn rejects_invalid_shceme() {
        let ftp_schema = "ftp";
        let ftp_url = ftp_schema.to_owned() + "://localhost:4001";
        let config = HydraConfig {
            node_url: ftp_url.to_owned(),
        };

        let result = HydraClient::new(config);

        assert!(matches!(result, Err(QueryError::Configuration(_))));
    }

    #[test]
    fn parses_greetings_message() {
        let json = r#"{
           "tag": "Greetings",
           "headStatus": "Open",
           "hydraHeadId": "794b024923644b0d4585e37faff69db2aa1ca13a3eb2e97ce5693121",
           "hydraNodeVersion": "2.5.0",
           "currentSlot": 130002889
       }"#;

        let message: ServerMessage = serde_json::from_str(json).expect("Greeting should decode");

        let ServerMessage::Greetings {
            head_status,
            hydra_head_id,
            hydra_node_version,
            ..
        } = message
        else {
            panic!("Expected Greetings message")
        };

        let expected_id =
            HeadId::try_from("794b024923644b0d4585e37faff69db2aa1ca13a3eb2e97ce5693121".to_owned())
                .unwrap();

        assert_eq!(head_status, HeadStatus::Open);
        assert_eq!(hydra_head_id, Some(expected_id));
        assert_eq!(hydra_node_version, "2.5.0");
    }

    #[test]
    fn parses_greetings_message_without_head_id() {
        let json = r#"{
            "tag": "Greetings",
            "headStatus": "Idle",
            "hydraHeadId": null,
            "hydraNodeVersion": "2.5.0"
        }"#;

        let message: ServerMessage = serde_json::from_str(json).expect("Greeting should decode");

        let ServerMessage::Greetings {
            head_status,
            hydra_head_id,
            hydra_node_version: _,
            ..
        } = message
        else {
            panic!("Expected Greetings message")
        };

        assert_eq!(head_status, HeadStatus::Idle);
        assert_eq!(hydra_head_id, None);
    }

    #[test]
    fn parses_fanning_out_status() {
        let status: HeadStatus =
            serde_json::from_str(r#""FanningOut""#).expect("Status should decode");

        assert_eq!(status, HeadStatus::FanningOut);
    }
}
