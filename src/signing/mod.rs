//! One operator-approved transaction, with a separate single-use link per signer.
mod model;
mod response;
mod service;
mod transaction;
pub(crate) mod web;

pub use crate::config::Network as SigningNetwork;
pub(crate) use response::SigningStatus;
pub use service::{ShutdownOutcome, SigningSession};

use crate::HeadId;
use pallas_crypto::hash::Hash;
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "layer", rename_all = "lowercase", deny_unknown_fields)]
pub enum SigningTarget {
    L1,
    L2 {
        #[serde(rename = "headId")]
        head_id: HeadId,
    },
}

/// Trusted operator/builder input. This is deliberately not an HTTP request type.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreparedSigningRequest {
    pub cbor_hex: String,
    pub target: SigningTarget,
    pub network: SigningNetwork,
    pub expected_signers: Vec<Hash<28>>,
}

#[cfg(test)]
mod tests;
