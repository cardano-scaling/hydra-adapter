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
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TradeError {
    InvalidTransition { from: TradeState, to: TradeState },
}

impl Trade {
    pub(crate) fn new(seller: ParticipantId) -> Self {
        Self {
            state: TradeState::Offered,
            seller,
            buyer: None,
        }
    }

    pub(crate) fn transition_to(&mut self, next: TradeState) -> Result<(), TradeError> {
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

#[cfg(test)]
mod tests {
    use super::{ParticipantId, Trade, TradeError, TradeState};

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
