//! Cardano ledger implementation. Shared workflows live outside this module.
pub(crate) mod address;
mod assets;
pub(crate) mod information;
mod network;
pub(crate) mod proof;
pub(crate) mod submission;
pub(crate) mod transaction;
mod types;
mod utxo;

pub use information::{
    AssetAmount, OutputInformation, ProtocolParameters, UtxoFilter, UtxoInformation,
};
pub use network::Network;
pub use types::{TxId, TxIn, TxInParseError};
pub use utxo::{DatumOption, LedgerTxOut, ScriptRef, TxOut, Utxo, Value};
pub type SignerId = pallas_crypto::hash::Hash<28>;

pub(crate) use assets::{AssetError, AssetId};
pub(crate) type AssetBalances = crate::assets::AssetBalances<AssetId>;

pub use information::Snapshot;
pub use submission::SubmissionTransaction;

/// Cardano codecs for a Hydra node using the Conway ledger.
pub struct Cardano;

impl crate::ledger::Ledger for Cardano {
    type Transaction = SubmissionTransaction;
    type TransactionId = TxId;
    type Utxo = Snapshot;
    type UtxoFilter = UtxoFilter;
    type UtxoInformation = UtxoInformation;
    type ProtocolParameters = ProtocolParameters;

    fn decode_utxo(json: serde_json::Value) -> Result<Snapshot, crate::QueryError> {
        Snapshot::decode(json)
    }
    fn utxo_information(
        snapshot: Snapshot,
        filter: &UtxoFilter,
    ) -> Result<UtxoInformation, crate::QueryError> {
        snapshot.information(filter)
    }
    fn protocol_parameters(
        json: serde_json::Value,
    ) -> Result<ProtocolParameters, crate::QueryError> {
        ProtocolParameters::decode(json)
    }
    fn transaction_id(transaction: &SubmissionTransaction) -> TxId {
        transaction.id()
    }
    fn transaction_payload(transaction: &SubmissionTransaction) -> serde_json::Value {
        transaction.payload()
    }
}
