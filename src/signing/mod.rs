//! One operator-approved transaction, with a separate single-use link per signer.
mod transaction;
pub(crate) mod web;

use crate::{HeadId, HydraClient, SubmissionRequest};
use pallas_crypto::hash::Hash;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use transaction::Transaction;

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "layer", rename_all = "lowercase", deny_unknown_fields)]
pub enum SigningTarget {
    L1,
    L2 {
        #[serde(rename = "headId")]
        head_id: HeadId,
    },
}

#[derive(Clone, Copy, Deserialize, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum SigningNetwork {
    Mainnet,
    Preprod,
    Preview,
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

#[derive(Clone)]
pub struct SigningSession(Arc<Mutex<Session>>);

struct Signer {
    key_hash: Hash<28>,
    token: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    AwaitingSignatures,
    Submitting,
    Finished,
    Expired,
    Cancelled,
}

struct Session {
    original: Transaction,
    transaction: Transaction,
    target: SigningTarget,
    network: SigningNetwork,
    signers: Vec<Signer>,
    deadline: Instant,
    expires_at: u64,
    base_url: String,
    origin: String,
    phase: Phase,
    outcome: Option<Value>,
}

impl SigningSession {
    pub fn new(
        request: PreparedSigningRequest,
        base_url: &str,
        ttl: Duration,
    ) -> Result<Self, String> {
        let url = url::Url::parse(base_url).map_err(|_| "invalid signing URL")?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if !(url.scheme() == "https" || (url.scheme() == "http" && local))
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("signing requires an HTTPS root URL (HTTP allowed on loopback)".into());
        }
        if ttl.is_zero() || ttl > Duration::from_secs(86400) {
            return Err("signing lifetime must be between 1 second and 24 hours".into());
        }
        let original = Transaction::decode(&request.cbor_hex)?;
        let unique: std::collections::BTreeSet<_> =
            request.expected_signers.iter().copied().collect();
        if unique.is_empty() || unique.len() > 16 || unique.len() != request.expected_signers.len()
        {
            return Err("expectedSigners must contain 1 to 16 distinct payment key hashes".into());
        }
        if unique
            .iter()
            .any(|hash| original.signatures.contains_key(hash))
        {
            return Err("expectedSigners must list only signatures still needed".into());
        }
        let signers = unique
            .into_iter()
            .map(|key_hash| Signer {
                key_hash,
                token: uuid::Uuid::new_v4().simple().to_string(),
            })
            .collect();
        Ok(Self(Arc::new(Mutex::new(Session {
            transaction: original.clone(),
            original,
            target: request.target,
            network: request.network,
            signers,
            deadline: Instant::now() + ttl,
            expires_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| "invalid system time")?
                .as_secs()
                + ttl.as_secs(),
            base_url: base_url.trim_end_matches('/').to_owned(),
            origin: url.origin().ascii_serialization(),
            phase: Phase::AwaitingSignatures,
            outcome: None,
        }))))
    }

    /// Links are only issued for pending signatures; no caller can change the transaction.
    pub fn status(&self) -> Value {
        let mut session = self.0.lock().expect("signing session lock");
        session.expire();
        session.status()
    }

    pub(crate) fn router(&self, client: HydraClient) -> axum::Router {
        web::router(self.clone(), client)
    }

    fn view(&self, token: &str) -> Result<Value, WebError> {
        let mut session = self.0.lock().expect("signing session lock");
        session.expire();
        let signer = session.signer(token)?;
        if session.phase != Phase::AwaitingSignatures
            || session
                .transaction
                .signatures
                .contains_key(&signer.key_hash)
        {
            return Err(WebError::Gone);
        }
        Ok(json!({
            "cborHex": session.transaction.to_hex().map_err(WebError::Invalid)?,
            "txId": session.transaction.id(),
            "expectedSigner": signer.key_hash,
            "target": session.target,
            "network": session.network,
            "expiresAt": session.expires_at,
        }))
    }

    fn cancel(&self, token: &str) -> Result<Value, WebError> {
        let mut session = self.0.lock().expect("signing session lock");
        session.expire();
        let signer = session.signer(token)?;
        if session.phase != Phase::AwaitingSignatures
            || session
                .transaction
                .signatures
                .contains_key(&signer.key_hash)
        {
            return Err(WebError::Gone);
        }
        session.phase = Phase::Cancelled;
        Ok(session.status())
    }

    fn accept(&self, token: &str, cbor: &str) -> Result<Option<(String, SigningTarget)>, WebError> {
        let mut session = self.0.lock().expect("signing session lock");
        session.expire();
        let key = session.signer(token)?.key_hash;
        if session.phase != Phase::AwaitingSignatures
            || session.transaction.signatures.contains_key(&key)
        {
            return Err(WebError::Gone);
        }
        let signed = Transaction::decode(cbor).map_err(WebError::Invalid)?;
        if !session.original.same_payload(&signed) {
            return Err(WebError::Invalid(
                "transaction body, scripts, validity flag or auxiliary data changed".into(),
            ));
        }
        if !signed.signatures.contains_key(&key) {
            return Err(WebError::Invalid(
                "the requested payment key did not sign".into(),
            ));
        }
        for (key, witness) in &session.original.signatures {
            if signed.signatures.get(key) != Some(witness) {
                return Err(WebError::Invalid(
                    "an original signature was removed or changed".into(),
                ));
            }
        }
        if signed.signatures.keys().any(|key| {
            !session.original.signatures.contains_key(key)
                && !session.signers.iter().any(|signer| signer.key_hash == *key)
        }) {
            return Err(WebError::Invalid("unexpected signing key".into()));
        }
        let mut merged = session.transaction.clone();
        merged.signatures.extend(signed.signatures);
        let cbor = merged.to_hex().map_err(WebError::Invalid)?;
        session.transaction = merged;
        if session.signers.iter().all(|signer| {
            session
                .transaction
                .signatures
                .contains_key(&signer.key_hash)
        }) {
            session.phase = Phase::Submitting;
            Ok(Some((cbor, session.target.clone())))
        } else {
            Ok(None)
        }
    }

    async fn submit(self, client: HydraClient, cbor: String, target: SigningTarget) {
        let outcome = match target {
            SigningTarget::L2 { head_id } => match client
                .submit_transaction_and_wait(
                    &SubmissionRequest {
                        head_id,
                        cbor_hex: cbor,
                    },
                    Duration::from_secs(30),
                )
                .await
            {
                Ok(outcome) => {
                    serde_json::to_value(outcome).expect("serializable submission outcome")
                }
                Err(error) => json!({"status":"notSubmitted", "reason":error.code()}),
            },
            SigningTarget::L1 => client.submit_signed_l1(&cbor).await,
        };
        let mut session = self.0.lock().expect("signing session lock");
        session.outcome = Some(outcome);
        session.phase = Phase::Finished;
    }
}

impl Session {
    fn expire(&mut self) {
        if self.phase == Phase::AwaitingSignatures && Instant::now() >= self.deadline {
            self.phase = Phase::Expired;
        }
    }

    fn signer(&self, token: &str) -> Result<&Signer, WebError> {
        self.signers
            .iter()
            .find(|signer| signer.token == token)
            .ok_or(WebError::Missing)
    }

    fn status(&self) -> Value {
        let links: Vec<_> = if self.phase == Phase::AwaitingSignatures {
            self.signers
                .iter()
                .filter(|signer| !self.transaction.signatures.contains_key(&signer.key_hash))
                .map(|signer| {
                    json!({
                        "keyHash": signer.key_hash,
                        "url": format!("{}/signing/{}/", self.base_url, signer.token),
                    })
                })
                .collect()
        } else {
            vec![]
        };
        json!({
            "phase": self.phase,
            "txId": self.transaction.id(),
            "target": self.target,
            "expiresAt": self.expires_at,
            "signingLinks": links,
            "outcome": self.outcome,
        })
    }
}

#[derive(Debug)]
enum WebError {
    Missing,
    Gone,
    Invalid(String),
}

#[cfg(test)]
mod tests;
