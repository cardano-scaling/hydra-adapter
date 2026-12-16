//! Signing decisions and transitions. No HTTP, task scheduling, or response JSON.
use super::{SigningNetwork, SigningTarget};
use crate::cardano::{SignerId, transaction::Transaction};
use crate::{SubmissionOutcome, submission::L1SubmissionOutcome};
use std::time::Instant;

#[derive(Clone)]
pub(super) struct Signer {
    pub key_hash: SignerId,
    pub token: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    AwaitingSignatures,
    Submitting,
    Finished,
    Expired,
    Cancelled,
}

#[derive(Clone)]
pub(super) enum Outcome {
    L1(L1SubmissionOutcome),
    L2(SubmissionOutcome),
    NotSubmitted { reason: String },
    Interrupted,
}

pub(super) struct Session {
    pub original: Transaction,
    pub transaction: Transaction,
    pub target: SigningTarget,
    pub network: SigningNetwork,
    pub signers: Vec<Signer>,
    pub deadline: Instant,
    pub phase: Phase,
    pub outcome: Option<Outcome>,
}

#[derive(Debug)]
pub(super) enum SigningError {
    Missing,
    Gone,
    Invalid(String),
}

impl Session {
    pub fn new(
        cbor: &str,
        target: SigningTarget,
        network: SigningNetwork,
        signers: Vec<Signer>,
        deadline: Instant,
    ) -> Result<Self, String> {
        let original = Transaction::decode(cbor)?;
        let unique: std::collections::BTreeSet<_> =
            signers.iter().map(|signer| signer.key_hash).collect();
        if unique.is_empty() || unique.len() > 16 || unique.len() != signers.len() {
            return Err("expectedSigners must contain 1 to 16 distinct payment key hashes".into());
        }
        if unique
            .iter()
            .any(|hash| original.signatures.contains_key(hash))
        {
            return Err("expectedSigners must list only signatures still needed".into());
        }
        Ok(Self {
            transaction: original.clone(),
            original,
            target,
            network,
            signers,
            deadline,
            phase: Phase::AwaitingSignatures,
            outcome: None,
        })
    }

    pub fn expire(&mut self, now: Instant) {
        if self.phase == Phase::AwaitingSignatures && now >= self.deadline {
            self.phase = Phase::Expired;
        }
    }

    pub fn pending_signer(&mut self, token: &str, now: Instant) -> Result<SignerId, SigningError> {
        self.expire(now);
        let key = self
            .signers
            .iter()
            .find(|signer| signer.token == token)
            .ok_or(SigningError::Missing)?
            .key_hash;
        if self.phase != Phase::AwaitingSignatures || self.transaction.signatures.contains_key(&key)
        {
            return Err(SigningError::Gone);
        }
        Ok(key)
    }

    pub fn cancel(&mut self, token: &str, now: Instant) -> Result<(), SigningError> {
        self.pending_signer(token, now)?;
        self.phase = Phase::Cancelled;
        Ok(())
    }

    pub fn pending_signers(&self) -> impl Iterator<Item = &Signer> {
        self.signers.iter().filter(|signer| {
            self.phase == Phase::AwaitingSignatures
                && !self.transaction.signatures.contains_key(&signer.key_hash)
        })
    }

    pub fn accept(
        &mut self,
        token: &str,
        cbor: &str,
        now: Instant,
    ) -> Result<Option<(String, SigningTarget)>, SigningError> {
        let key = self.pending_signer(token, now)?;
        let signed = Transaction::decode(cbor).map_err(SigningError::Invalid)?;
        if !self.original.same_payload(&signed) {
            return Err(SigningError::Invalid(
                "transaction body, scripts, validity flag or auxiliary data changed".into(),
            ));
        }
        if !signed.signatures.contains_key(&key) {
            return Err(SigningError::Invalid(
                "the requested payment key did not sign".into(),
            ));
        }
        for (key, witness) in &self.original.signatures {
            if signed.signatures.get(key) != Some(witness) {
                return Err(SigningError::Invalid(
                    "an original signature was removed or changed".into(),
                ));
            }
        }
        if signed.signatures.keys().any(|key| {
            !self.original.signatures.contains_key(key)
                && !self.signers.iter().any(|signer| signer.key_hash == *key)
        }) {
            return Err(SigningError::Invalid("unexpected signing key".into()));
        }
        let mut merged = self.transaction.clone();
        merged.signatures.extend(signed.signatures);
        let cbor = merged.to_hex().map_err(SigningError::Invalid)?;
        self.transaction = merged;
        if self
            .signers
            .iter()
            .all(|signer| self.transaction.signatures.contains_key(&signer.key_hash))
        {
            self.phase = Phase::Submitting;
            Ok(Some((cbor, self.target.clone())))
        } else {
            Ok(None)
        }
    }

    pub fn finish(&mut self, outcome: Outcome) {
        if self.phase == Phase::Submitting {
            self.outcome = Some(outcome);
            self.phase = Phase::Finished;
        }
    }
}
