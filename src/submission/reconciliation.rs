//! Decisions for combining independent HTTP submission and WebSocket evidence.
//! Network polling, cancellation and time measurement belong to the caller.

use crate::{HeadId, SubmissionOutcome, TxId, confirmation::TransactionUpdate};

pub(crate) enum SubmissionEvidence<Id = TxId> {
    Http(SubmissionOutcome<Id>),
    Observed(TransactionUpdate),
    ObservationEnded { timed_out: bool },
}

pub(crate) struct SubmissionProgress<Id = TxId> {
    head_id: HeadId,
    tx_id: Id,
    accepted: bool,
    http_outcome: Option<SubmissionOutcome<Id>>,
    observation_ended: Option<bool>,
}

impl<Id: Clone> SubmissionProgress<Id> {
    pub(crate) fn new(head_id: HeadId, tx_id: Id) -> Self {
        Self {
            head_id,
            tx_id,
            accepted: false,
            http_outcome: None,
            observation_ended: None,
        }
    }

    pub(crate) fn awaiting_http(&self) -> bool {
        self.http_outcome.is_none()
    }

    pub(crate) fn observing(&self) -> bool {
        self.observation_ended.is_none()
    }

    pub(crate) fn apply(
        &mut self,
        evidence: SubmissionEvidence<Id>,
    ) -> Option<SubmissionOutcome<Id>> {
        match evidence {
            SubmissionEvidence::Http(outcome) => match outcome {
                SubmissionOutcome::Confirmed { .. }
                | SubmissionOutcome::Invalid { .. }
                | SubmissionOutcome::Rejected { .. } => return Some(outcome),
                SubmissionOutcome::Pending { .. } => {
                    self.accepted = true;
                    self.http_outcome = Some(outcome);
                }
                SubmissionOutcome::Unknown { .. } => self.http_outcome = Some(outcome),
            },
            SubmissionEvidence::Observed(update) => match update {
                TransactionUpdate::Accepted => self.accepted = true,
                TransactionUpdate::Confirmed { snapshot_number } => {
                    return Some(SubmissionOutcome::Confirmed {
                        head_id: self.head_id,
                        tx_id: self.tx_id.clone(),
                        snapshot_number: snapshot_number.to_string(),
                    });
                }
                TransactionUpdate::Invalid { reason } => {
                    return Some(SubmissionOutcome::Invalid {
                        head_id: self.head_id,
                        tx_id: self.tx_id.clone(),
                        validation_error: reason,
                    });
                }
            },
            SubmissionEvidence::ObservationEnded { timed_out } => {
                self.observation_ended = Some(timed_out);
            }
        }

        let timed_out = self.observation_ended?;
        let http_outcome = self.http_outcome.take()?;
        Some(if self.accepted {
            SubmissionOutcome::Pending {
                head_id: self.head_id,
                tx_id: self.tx_id.clone(),
                wait_timed_out: timed_out,
            }
        } else {
            // No source established acceptance. Preserve the HTTP uncertainty
            // reason and status rather than replacing them with observer failure.
            http_outcome
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SubmissionUncertainty;

    fn progress() -> SubmissionProgress {
        SubmissionProgress::new(
            "11".repeat(28).try_into().unwrap(),
            "22".repeat(32).as_str().try_into().unwrap(),
        )
    }

    fn unknown(progress: &SubmissionProgress) -> SubmissionOutcome {
        SubmissionOutcome::Unknown {
            head_id: progress.head_id,
            tx_id: progress.tx_id,
            reason: SubmissionUncertainty::Transport,
            upstream_status: Some(502),
        }
    }

    #[test]
    fn acceptance_is_preserved_in_either_order_with_uncertain_http() {
        for http_first in [false, true] {
            let mut state = progress();
            let http = SubmissionEvidence::Http(unknown(&state));
            let accepted = SubmissionEvidence::Observed(TransactionUpdate::Accepted);
            let events = if http_first {
                [http, accepted]
            } else {
                [accepted, http]
            };
            for event in events {
                assert!(state.apply(event).is_none());
            }
            assert_eq!(
                state.apply(SubmissionEvidence::ObservationEnded { timed_out: true }),
                Some(SubmissionOutcome::Pending {
                    head_id: state.head_id,
                    tx_id: state.tx_id,
                    wait_timed_out: true,
                })
            );
        }
    }

    #[test]
    fn observer_end_waits_for_http_and_preserves_uncertainty_in_either_order() {
        for http_first in [false, true] {
            let mut state = progress();
            let outcome = unknown(&state);
            let http = SubmissionEvidence::Http(outcome.clone());
            let ended = SubmissionEvidence::ObservationEnded { timed_out: false };
            let [first, second] = if http_first {
                [http, ended]
            } else {
                [ended, http]
            };
            assert!(state.apply(first).is_none());
            assert_eq!(state.awaiting_http(), !http_first);
            assert_eq!(state.observing(), http_first);
            assert_eq!(state.apply(second), Some(outcome));
        }
    }

    #[test]
    fn http_acceptance_after_observer_deadline_is_pending_not_unknown() {
        let mut state = progress();
        assert!(
            state
                .apply(SubmissionEvidence::ObservationEnded { timed_out: true })
                .is_none()
        );
        let outcome = state.apply(SubmissionEvidence::Http(SubmissionOutcome::Pending {
            head_id: state.head_id,
            tx_id: state.tx_id,
            wait_timed_out: false,
        }));
        assert!(matches!(
            outcome,
            Some(SubmissionOutcome::Pending {
                wait_timed_out: true,
                ..
            })
        ));
    }

    #[test]
    fn confirmation_does_not_wait_for_http() {
        let mut state = progress();
        assert_eq!(
            state.apply(SubmissionEvidence::Observed(TransactionUpdate::Confirmed {
                snapshot_number: 42
            })),
            Some(SubmissionOutcome::Confirmed {
                head_id: state.head_id,
                tx_id: state.tx_id,
                snapshot_number: "42".into(),
            })
        );
    }

    #[test]
    fn definitive_http_outcome_wins_even_after_acceptance() {
        let mut state = progress();
        assert!(
            state
                .apply(SubmissionEvidence::Observed(TransactionUpdate::Accepted))
                .is_none()
        );
        let rejected = SubmissionOutcome::Rejected {
            head_id: state.head_id,
            tx_id: state.tx_id,
            reason: "Head closed".into(),
        };
        assert_eq!(
            state.apply(SubmissionEvidence::Http(rejected.clone())),
            Some(rejected)
        );
    }
}
