//! Exact balance aggregation for Cardano assets, independent of JSON and I/O.
use crate::cardano::AssetId;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BalanceError {
    QuantityOverflow,
}

#[derive(Debug, Default)]
pub(crate) struct AssetBalances(BTreeMap<AssetId, u128>);

impl AssetBalances {
    pub(crate) fn add(&mut self, asset: AssetId, quantity: u128) -> Result<(), BalanceError> {
        let balance = self.0.entry(asset).or_default();
        *balance = balance
            .checked_add(quantity)
            .ok_or(BalanceError::QuantityOverflow)?;
        Ok(())
    }

    pub(crate) fn into_entries(self) -> impl Iterator<Item = (AssetId, u128)> {
        self.0.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overflow_does_not_replace_the_previous_balance() {
        let asset = AssetId::new(&[1; 28], b"token").unwrap();
        let mut balances = AssetBalances::default();
        balances.add(asset.clone(), u128::MAX).unwrap();
        assert_eq!(
            balances.add(asset.clone(), 1),
            Err(BalanceError::QuantityOverflow)
        );
        assert_eq!(
            balances.into_entries().collect::<Vec<_>>(),
            vec![(asset, u128::MAX)]
        );
    }
}
