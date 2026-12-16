//! Cardano transaction validation, identity and Hydra submission encoding.
use super::TxId;
use crate::QueryError;
use pallas_codec::minicbor;
use pallas_crypto::hash::Hasher;

// Adapter resource cap; Hydra enforces the Head's separate ledger maxTxSize.
pub(crate) const MAX_TRANSACTION_BYTES: usize = 512 * 1024;
pub(crate) const L1_SUBMISSION_PATH: &str = "cardano-transaction";

pub(crate) fn transaction_id(cbor_hex: &str) -> Result<TxId, QueryError> {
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
    // Hash the body as supplied: re-encoding can change the signed bytes.
    Ok(Hasher::<256>::hash(tx.transaction_body.raw_cbor()).into())
}

pub(crate) fn envelope(cbor: &str) -> serde_json::Value {
    serde_json::json!({"type": "Tx ConwayEra", "description": "", "cborHex": cbor})
}
