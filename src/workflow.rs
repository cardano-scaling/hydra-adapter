#[derive(Debug, Clone, PartialEq, Eq, Copy)]
pub(crate) enum TradeState {
    Offered,
    Agreed,
    AwaitingSignatures,
    Submitted,
    Confirmed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Copy)]
pub(crate) enum TradeRole {
    Buyer,
    Seller,
}

impl TradeState {
    pub(crate) fn can_transition_to(self, next: Self) -> bool {
        match self {
            Self::Offered => next == Self::Agreed || next == Self::Cancelled,
            Self::Agreed => next == Self::AwaitingSignatures || next == Self::Cancelled,
            Self::AwaitingSignatures => next == Self::Submitted || next == Self::Cancelled,
            Self::Submitted => next == Self::Confirmed || next == Self::Failed,
            Self::Confirmed | Self::Cancelled | Self::Failed => false,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Trade {
    state: TradeState,
    seller: ParticipantId,
    buyer: Option<ParticipantId>,
    id: TradeId,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TradeError {
    InvalidTransition { from: TradeState, to: TradeState },
    SellerCannotAcceptOwnOffer,
    NotParticipant,
}

impl Trade {
    pub(crate) fn new(seller: ParticipantId) -> Self {
        Self {
            state: TradeState::Offered,
            seller,
            buyer: None,
            id: TradeId::new(),
        }
    }

    pub(crate) fn id(&self) -> TradeId {
        self.id
    }

    fn transition_to(&mut self, next: TradeState) -> Result<(), TradeError> {
        if !self.state.can_transition_to(next) {
            return Err(TradeError::InvalidTransition {
                from: self.state,
                to: next,
            });
        }

        self.state = next;

        Ok(())
    }

    pub(crate) fn state(&self) -> TradeState {
        self.state
    }

    pub(crate) fn role_of(&self, participant: ParticipantId) -> Option<TradeRole> {
        if self.seller == participant {
            Some(TradeRole::Seller)
        } else if self.buyer == Some(participant) {
            Some(TradeRole::Buyer)
        } else {
            None
        }
    }

    pub(crate) fn accept_offer(&mut self, buyer: ParticipantId) -> Result<(), TradeError> {
        if buyer == self.seller {
            return Err(TradeError::SellerCannotAcceptOwnOffer);
        }
        self.transition_to(TradeState::Agreed)?;
        self.buyer = Some(buyer);
        Ok(())
    }

    pub(crate) fn cancel(&mut self, participant: ParticipantId) -> Result<(), TradeError> {
        if self.role_of(participant).is_none() {
            return Err(TradeError::NotParticipant);
        }

        self.transition_to(TradeState::Cancelled)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct ParticipantId {
    value: uuid::Uuid,
}

impl ParticipantId {
    pub(crate) fn new() -> Self {
        Self {
            value: uuid::Uuid::new_v4(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct TradeId {
    value: uuid::Uuid,
}

impl TradeId {
    pub(crate) fn new() -> Self {
        Self {
            value: uuid::Uuid::new_v4(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ParticipantId, Trade, TradeError, TradeId, TradeRole, TradeState};

    #[test]
    fn trade_id_serializes_as_a_uuid_string() {
        let value = "550e8400-e29b-41d4-a716-446655440000";
        let id = TradeId {
            value: value.parse().unwrap(),
        };

        assert_eq!(serde_json::to_value(id).unwrap(), serde_json::json!(value));
    }

    #[test]
    fn trade_id_is_preserved_by_acceptance_and_cancellation() {
        let seller = ParticipantId::new();
        let buyer = ParticipantId::new();
        let mut trade = Trade::new(seller);
        let id = trade.id();

        trade.accept_offer(buyer).unwrap();
        assert_eq!(trade.state(), TradeState::Agreed);
        assert_eq!(trade.id(), id);

        trade.cancel(buyer).unwrap();
        assert_eq!(trade.state(), TradeState::Cancelled);
        assert_eq!(trade.id(), id);
    }

    #[test]
    fn seller_can_cancel_an_unaccepted_offer() {
        let seller = ParticipantId::new();
        let mut trade = Trade::new(seller);

        assert_eq!(trade.cancel(seller), Ok(()));

        assert_eq!(trade.state(), TradeState::Cancelled);
        assert_eq!(trade.seller, seller);
        assert_eq!(trade.buyer, None);
    }

    #[test]
    fn either_participant_can_cancel_before_submission() {
        let seller = ParticipantId::new();
        let buyer = ParticipantId::new();

        for state in [TradeState::Agreed, TradeState::AwaitingSignatures] {
            for participant in [seller, buyer] {
                let mut trade = Trade {
                    state,
                    seller,
                    buyer: Some(buyer),
                    id: TradeId::new(),
                };

                assert_eq!(trade.cancel(participant), Ok(()));

                assert_eq!(trade.state(), TradeState::Cancelled);
                assert_eq!(trade.seller, seller);
                assert_eq!(trade.buyer, Some(buyer));
            }
        }
    }

    #[test]
    fn unrelated_participant_cannot_cancel_or_change_the_trade() {
        let seller = ParticipantId::new();
        let buyer = ParticipantId::new();
        let outsider = ParticipantId::new();

        for (state, assigned_buyer) in [
            (TradeState::Offered, None),
            (TradeState::Agreed, Some(buyer)),
            (TradeState::AwaitingSignatures, Some(buyer)),
        ] {
            let mut trade = Trade {
                state,
                seller,
                buyer: assigned_buyer,
                id: TradeId::new(),
            };

            assert_eq!(trade.cancel(outsider), Err(TradeError::NotParticipant));

            assert_eq!(trade.state(), state);
            assert_eq!(trade.seller, seller);
            assert_eq!(trade.buyer, assigned_buyer);
        }
    }

    #[test]
    fn participants_cannot_cancel_submitted_or_terminal_trades() {
        let seller = ParticipantId::new();
        let buyer = ParticipantId::new();

        for state in [
            TradeState::Submitted,
            TradeState::Confirmed,
            TradeState::Cancelled,
            TradeState::Failed,
        ] {
            for participant in [seller, buyer] {
                let mut trade = Trade {
                    state,
                    seller,
                    buyer: Some(buyer),
                    id: TradeId::new(),
                };

                assert_eq!(
                    trade.cancel(participant),
                    Err(TradeError::InvalidTransition {
                        from: state,
                        to: TradeState::Cancelled,
                    })
                );

                assert_eq!(trade.state(), state);
                assert_eq!(trade.seller, seller);
                assert_eq!(trade.buyer, Some(buyer));
            }
        }
    }

    #[test]
    fn accepting_an_offer_assigns_the_buyer_and_agrees_the_trade() {
        let seller = ParticipantId::new();
        let buyer = ParticipantId::new();
        let mut trade = Trade::new(seller);

        assert_eq!(trade.accept_offer(buyer), Ok(()));

        assert_eq!(trade.state(), TradeState::Agreed);
        assert_eq!(trade.buyer, Some(buyer));
        assert_eq!(trade.role_of(buyer), Some(TradeRole::Buyer));
        assert_eq!(trade.role_of(seller), Some(TradeRole::Seller));
    }

    #[test]
    fn seller_cannot_accept_own_offer() {
        let seller = ParticipantId::new();
        let mut trade = Trade::new(seller);

        assert_eq!(
            trade.accept_offer(seller),
            Err(TradeError::SellerCannotAcceptOwnOffer)
        );

        assert_eq!(trade.state(), TradeState::Offered);
        assert_eq!(trade.buyer, None);
        assert_eq!(trade.role_of(seller), Some(TradeRole::Seller));
    }

    #[test]
    fn another_buyer_cannot_replace_the_accepted_buyer() {
        let seller = ParticipantId::new();
        let buyer = ParticipantId::new();
        let other_buyer = ParticipantId::new();
        let mut trade = Trade::new(seller);
        trade.accept_offer(buyer).unwrap();

        assert_eq!(
            trade.accept_offer(other_buyer),
            Err(TradeError::InvalidTransition {
                from: TradeState::Agreed,
                to: TradeState::Agreed,
            })
        );

        assert_eq!(trade.state(), TradeState::Agreed);
        assert_eq!(trade.buyer, Some(buyer));
        assert_eq!(trade.role_of(buyer), Some(TradeRole::Buyer));
        assert_eq!(trade.role_of(other_buyer), None);
    }

    #[test]
    fn role_of_identifies_the_seller() {
        let seller = ParticipantId::new();
        let trade = Trade::new(seller);

        assert_eq!(trade.role_of(seller), Some(TradeRole::Seller));
    }

    #[test]
    fn role_of_identifies_the_assigned_buyer() {
        let seller = ParticipantId::new();
        let buyer = ParticipantId::new();
        let trade = Trade {
            state: TradeState::Agreed,
            seller,
            buyer: Some(buyer),
            id: TradeId::new(),
        };

        assert_eq!(trade.role_of(buyer), Some(TradeRole::Buyer));
        assert_eq!(trade.role_of(seller), Some(TradeRole::Seller));
    }

    #[test]
    fn role_of_rejects_unrelated_participants() {
        let seller = ParticipantId::new();
        let outsider = ParticipantId::new();
        let mut trade = Trade::new(seller);

        assert_eq!(trade.role_of(outsider), None);

        trade.buyer = Some(ParticipantId::new());
        trade.state = TradeState::Agreed;

        assert_eq!(trade.role_of(outsider), None);
    }

    #[test]
    fn submitted_trade_cannot_be_cancelled() {
        assert!(!TradeState::Submitted.can_transition_to(TradeState::Cancelled));
    }

    #[test]
    fn offered_trade_cannot_skip_signing() {
        assert!(!TradeState::Offered.can_transition_to(TradeState::Submitted));
    }

    #[test]
    fn rejected_transition_preserves_state() {
        let mut trade = Trade::new(ParticipantId {
            value: uuid::Uuid::new_v4(),
        });

        let result = trade.transition_to(TradeState::Submitted);

        assert_eq!(
            result,
            Err(TradeError::InvalidTransition {
                from: TradeState::Offered,
                to: TradeState::Submitted,
            })
        );
        assert_eq!(trade.state(), TradeState::Offered);
    }

    #[test]
    fn valid_transition_updates_state() {
        let mut trade = Trade::new(ParticipantId {
            value: uuid::Uuid::new_v4(),
        });

        let result = trade.transition_to(TradeState::Agreed);

        assert_eq!(result, Ok(()));
        assert_eq!(trade.state(), TradeState::Agreed);
    }
}
