use crate::workflow::{ParticipantId, Trade, TradeError, TradeId};
use std::collections::HashMap;

#[derive(Default)]
pub struct TradeStore {
    trades: HashMap<TradeId, Trade>,
}

impl TradeStore {
    pub(crate) fn create_trade(&mut self, seller: ParticipantId) -> TradeId {
        let trade = Trade::new(seller);
        let trade_id = trade.id();
        self.trades.insert(trade_id, trade);
        trade_id
    }

    pub(crate) fn get(&self, id: &TradeId) -> Option<&Trade> {
        self.trades.get(id)
    }

    pub(crate) fn accept_trade(
        &mut self,
        id: &TradeId,
        buyer: ParticipantId,
    ) -> Result<(), TradeStoreError> {
        let trade = self
            .trades
            .get_mut(id)
            .ok_or(TradeStoreError::NotFound(*id))?;
        trade.accept_offer(buyer).map_err(TradeStoreError::Rejected)
    }

    pub(crate) fn cancel(
        &mut self,
        id: &TradeId,
        participant: ParticipantId,
    ) -> Result<(), TradeStoreError> {
        let trade = self
            .trades
            .get_mut(id)
            .ok_or(TradeStoreError::NotFound(*id))?;
        trade.cancel(participant).map_err(TradeStoreError::Rejected)
    }

