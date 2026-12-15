//! Wire representations of signing state. These values do not authorize actions.
use super::{
    SigningNetwork, SigningTarget,
    model::{Outcome, Phase, Session, SigningError},
};
use crate::{HeadId, SubmissionOutcome, config::ServiceEndpoint, submission::L1SubmissionOutcome};
use pallas_crypto::hash::Hash;
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SigningStatus {
    phase: &'static str,
    tx_id: String,
    target: SigningTarget,
    expires_at: u64,
    signing_links: Vec<SigningLink>,
    outcome: Option<SubmissionStatus>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SigningLink {
    key_hash: Hash<28>,
    url: String,
}

#[derive(Serialize)]
#[serde(untagged)]
enum SubmissionStatus {
    L1(L1SubmissionOutcome),
    L2(SubmissionOutcome),
    Incomplete(IncompleteSubmission),
}

#[derive(Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum IncompleteSubmission {
    NotSubmitted {
        reason: String,
    },
    Unknown {
        reason: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        head_id: Option<HeadId>,
        tx_id: String,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SigningRequest {
    cbor_hex: String,
    tx_id: String,
    expected_signer: Hash<28>,
    target: SigningTarget,
    network: SigningNetwork,
    expires_at: u64,
}

pub(super) fn status(
    session: &Session,
    endpoint: &ServiceEndpoint,
    expires_at: u64,
) -> SigningStatus {
    let signing_links = session
        .pending_signers()
        .map(|signer| SigningLink {
            key_hash: signer.key_hash,
            url: format!("{}/signing/{}/", endpoint.base_url(), signer.token),
        })
        .collect();
    let outcome = session.outcome.as_ref().map(|outcome| match outcome {
        Outcome::L1(outcome) => SubmissionStatus::L1(outcome.clone()),
        Outcome::L2(outcome) => SubmissionStatus::L2(outcome.clone()),
        Outcome::NotSubmitted { reason } => {
            SubmissionStatus::Incomplete(IncompleteSubmission::NotSubmitted {
                reason: reason.clone(),
            })
        }
        Outcome::Interrupted => SubmissionStatus::Incomplete(IncompleteSubmission::Unknown {
            reason: "submissionInterrupted",
            head_id: match session.target {
                SigningTarget::L1 => None,
                SigningTarget::L2 { head_id } => Some(head_id),
            },
            tx_id: session.transaction.id(),
        }),
    });
    SigningStatus {
        phase: match session.phase {
            Phase::AwaitingSignatures => "awaitingSignatures",
            Phase::Submitting => "submitting",
            Phase::Finished => "finished",
            Phase::Expired => "expired",
            Phase::Cancelled => "cancelled",
        },
        tx_id: session.transaction.id(),
        target: session.target.clone(),
        expires_at,
        signing_links,
        outcome,
    }
}

pub(super) fn request(
    session: &Session,
    signer: Hash<28>,
    expires_at: u64,
) -> Result<SigningRequest, SigningError> {
    Ok(SigningRequest {
        cbor_hex: session
            .transaction
            .to_hex()
            .map_err(SigningError::Invalid)?,
        tx_id: session.transaction.id(),
        expected_signer: signer,
        target: session.target.clone(),
        network: session.network,
        expires_at,
    })
}
