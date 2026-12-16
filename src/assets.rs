//! Exact balance aggregation independent of ledger identity, JSON and I/O.
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BalanceError {
    QuantityOverflow,
}

#[derive(Debug)]
pub(crate) struct AssetBalances<Asset>(BTreeMap<Asset, u128>);

impl<Asset: Ord> AssetBalances<Asset> {
    pub(crate) fn from_entries(
        entries: impl IntoIterator<Item = (Asset, u128)>,
    ) -> Result<Self, BalanceError> {
        let mut balances = Self::default();
        for (asset, quantity) in entries {
            balances.add(asset, quantity)?;
        }
        Ok(balances)
    }

    fn add(&mut self, asset: Asset, quantity: u128) -> Result<(), BalanceError> {
        let balance = self.0.entry(asset).or_default();
        *balance = balance
            .checked_add(quantity)
            .ok_or(BalanceError::QuantityOverflow)?;
        Ok(())
    }

    pub(crate) fn into_entries(self) -> impl Iterator<Item = (Asset, u128)> {
        self.0.into_iter()
    }
}

impl<Asset> Default for AssetBalances<Asset> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overflow_does_not_replace_the_previous_balance() {
        let asset = "token";
        let mut balances = AssetBalances::default();
        balances.add(asset, u128::MAX).unwrap();
        assert_eq!(balances.add(asset, 1), Err(BalanceError::QuantityOverflow));
        assert_eq!(
            balances.into_entries().collect::<Vec<_>>(),
            vec![(asset, u128::MAX)]
        );
    }
}
