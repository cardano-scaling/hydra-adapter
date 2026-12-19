//! Wire representations of signing state. These values do not authorize actions.
use super::{
    SigningNetwork, SigningTarget,
    model::{Outcome, Phase, Session, SigningError},
};
use crate::cardano::SignerId;
use crate::{HeadId, SubmissionOutcome, config::ServiceEndpoint, submission::L1SubmissionOutcome};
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
    key_hash: SignerId,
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
    expected_signer: SignerId,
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
    let (phase, outcome) = match &session.phase {
        Phase::AwaitingSignatures => ("awaitingSignatures", None),
        Phase::Submitting => ("submitting", None),
        Phase::Expired => ("expired", None),
        Phase::Cancelled => ("cancelled", None),
        Phase::Finished(outcome) => ("finished", Some(outcome)),
    };
    let outcome = outcome.map(|outcome| match outcome {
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
        phase,
        tx_id: session.transaction.id(),
        target: session.target.clone(),
        expires_at,
        signing_links,
        outcome,
    }
}

pub(super) fn request(
    session: &Session,
    signer: SignerId,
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
