//! Submission wire validation and explicit outcomes, including uncertain delivery.
use crate::{HeadId, QueryError, TxId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) mod reconciliation;

/// The caller supplies a fully signed Conway transaction and its intended Head.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmissionRequest {
    pub head_id: HeadId,
    pub cbor_hex: String,
}
impl SubmissionRequest {
    pub(crate) fn transaction_id(&self) -> Result<TxId, QueryError> {
        crate::cardano::submission::transaction_id(&self.cbor_hex)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SubmissionUncertainty {
    Timeout,
    Transport,
    InvalidResponse,
    UnexpectedStatus,
    ResponseTooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SubmissionOutcome {
    Confirmed {
        head_id: HeadId,
        tx_id: TxId,
        snapshot_number: String,
    },
    Pending {
        head_id: HeadId,
        tx_id: TxId,
        wait_timed_out: bool,
    },
    Invalid {
        head_id: HeadId,
        tx_id: TxId,
        validation_error: String,
    },
    Rejected {
        head_id: HeadId,
        tx_id: TxId,
        reason: String,
    },
    Unknown {
        head_id: HeadId,
        tx_id: TxId,
        reason: SubmissionUncertainty,
        upstream_status: Option<u16>,
    },
}
impl SubmissionOutcome {
    pub(crate) fn decode(status: u16, json: Value, head_id: HeadId, tx_id: TxId) -> Self {
        match (status, json.get("tag").and_then(Value::as_str)) {
            (200, Some("SubmitTxConfirmed")) => {
                if let Some(number) = json.get("snapshotNumber").and_then(Value::as_u64) {
                    return Self::Confirmed {
                        head_id,
                        tx_id,
                        snapshot_number: number.to_string(),
                    };
                }
            }
            (202, Some("SubmitTxSubmitted")) => {
                if json.get("timeoutMessage").is_none_or(Value::is_string) {
                    return Self::Pending {
                        head_id,
                        tx_id,
                        wait_timed_out: json.get("timeoutMessage").is_some(),
                    };
                }
            }
            (400, Some("SubmitTxInvalid")) => {
                if let Some(reason) = json.get("validationError").and_then(Value::as_str) {
                    return Self::Invalid {
                        head_id,
                        tx_id,
                        validation_error: reason.into(),
                    };
                }
            }
            (503, Some("SubmitTxRejected")) => {
                if let Some(reason) = json.get("reason").and_then(Value::as_str) {
                    return Self::Rejected {
                        head_id,
                        tx_id,
                        reason: reason.into(),
                    };
                }
            }
            _ => {}
        }
        Self::Unknown {
            head_id,
            tx_id,
            reason: if matches!(status, 200 | 202 | 400 | 503) {
                SubmissionUncertainty::InvalidResponse
            } else {
                SubmissionUncertainty::UnexpectedStatus
            },
            upstream_status: Some(status),
        }
    }
}

/// Result of an L1 submission attempt through Hydra. Acceptance is not confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum L1SubmissionOutcome {
    SubmittedToL1,
    NotSubmitted {
        reason: String,
    },
    Rejected {
        reason: String,
    },
    Unknown {
        reason: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        upstream_status: Option<u16>,
    },
}
