//! Hydra's JSON layout mapped onto Pallas ledger types.

use crate::TxIn;
use pallas_addresses::Address;
use pallas_codec::{
    minicbor,
    utils::{CborWrap, KeepRaw},
};
use pallas_crypto::hash::{Hash, Hasher};
pub use pallas_primitives::conway::{
    DatumOption, PostAlonzoTransactionOutput as LedgerTxOut, ScriptRef, Value,
};
use pallas_primitives::{Bytes, PlutusScript};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt;

pub type Utxo = BTreeMap<TxIn, TxOut>;

struct ValueDebug<'a>(&'a Value);

impl fmt::Debug for ValueDebug<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut map = f.debug_map();

        match self.0 {
            Value::Coin(lovelace) => {
                map.entry(&"lovelace", lovelace);
            }
            Value::Multiasset(lovelace, policies) => {
                map.entry(&"lovelace", lovelace);

                for (policy, assets) in policies {
                    for (name, quantity) in assets {
                        let asset = format!("{}.{}", policy, hex::encode(name.as_slice()));
                        map.entry(&asset, &u64::from(quantity));
                    }
                }
            }
        }

        map.finish()
    }
}

/// A ledger output plus any supplemental datum supplied by the Hydra API.
/// Inline datum and native script CBOR retain their original bytes.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "WireTxOut")]
pub struct TxOut {
    pub output: LedgerTxOut<'static>,
    /// Additional JSON datum data; this is not part of the ledger output itself.
    pub datum: Option<serde_json::Value>,
}

impl fmt::Debug for TxOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bytes = self.output.address.as_slice();
        let address = match Address::from_bytes(bytes) {
            Ok(address) => address.to_string(),
            Err(_) => format!("invalid address: {}", hex::encode(bytes)),
        };

        f.debug_struct("TxOut")
            .field("address", &address)
            .field("value", &ValueDebug(&self.output.value))
            .field("datum", &self.output.datum_option)
            .field("reference_script", &self.output.script_ref)
            .field("supplemental_datum", &self.datum)
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireTxOut {
    address: String,
    value: WireValue,
    datum: Option<serde_json::Value>,
    #[serde(rename = "datumhash")]
    datum_hash: Option<Hash<32>>,
    inline_datum: Option<serde_json::Value>,
    inline_datum_raw: Option<Bytes>,
    #[serde(rename = "inlineDatumhash")]
    inline_datum_hash: Option<Hash<32>>,
    reference_script: Option<WireScript>,
}

#[derive(Deserialize)]
struct WireValue {
    lovelace: u64,
    #[serde(flatten)]
    assets: BTreeMap<Hash<28>, BTreeMap<Bytes, u64>>,
}

impl TryFrom<WireValue> for Value {
    type Error = String;

    fn try_from(wire: WireValue) -> Result<Self, Self::Error> {
        let mut assets = BTreeMap::new();
        for (policy, bundle) in wire.assets {
            if bundle.is_empty() {
                return Err("empty native asset bundle".into());
            }
            let mut tokens = BTreeMap::new();
            for (name, quantity) in bundle {
                if name.len() > 32 {
                    return Err("asset name exceeds 32 bytes".into());
                }
                let quantity = quantity
                    .try_into()
                    .map_err(|_| "native asset quantity must be positive")?;
                tokens.insert(name, quantity);
            }
            assets.insert(policy, tokens);
        }
        Ok(if assets.is_empty() {
            Value::Coin(wire.lovelace)
        } else {
            Value::Multiasset(wire.lovelace, assets)
        })
    }
}

/// Decode exactly one CBOR value. Trailing bytes are never silently discarded.
fn decode_cbor<'b, T: minicbor::Decode<'b, ()>>(bytes: &'b [u8]) -> Result<T, String> {
    let mut decoder = minicbor::Decoder::new(bytes);
    let value = decoder
        .decode()
        .map_err(|err| format!("invalid CBOR: {err}"))?;
    if decoder.position() != bytes.len() {
        return Err("trailing bytes after CBOR value".into());
    }
    Ok(value)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireScript {
    script_language: String,
    script: ScriptEnvelope,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScriptEnvelope {
    #[serde(rename = "type")]
    kind: String,
    cbor_hex: Bytes,
}

impl TryFrom<WireScript> for ScriptRef<'static> {
    type Error = String;

    fn try_from(wire: WireScript) -> Result<Self, Self::Error> {
        let bytes = wire.script.cbor_hex.as_slice();
        let (language, script) = match wire.script.kind.as_str() {
            "SimpleScript" => {
                let script: KeepRaw<'_, pallas_primitives::conway::NativeScript> =
                    decode_cbor(bytes)?;
                (
                    "SimpleScriptLanguage",
                    Self::NativeScript(script.to_owned()),
                )
            }
            "PlutusScriptV1" => (
                "PlutusScriptLanguage PlutusScriptV1",
                Self::PlutusV1Script(PlutusScript(decode_cbor(bytes)?)),
            ),
            "PlutusScriptV2" => (
                "PlutusScriptLanguage PlutusScriptV2",
                Self::PlutusV2Script(PlutusScript(decode_cbor(bytes)?)),
            ),
            "PlutusScriptV3" => (
                "PlutusScriptLanguage PlutusScriptV3",
                Self::PlutusV3Script(PlutusScript(decode_cbor(bytes)?)),
            ),
            other => return Err(format!("unsupported reference script type: {other}")),
        };
        if wire.script_language != language {
            return Err("reference script language does not match its envelope type".into());
        }
        Ok(script)
    }
}

impl TryFrom<WireTxOut> for TxOut {
    type Error = String;

    fn try_from(wire: WireTxOut) -> Result<Self, Self::Error> {
        let address: Address = wire
            .address
            .parse()
            .map_err(|err| format!("invalid address: {err}"))?;
        if matches!(address, Address::Stake(_)) {
            return Err("a reward address cannot be used as an output address".into());
        }
        let datum_option = match wire.inline_datum_raw {
            Some(raw) => {
                if wire.datum_hash.is_some() {
                    return Err("output contains both a datum hash and an inline datum".into());
                }
                if let Some(expected) = wire.inline_datum_hash
                    && Hasher::<256>::hash(raw.as_slice()) != expected
                {
                    return Err("inline datum hash does not match its CBOR".into());
                }
                let datum: KeepRaw<'_, pallas_primitives::conway::PlutusData> =
                    decode_cbor(raw.as_slice())?;
                Some(DatumOption::Data(CborWrap(datum.to_owned())).into())
            }
            None => {
                if wire.inline_datum.is_some() || wire.inline_datum_hash.is_some() {
                    return Err("inline datum requires inlineDatumRaw CBOR".into());
                }
                wire.datum_hash.map(|hash| DatumOption::Hash(hash).into())
            }
        };
        Ok(Self {
            output: LedgerTxOut {
                address: address.to_vec().into(),
                value: wire.value.try_into()?,
                datum_option,
                script_ref: wire
                    .reference_script
                    .map(ScriptRef::try_from)
                    .transpose()?
                    .map(CborWrap),
            },
            datum: wire.datum,
        })
    }
}