    pub(crate) fn offers(&self) -> impl Iterator<Item = &Trade> {
        self.trades
            .values()
            .filter(|trade| trade.state() == crate::workflow::TradeState::Offered)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TradeStoreError {
    NotFound(TradeId),
    Rejected(TradeError),
}

#[cfg(test)]
mod tests {
    use super::{TradeStore, TradeStoreError};
    use crate::workflow::{ParticipantId, TradeError, TradeId, TradeRole, TradeState};

    #[test]
    fn empty_store_has_no_offers() {
        assert_eq!(TradeStore::default().offers().count(), 0);
    }

    #[test]
    fn offers_excludes_accepted_and_cancelled_trades_without_removing_them() {
        use std::collections::HashSet;

        let mut store = TradeStore::default();
        let seller = ParticipantId::new();
        let first = store.create_trade(seller);
        let second = store.create_trade(seller);
        let accepted = store.create_trade(seller);
        let cancelled = store.create_trade(seller);
        store.accept_trade(&accepted, ParticipantId::new()).unwrap();
        store.cancel(&cancelled, seller).unwrap();

        let offered: HashSet<_> = store.offers().map(|trade| trade.id()).collect();
        assert_eq!(offered, HashSet::from([first, second]));
        assert_eq!(store.get(&accepted).unwrap().state(), TradeState::Agreed);
        assert_eq!(
            store.get(&cancelled).unwrap().state(),
            TradeState::Cancelled
        );
        assert_eq!(store.trades.len(), 4);

        store.cancel(&first, seller).unwrap();
        store.accept_trade(&second, ParticipantId::new()).unwrap();

        assert_eq!(store.offers().count(), 0);
        assert_eq!(store.trades.len(), 4);
    }

    #[test]
    fn cancelling_an_agreed_trade_preserves_participants_and_other_trades() {
        let mut store = TradeStore::default();
        let seller = ParticipantId::new();
        let buyer = ParticipantId::new();
        let id = store.create_trade(seller);
        let other_id = store.create_trade(seller);
        store.accept_trade(&id, buyer).unwrap();

        assert_eq!(store.cancel(&id, buyer), Ok(()));

        let trade = store.get(&id).unwrap();
        assert_eq!(trade.id(), id);
        assert_eq!(trade.state(), TradeState::Cancelled);
        assert_eq!(trade.role_of(seller), Some(TradeRole::Seller));
        assert_eq!(trade.role_of(buyer), Some(TradeRole::Buyer));
        assert_eq!(store.get(&other_id).unwrap().state(), TradeState::Offered);
        assert_eq!(store.trades.len(), 2);
    }

    #[test]
    fn cancelling_a_missing_trade_preserves_the_store() {
        let mut store = TradeStore::default();
        let seller = ParticipantId::new();
        let id = store.create_trade(seller);
        let missing = TradeId::new();

        assert_eq!(
            store.cancel(&missing, seller),
            Err(TradeStoreError::NotFound(missing))
        );

        assert!(store.get(&missing).is_none());
        assert_eq!(store.get(&id).unwrap().state(), TradeState::Offered);
        assert_eq!(store.trades.len(), 1);
    }

    #[test]
    fn outsider_cancellation_is_rejected_without_changing_the_trade() {
        let mut store = TradeStore::default();
        let seller = ParticipantId::new();
        let id = store.create_trade(seller);

        assert_eq!(
            store.cancel(&id, ParticipantId::new()),
            Err(TradeStoreError::Rejected(TradeError::NotParticipant))
        );

        let trade = store.get(&id).unwrap();
        assert_eq!(trade.state(), TradeState::Offered);
        assert_eq!(trade.role_of(seller), Some(TradeRole::Seller));
    }

    #[test]
    fn repeated_cancellation_preserves_the_terminal_trade() {
        let mut store = TradeStore::default();
        let seller = ParticipantId::new();
        let id = store.create_trade(seller);
        store.cancel(&id, seller).unwrap();

        assert_eq!(
            store.cancel(&id, seller),
            Err(TradeStoreError::Rejected(TradeError::InvalidTransition {
                from: TradeState::Cancelled,
                to: TradeState::Cancelled,
            }))
        );

        let trade = store.get(&id).unwrap();
        assert_eq!(trade.state(), TradeState::Cancelled);
        assert_eq!(trade.role_of(seller), Some(TradeRole::Seller));
        assert_eq!(store.trades.len(), 1);
    }

    #[test]
    fn accepting_a_trade_updates_only_the_requested_trade() {
        let mut store = TradeStore::default();
        let seller = ParticipantId::new();
        let buyer = ParticipantId::new();
        let id = store.create_trade(seller);
        let other_id = store.create_trade(ParticipantId::new());

        assert_eq!(store.accept_trade(&id, buyer), Ok(()));

        let trade = store.get(&id).unwrap();
        assert_eq!(trade.id(), id);
        assert_eq!(trade.state(), TradeState::Agreed);
        assert_eq!(trade.role_of(seller), Some(TradeRole::Seller));
        assert_eq!(trade.role_of(buyer), Some(TradeRole::Buyer));
        let other = store.get(&other_id).unwrap();
        assert_eq!(other.state(), TradeState::Offered);
        assert_eq!(other.role_of(buyer), None);
        assert_eq!(store.trades.len(), 2);
    }

    #[test]
    fn accepting_a_missing_trade_preserves_existing_trades() {
        let mut store = TradeStore::default();
        let id = store.create_trade(ParticipantId::new());
        let missing = TradeId::new();
        let buyer = ParticipantId::new();

        assert_eq!(
            store.accept_trade(&missing, buyer),
            Err(TradeStoreError::NotFound(missing))
        );

        assert!(store.get(&missing).is_none());
        assert_eq!(store.get(&id).unwrap().state(), TradeState::Offered);
        assert_eq!(store.get(&id).unwrap().role_of(buyer), None);
        assert_eq!(store.trades.len(), 1);
    }

    #[test]
    fn seller_acceptance_is_rejected_without_changing_the_offer() {
        let mut store = TradeStore::default();
        let seller = ParticipantId::new();
        let id = store.create_trade(seller);

        assert_eq!(
            store.accept_trade(&id, seller),
            Err(TradeStoreError::Rejected(
                TradeError::SellerCannotAcceptOwnOffer
            ))
        );

        let trade = store.get(&id).unwrap();
        assert_eq!(trade.state(), TradeState::Offered);
        assert_eq!(trade.role_of(seller), Some(TradeRole::Seller));
    }

    #[test]
    fn repeated_acceptance_preserves_the_original_buyer() {
        let mut store = TradeStore::default();
        let id = store.create_trade(ParticipantId::new());
        let buyer = ParticipantId::new();
        let other_buyer = ParticipantId::new();
        store.accept_trade(&id, buyer).unwrap();

        assert_eq!(
            store.accept_trade(&id, other_buyer),
            Err(TradeStoreError::Rejected(TradeError::InvalidTransition {
                from: TradeState::Agreed,
                to: TradeState::Agreed,
            }))
        );

        let trade = store.get(&id).unwrap();
        assert_eq!(trade.state(), TradeState::Agreed);
        assert_eq!(trade.role_of(buyer), Some(TradeRole::Buyer));
        assert_eq!(trade.role_of(other_buyer), None);
    }

    #[test]
    fn missing_trade_returns_none_without_changing_the_store() {
        let mut store = TradeStore::default();
        let missing_id = TradeId::new();

        assert!(store.get(&missing_id).is_none());
        assert!(store.trades.is_empty());

        let existing_id = store.create_trade(ParticipantId::new());

        assert!(store.get(&missing_id).is_none());
        assert!(store.get(&existing_id).is_some());
        assert_eq!(store.trades.len(), 1);
    }

    #[test]
    fn creating_a_trade_stores_it_under_its_returned_id() {
        let seller = ParticipantId::new();
        let mut store = TradeStore::default();

        let id = store.create_trade(seller);

        let trade = store.get(&id).unwrap();
        assert_eq!(trade.id(), id);
        assert_eq!(trade.state(), TradeState::Offered);
        assert_eq!(trade.role_of(seller), Some(TradeRole::Seller));
        assert_eq!(store.trades.len(), 1);
    }

    #[test]
    fn creating_another_trade_preserves_the_existing_trade() {
        let first_seller = ParticipantId::new();
        let second_seller = ParticipantId::new();
        let mut store = TradeStore::default();

        let first_id = store.create_trade(first_seller);
        let second_id = store.create_trade(second_seller);

        assert_ne!(first_id, second_id);
        assert_eq!(store.trades.len(), 2);
        let first = store.get(&first_id).unwrap();
        let second = store.get(&second_id).unwrap();
        assert_eq!(first.id(), first_id);
        assert_eq!(first.role_of(first_seller), Some(TradeRole::Seller));
        assert_eq!(second.id(), second_id);
        assert_eq!(second.role_of(second_seller), Some(TradeRole::Seller));
    }
}
