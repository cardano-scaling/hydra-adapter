//! Native-asset identity and exact balance arithmetic, independent of JSON and I/O.

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct AssetId {
    policy: [u8; 28],
    name: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AssetError {
    InvalidPolicyLength,
    InvalidNameLength,
    QuantityOverflow,
}

impl AssetId {
    pub(crate) fn new(policy: &[u8], name: &[u8]) -> Result<Self, AssetError> {
        let policy = policy
            .try_into()
            .map_err(|_| AssetError::InvalidPolicyLength)?;
        if name.len() > 32 {
            return Err(AssetError::InvalidNameLength);
        }
        Ok(Self {
            policy,
            name: name.to_vec(),
        })
    }

    pub(crate) fn policy(&self) -> &[u8; 28] {
        &self.policy
    }

    pub(crate) fn name(&self) -> &[u8] {
        &self.name
    }
}

#[derive(Debug, Default)]
pub(crate) struct AssetBalances(BTreeMap<AssetId, u128>);

impl AssetBalances {
    pub(crate) fn from_entries(
        entries: impl IntoIterator<Item = (AssetId, u128)>,
    ) -> Result<Self, AssetError> {
        let mut balances = Self::default();
        for (asset, quantity) in entries {
            balances.add(asset, quantity)?;
        }
        Ok(balances)
    }

    fn add(&mut self, asset: AssetId, quantity: u128) -> Result<(), AssetError> {
        let balance = self.0.entry(asset).or_default();
        *balance = balance
            .checked_add(quantity)
            .ok_or(AssetError::QuantityOverflow)?;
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
    fn identity_validates_lengths_and_preserves_binary_names() {
        let asset = AssetId::new(&[1; 28], &[0, 255]).unwrap();
        assert_eq!(asset.policy(), &[1; 28]);
        assert_eq!(asset.name(), &[0, 255]);
        assert!(AssetId::new(&[1; 28], &[]).is_ok());
        assert_eq!(
            AssetId::new(&[1; 27], &[]),
            Err(AssetError::InvalidPolicyLength)
        );
        assert_eq!(
            AssetId::new(&[1; 28], &[0; 33]),
            Err(AssetError::InvalidNameLength)
        );
    }

    #[test]
    fn overflow_does_not_replace_the_previous_balance() {
        let asset = AssetId::new(&[1; 28], b"token").unwrap();
        let mut balances = AssetBalances::default();
        balances.add(asset.clone(), u128::MAX).unwrap();
        assert_eq!(
            balances.add(asset.clone(), 1),
            Err(AssetError::QuantityOverflow)
        );
        assert_eq!(
            balances.into_entries().collect::<Vec<_>>(),
            vec![(asset, u128::MAX)]
        );
    }
}
