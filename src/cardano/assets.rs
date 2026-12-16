//! Cardano native-asset identity: policy hash and exact name bytes.

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct AssetId {
    policy: [u8; 28],
    name: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AssetError {
    InvalidPolicyLength,
    InvalidNameLength,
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
}
