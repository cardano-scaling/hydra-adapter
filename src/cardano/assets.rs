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

    pub(crate) fn display_name(&self) -> String {
        if self.name.is_empty() {
            "(empty)".into()
        } else {
            match std::str::from_utf8(self.name()) {
                Ok(s) if !s.contains(char::is_control) => format!("{s:?}"),
                _ => hex::encode(&self.name),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_preserves_text_and_falls_back_to_hex_for_controls_and_binary() {
        for (bytes, expected) in [
            (b"HYDRA".as_slice(), "\"HYDRA\""),
            ("Žeton".as_bytes(), "\"Žeton\""),
            (b"", "(empty)"),
            (b"(empty)", "\"(empty)\""),
            (b"A\nB", "410a42"),
            (b"\xff", "ff"),
            (b"ff", "\"ff\""),
            ("A\u{202e}B".as_bytes(), "\"A\\u{202e}B\""),
            ("A\u{2028}B".as_bytes(), "\"A\\u{2028}B\""),
            ("A\u{200b}B".as_bytes(), "\"A\\u{200b}B\""),
        ] {
            let asset = AssetId::new(&[1; 28], bytes).unwrap();
            assert_eq!(asset.display_name(), expected);
            assert_eq!(asset.name(), bytes);
        }
    }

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
