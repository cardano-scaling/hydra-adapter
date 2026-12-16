//! Signing decisions and transitions. No HTTP, task scheduling, or response JSON.
use super::{SigningNetwork, SigningTarget};
use crate::cardano::SignerId;
use crate::{SubmissionOutcome, submission::L1SubmissionOutcome};
use crate::{cardano::transaction::Transaction, ledger::SigningTransaction};
use std::time::Instant;

#[derive(Clone)]
pub(super) struct Signer<Key = SignerId> {
    pub key_hash: Key,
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
pub(super) enum Outcome<Id> {
    L1(L1SubmissionOutcome),
    L2(SubmissionOutcome<Id>),
    NotSubmitted { reason: String },
    Interrupted,
}

pub(super) type Session = SigningState<Transaction>;

pub(super) struct SigningState<T: SigningTransaction> {
    pub original: T,
    pub transaction: T,
    pub target: SigningTarget,
    pub network: SigningNetwork,
    pub signers: Vec<Signer<T::Signer>>,
    pub deadline: Instant,
    pub phase: Phase,
    pub outcome: Option<Outcome<T::TransactionId>>,
}

#[derive(Debug)]
pub(super) enum SigningError {
    Missing,
    Gone,
    Invalid(String),
}

impl<T: SigningTransaction> SigningState<T> {
    pub fn new(
        cbor: &str,
        target: SigningTarget,
        network: SigningNetwork,
        signers: Vec<Signer<T::Signer>>,
        deadline: Instant,
    ) -> Result<Self, String> {
        let original = T::decode(cbor)?;
        let unique: std::collections::BTreeSet<_> =
            signers.iter().map(|signer| signer.key_hash).collect();
        if unique.is_empty() || unique.len() > 16 || unique.len() != signers.len() {
            return Err("expectedSigners must contain 1 to 16 distinct payment key hashes".into());
        }
        if unique.iter().any(|hash| original.has_signature(hash)) {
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

    pub fn pending_signer(&mut self, token: &str, now: Instant) -> Result<T::Signer, SigningError> {
        self.expire(now);
        let key = self
            .signers
            .iter()
            .find(|signer| signer.token == token)
            .ok_or(SigningError::Missing)?
            .key_hash;
        if self.phase != Phase::AwaitingSignatures || self.transaction.has_signature(&key) {
            return Err(SigningError::Gone);
        }
        Ok(key)
    }

    pub fn cancel(&mut self, token: &str, now: Instant) -> Result<(), SigningError> {
        self.pending_signer(token, now)?;
        self.phase = Phase::Cancelled;
        Ok(())
    }

    pub fn pending_signers(&self) -> impl Iterator<Item = &Signer<T::Signer>> {
        self.signers.iter().filter(|signer| {
            self.phase == Phase::AwaitingSignatures
                && !self.transaction.has_signature(&signer.key_hash)
        })
    }

    pub fn accept(
        &mut self,
        token: &str,
        cbor: &str,
        now: Instant,
    ) -> Result<Option<(String, SigningTarget)>, SigningError> {
        let key = self.pending_signer(token, now)?;
        let signed = T::decode(cbor).map_err(SigningError::Invalid)?;
        if !self.original.same_payload(&signed) {
            return Err(SigningError::Invalid(
                "transaction body, scripts, validity flag or auxiliary data changed".into(),
            ));
        }
        if !signed.has_signature(&key) {
            return Err(SigningError::Invalid(
                "the requested payment key did not sign".into(),
            ));
        }
        if !signed.preserves_signatures(&self.original) {
            return Err(SigningError::Invalid(
                "an original signature was removed or changed".into(),
            ));
        }
        if signed.signers().any(|key| {
            !self.original.has_signature(&key)
                && !self.signers.iter().any(|signer| signer.key_hash == key)
        }) {
            return Err(SigningError::Invalid("unexpected signing key".into()));
        }
        let mut merged = self.transaction.clone();
        merged.merge_signatures(signed);
        let cbor = merged.encode().map_err(SigningError::Invalid)?;
        self.transaction = merged;
        if self
            .signers
            .iter()
            .all(|signer| self.transaction.has_signature(&signer.key_hash))
        {
            self.phase = Phase::Submitting;
            Ok(Some((cbor, self.target.clone())))
        } else {
            Ok(None)
        }
    }

    pub fn finish(&mut self, outcome: Outcome<T::TransactionId>) {
        if self.phase == Phase::Submitting {
            self.outcome = Some(outcome);
            self.phase = Phase::Finished;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};
    use std::{collections::BTreeMap, time::Duration};

    // A deliberately small test format; no Cardano keys, CBOR or witnesses.
    #[derive(Clone, Serialize, Deserialize)]
    struct TestTransaction {
        payload: String,
        signatures: BTreeMap<u8, String>,
    }

    impl SigningTransaction for TestTransaction {
        type TransactionId = String;
        type Signer = u8;

        fn decode(encoded: &str) -> Result<Self, String> {
            serde_json::from_str(encoded).map_err(|error| error.to_string())
        }
        fn encode(&self) -> Result<String, String> {
            if self.signatures.len() > 2 {
                return Err("test ledger signature limit".into());
            }
            serde_json::to_string(self).map_err(|error| error.to_string())
        }
        fn same_payload(&self, other: &Self) -> bool {
            self.payload == other.payload
        }
        fn has_signature(&self, signer: &u8) -> bool {
            self.signatures.contains_key(signer)
        }
        fn signers(&self) -> impl Iterator<Item = u8> {
            self.signatures.keys().copied()
        }
        fn preserves_signatures(&self, original: &Self) -> bool {
            original
                .signatures
                .iter()
                .all(|(key, signature)| self.signatures.get(key) == Some(signature))
        }
        fn merge_signatures(&mut self, other: Self) {
            self.signatures.extend(other.signatures);
        }
    }

    fn encoded(payload: &str, signers: &[u8]) -> String {
        serde_json::to_string(&TestTransaction {
            payload: payload.into(),
            signatures: signers
                .iter()
                .map(|key| (*key, format!("signature-{key}")))
                .collect(),
        })
        .unwrap()
    }

    fn state(
        original_signers: &[u8],
        now: Instant,
        target: SigningTarget,
    ) -> SigningState<TestTransaction> {
        SigningState::new(
            &encoded("approved", original_signers),
            target,
            SigningNetwork::Preview,
            vec![
                Signer {
                    key_hash: 1,
                    token: "first".into(),
                },
                Signer {
                    key_hash: 2,
                    token: "second".into(),
                },
            ],
            now + Duration::from_secs(60),
        )
        .unwrap()
    }

    #[test]
    fn another_transaction_implementation_preserves_signer_authorization_and_single_submission() {
        let now = Instant::now();
        let mut state = state(&[], now, SigningTarget::L1);
        for rejected in [encoded("modified", &[1]), encoded("approved", &[1, 3])] {
            assert!(matches!(
                state.accept("first", &rejected, now),
                Err(SigningError::Invalid(_))
            ));
            assert_eq!(state.pending_signers().count(), 2);
        }
        assert!(
            state
                .accept("first", &encoded("approved", &[1]), now)
                .unwrap()
                .is_none()
        );
        let (merged, _) = state
            .accept("second", &encoded("approved", &[2]), now)
            .unwrap()
            .unwrap();
        assert_eq!(
            TestTransaction::decode(&merged)
                .unwrap()
                .signers()
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(state.phase, Phase::Submitting);
        assert!(matches!(
            state.accept("second", &encoded("approved", &[2]), now),
            Err(SigningError::Gone)
        ));
    }

    #[test]
    fn failed_ledger_encoding_preserves_previously_accepted_signatures() {
        let now = Instant::now();
        let mut state = state(&[0], now, SigningTarget::L1);
        assert!(
            state
                .accept("first", &encoded("approved", &[0, 1]), now)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            state.accept("second", &encoded("approved", &[0, 2]), now),
            Err(SigningError::Invalid(_))
        ));
        assert_eq!(state.transaction.signers().collect::<Vec<_>>(), vec![0, 1]);
        assert_eq!(
            state
                .pending_signers()
                .map(|signer| signer.key_hash)
                .collect::<Vec<_>>(),
            vec![2]
        );
        assert_eq!(state.phase, Phase::AwaitingSignatures);
    }

    #[test]
    fn non_cardano_submission_outcome_finishes_only_a_submitting_session() {
        let now = Instant::now();
        let head_id = "ab".repeat(28).try_into().unwrap();
        let mut state = state(&[], now, SigningTarget::L2 { head_id });
        let outcome = SubmissionOutcome::Confirmed {
            head_id,
            tx_id: "test-ledger/transaction-1".to_owned(),
            snapshot_number: "42".into(),
        };

        state.finish(Outcome::L2(outcome.clone()));
        assert_eq!(state.phase, Phase::AwaitingSignatures);
        assert!(state.outcome.is_none());

        assert!(
            state
                .accept("first", &encoded("approved", &[1]), now)
                .unwrap()
                .is_none()
        );
        let (_, target) = state
            .accept("second", &encoded("approved", &[2]), now)
            .unwrap()
            .unwrap();
        assert!(matches!(target, SigningTarget::L2 { head_id: actual } if actual == head_id));
        assert_eq!(state.phase, Phase::Submitting);

        state.finish(Outcome::L2(outcome.clone()));
        assert_eq!(state.phase, Phase::Finished);
        // A late shutdown or duplicate completion must not overwrite the result.
        state.finish(Outcome::Interrupted);
        assert_eq!(state.phase, Phase::Finished);
        match &state.outcome {
            Some(Outcome::L2(actual)) => assert_eq!(actual, &outcome),
            _ => panic!("expected the original non-Cardano submission outcome"),
        }
    }
}
