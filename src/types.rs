use serde::Deserialize;
use std::fmt;

pub struct HydraConfig {
    pub node_url: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Deserialize, serde::Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct HeadId([u8; 28]);

impl fmt::Display for HeadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0.as_ref() {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for HeadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HeadId({self})")
    }
}

impl TryFrom<String> for HeadId {
    type Error = hex::FromHexError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let mut bytes = [0; 28];
        hex::decode_to_slice(value, &mut bytes)?;
        Ok(Self(bytes))
    }
}

impl From<HeadId> for String {
    fn from(id: HeadId) -> Self {
        id.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_head_id_from_json() {
        let json = format!("\"{}\"", "ab".repeat(28));

        let id: HeadId = serde_json::from_str(&json).unwrap();

        assert_eq!(id, HeadId([0xab; 28]));
    }

    #[test]
    fn rejects_invalid_head_ids() {
        for input in [
            "ab".repeat(27), // Too short.
            "ab".repeat(29), // Too long.
            "zz".repeat(28), // Invalid hex.
        ] {
            let json = format!("\"{input}\"");

            assert!(serde_json::from_str::<HeadId>(&json).is_err());
        }
    }

    #[test]
    fn formats_head_id_as_hex() {
        let id = HeadId([0x0a; 28]);
        let expected = "0a".repeat(28);

        assert_eq!(id.to_string(), expected);
        assert_eq!(format!("{id:#?}"), format!("HeadId({expected})"));
    }
}
