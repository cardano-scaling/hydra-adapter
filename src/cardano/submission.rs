//! Validated Cardano submission bytes and Hydra's Cardano wire envelope.
use super::TxId;
use crate::QueryError;
use pallas_codec::minicbor;
use pallas_crypto::hash::Hasher;

// Adapter resource cap; Hydra enforces the Head's separate ledger maxTxSize.
pub(crate) const MAX_TRANSACTION_BYTES: usize = 512 * 1024;
pub(crate) const L1_SUBMISSION_PATH: &str = "cardano-transaction";

/// A decoded Conway transaction retaining the exact supplied CBOR for submission.
pub struct SubmissionTransaction {
    cbor_hex: String,
    tx_id: TxId,
}

impl SubmissionTransaction {
    pub fn from_hex(cbor_hex: &str) -> Result<Self, QueryError> {
        if cbor_hex.len() > MAX_TRANSACTION_BYTES * 2 {
            return Err(QueryError::InvalidTransaction(
                "transaction exceeds 512 KiB".into(),
            ));
        }
        let bytes = hex::decode(cbor_hex).map_err(|_| {
            QueryError::InvalidTransaction("cborHex must contain hexadecimal bytes".into())
        })?;
        let mut decoder = minicbor::Decoder::new(&bytes);
        let tx: pallas_primitives::conway::Tx<'_> = decoder.decode().map_err(|_| {
            QueryError::InvalidTransaction("expected a complete Conway transaction in CBOR".into())
        })?;
        if decoder.position() != bytes.len() {
            return Err(QueryError::InvalidTransaction(
                "trailing bytes after transaction CBOR".into(),
            ));
        }
        // Re-encoding the body could change the signed bytes.
        let tx_id = Hasher::<256>::hash(tx.transaction_body.raw_cbor()).into();
        Ok(Self {
            cbor_hex: cbor_hex.to_owned(),
            tx_id,
        })
    }

    pub(super) fn id(&self) -> TxId {
        self.tx_id
    }
    pub(super) fn payload(&self) -> serde_json::Value {
        envelope(&self.cbor_hex)
    }
}

pub(crate) fn envelope(cbor: &str) -> serde_json::Value {
    serde_json::json!({"type": "Tx ConwayEra", "description": "", "cborHex": cbor})
}
