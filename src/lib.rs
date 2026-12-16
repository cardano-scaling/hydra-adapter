mod application;
mod assets;
mod browser_http;
mod client;
pub mod config;
mod conversation;
mod error;
mod information;
pub mod server;
pub mod signing;
mod submission;
pub use submission::{SubmissionOutcome, SubmissionRequest, SubmissionUncertainty};
mod agent_api;
pub mod cardano;
mod confirmation;
mod identity;
pub mod ledger;
mod offer;
mod trade_store;
mod types;
mod workflow;
pub use cardano::{DatumOption, LedgerTxOut, ScriptRef, TxOut, Utxo, Value};

pub use cardano::{
    AssetAmount, OutputInformation, ProtocolParameters, TxId, TxIn, TxInParseError, UtxoFilter,
    UtxoInformation,
};
pub use client::{HttpOptions, HydraClient, LedgerClient};
pub use error::QueryError;
pub use information::{HeadInformation, HeadStateKind};
pub use trade_store::TradeStore;
pub use types::{HeadId, HydraConfig};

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
}
