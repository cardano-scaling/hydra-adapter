//! Ledger operations required by the shared Hydra client.
//!
//! Implementations own transaction encoding and output interpretation. They do
//! not perform network I/O or evaluate transactions: Hydra validates the ledger.
use crate::QueryError;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub trait Ledger {
    type Transaction;
    type TransactionId: Clone + Eq + DeserializeOwned;
    type Utxo;
    type UtxoFilter: ?Sized;
    type UtxoInformation;
    type ProtocolParameters;

    /// Validate the complete response, including outputs a later filter excludes.
    fn decode_utxo(json: Value) -> Result<Self::Utxo, QueryError>;
    fn utxo_information(
        utxo: Self::Utxo,
        filter: &Self::UtxoFilter,
    ) -> Result<Self::UtxoInformation, QueryError>;
    fn protocol_parameters(json: Value) -> Result<Self::ProtocolParameters, QueryError>;

    /// Identify the exact transaction represented by `transaction_payload`.
    fn transaction_id(transaction: &Self::Transaction) -> Self::TransactionId;
    fn transaction_payload(transaction: &Self::Transaction) -> Value;
}

/// Cryptographic operations used by the shared signing state machine.
/// Implementations must verify signatures when decoding and preserve signed
/// payload bytes when combining signatures.
pub(crate) trait SigningTransaction: Clone {
    /// The transaction-ID type returned by this transaction's ledger on submission.
    type TransactionId;
    type Signer: Copy + Ord;

    fn decode(encoded: &str) -> Result<Self, String>;
    fn encode(&self) -> Result<String, String>;
    fn same_payload(&self, other: &Self) -> bool;
    fn has_signature(&self, signer: &Self::Signer) -> bool;
    fn signers(&self) -> impl Iterator<Item = Self::Signer>;
    fn preserves_signatures(&self, original: &Self) -> bool;
    fn merge_signatures(&mut self, other: Self);
}
