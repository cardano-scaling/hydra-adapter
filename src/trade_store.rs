use crate::workflow::{ParticipantId, Trade, TradeId};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct TradeStore {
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
}

#[cfg(test)]
mod tests {
    use super::TradeStore;
    use crate::workflow::{ParticipantId, TradeId, TradeRole, TradeState};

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
