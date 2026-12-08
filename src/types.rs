use crate::Utxo;
use pallas_crypto::hash::Hash;
#[cfg(feature = "websocket")]
use tokio::net::TcpStream;

use serde::Deserialize;
use std::fmt;
#[cfg(feature = "websocket")]
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

pub struct HydraConfig {
    pub node_url: String,
}

#[derive(Debug)]
pub enum HydraError {
    InvalidUrl(url::ParseError),
    UnsupportedScheme(String),
    Websocket(String),
    ConnectionTimeout,
    InvalidMessage(serde_json::Error),
    UnsupportedMessage(&'static str),
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub enum HeadStatus {
    Idle,
    Open,
    Closed,
    FanoutPossible,
    FanningOut,
}

#[cfg(feature = "websocket")]
pub type HydraSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Deserialize, serde::Serialize)]
#[serde(transparent)]
pub struct HeadId(Hash<28>);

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
        value.parse().map(Self)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct HeadInfo {
    pub status: HeadStatus,
    pub id: Option<HeadId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TxId(Hash<32>);

impl TryFrom<&str> for TxId {
    type Error = hex::FromHexError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse().map(Self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct TxIn {
    pub tx_id: TxId,
    pub index: u16,
}

impl TryFrom<&str> for TxIn {
    type Error = TxInParseError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        let (hash, index) = value.split_once('#').ok_or(TxInParseError::InvalidFormat)?;
        if index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) {
            return Err(TxInParseError::InvalidFormat);
        }

        let tx_id = TxId::try_from(hash).map_err(TxInParseError::InvalidTxId)?;

        let index = index.parse::<u16>().map_err(TxInParseError::InvalidIndex)?;

        Ok(Self { tx_id, index })
    }
}

impl From<TxIn> for pallas_primitives::TransactionInput {
    fn from(input: TxIn) -> Self {
        Self {
            transaction_id: input.tx_id.0,
            index: u64::from(input.index),
        }
    }
}

impl TryFrom<pallas_primitives::TransactionInput> for TxIn {
    type Error = std::num::TryFromIntError;

    fn try_from(input: pallas_primitives::TransactionInput) -> Result<Self, Self::Error> {
        Ok(Self {
            tx_id: TxId(input.transaction_id),
            index: input.index.try_into()?,
        })
    }
}

#[derive(Debug)]
pub enum TxInParseError {
    InvalidFormat,
    InvalidTxId(hex::FromHexError),
    InvalidIndex(std::num::ParseIntError),
}

impl fmt::Display for TxInParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFormat => {
                write!(
                    f,
                    "expected a transaction hash followed by # and a decimal index"
                )
            }
            Self::InvalidTxId(err) => {
                write!(f, "invalid transaction ID: {err}")
            }
            Self::InvalidIndex(err) => {
                write!(f, "invalid output index: {err}")
            }
        }
    }
}

impl TryFrom<String> for TxIn {
    type Error = TxInParseError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "tag", rename_all_fields = "camelCase")]
pub enum ServerMessage {
    Greetings {
        head_status: HeadStatus,
        hydra_head_id: Option<HeadId>,
        hydra_node_version: String,
        snapshot_utxo: Option<Utxo>,
    },

    SnapshotConfirmed {
        head_id: HeadId,
        snapshot: Snapshot,
    },

    HeadIsOpen {
        head_id: HeadId,
    },

    HeadIsClosed {
        head_id: HeadId,
    },
    ReadyToFanout {
        head_id: HeadId,
    },
    HeadIsFinalized {
        head_id: HeadId,
        #[serde(rename = "finalizedUTxO")]
        finalized_utxo: Utxo,
    },
}

#[derive(Debug, Deserialize)]
pub struct Snapshot {
    pub number: u64,
    pub utxo: Option<Utxo>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_head_id_from_json() {
        let json = format!("\"{}\"", "ab".repeat(28));

        let id: HeadId = serde_json::from_str(&json).unwrap();

        assert_eq!(id, HeadId([0xab; 28].into()));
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
        let id = HeadId([0x0a; 28].into());
        let expected = "0a".repeat(28);

        assert_eq!(id.to_string(), expected);
        assert_eq!(format!("{id:#?}"), format!("HeadId({expected})"));
    }

    #[test]
    fn parses_transaction_id() {
        let input = "ab".repeat(32);

        let id = TxId::try_from(input.as_str()).unwrap();

        assert_eq!(id, TxId([0xab; 32].into()));
    }

    #[test]
    fn parses_transaction_input() {
        let input = format!("{}#3", "ab".repeat(32));

        let tx_in = TxIn::try_from(input.as_str()).unwrap();

        assert_eq!(
            tx_in,
            TxIn {
                tx_id: TxId([0xab; 32].into()),
                index: 3,
            }
        );
    }

    #[test]
    fn rejects_invalid_transaction_input_format() {
        let hash = "ab".repeat(32);

        for input in [
            hash.clone(),
            format!("{hash}#"),
            format!("{hash}#-1"),
            format!("{hash}#+1"),
            format!("{hash}#1#2"),
        ] {
            assert!(
                matches!(
                    TxIn::try_from(input.as_str()),
                    Err(TxInParseError::InvalidFormat)
                ),
                "Unexpected result for {input}"
            );
        }
    }

    #[test]
    fn checks_transaction_input_index_bounds() {
        let hash = "ab".repeat(32);

        for index in [0u16, u16::MAX] {
            let input = format!("{hash}#{index}");
            let tx_in = TxIn::try_from(input.as_str()).unwrap();

            assert_eq!(tx_in.index, index);
        }

        let input = format!("{hash}#65536");

        assert!(matches!(
            TxIn::try_from(input.as_str()),
            Err(TxInParseError::InvalidIndex(_))
        ));
    }
}
