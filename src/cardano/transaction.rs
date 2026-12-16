//! Preserve the supplied transaction bytes; only verification-key witnesses may change.
use pallas_codec::{minicbor, utils::NonEmptySet};
use pallas_crypto::{
    hash::{Hash, Hasher},
    key::ed25519::{PublicKey, Signature},
};
use pallas_primitives::conway::{Tx, VKeyWitness};
use std::collections::BTreeMap;

pub(crate) use super::submission::MAX_TRANSACTION_BYTES as MAX_TX_BYTES;

#[derive(Clone)]
pub(crate) struct Transaction {
    pub body: Vec<u8>,
    witnesses: BTreeMap<u8, Vec<u8>>,
    tail: Vec<u8>,
    pub signatures: BTreeMap<Hash<28>, VKeyWitness>,
}

impl Transaction {
    pub fn decode(hex: &str) -> Result<Self, String> {
        if hex.len() > MAX_TX_BYTES * 2 {
            return Err("transaction exceeds 512 KiB".into());
        }
        let bytes = hex::decode(hex).map_err(|_| "transaction must be hexadecimal CBOR")?;
        let mut decoder = minicbor::Decoder::new(&bytes);
        let tx: Tx<'_> = decoder
            .decode()
            .map_err(|_| "expected a complete Conway transaction")?;
        if decoder.position() != bytes.len() || !tx.success {
            return Err("expected one valid transaction with no trailing bytes".into());
        }
        let mut decoder = minicbor::Decoder::new(&bytes);
        if decoder.array().map_err(|_| "invalid transaction array")? != Some(4) {
            return Err("expected a four-element transaction array".into());
        }
        let body = item(&mut decoder)?;
        let count = decoder
            .map()
            .map_err(|_| "invalid witness map")?
            .ok_or("indefinite witness maps are not supported")?;
        let mut witnesses = BTreeMap::new();
        for _ in 0..count {
            let key = decoder.u8().map_err(|_| "invalid witness key")?;
            if key > 7 || witnesses.insert(key, item(&mut decoder)?).is_some() {
                return Err("unknown or duplicate witness field".into());
            }
        }
        let tail = bytes[decoder.position()..].to_vec();
        let hash = Hasher::<256>::hash(&body);
        let mut signatures = BTreeMap::new();
        for witness in tx.transaction_witness_set.vkeywitness.iter().flatten() {
            let public: [u8; 32] = witness
                .vkey
                .as_slice()
                .try_into()
                .map_err(|_| "invalid verification key")?;
            let signature: [u8; 64] = witness
                .signature
                .as_slice()
                .try_into()
                .map_err(|_| "invalid signature size")?;
            if !PublicKey::from(public).verify_strict(hash.as_ref(), &Signature::from(signature)) {
                return Err("invalid transaction signature".into());
            }
            let key_hash = Hasher::<224>::hash(&public);
            if signatures.insert(key_hash, witness.clone()).is_some() {
                return Err("duplicate signing key".into());
            }
        }
        witnesses.remove(&0);
        Ok(Self {
            body,
            witnesses,
            tail,
            signatures,
        })
    }

    pub fn id(&self) -> String {
        Hasher::<256>::hash(&self.body).to_string()
    }

    pub fn same_payload(&self, other: &Self) -> bool {
        self.body == other.body && self.tail == other.tail && self.witnesses == other.witnesses
    }

    pub fn to_hex(&self) -> Result<String, String> {
        let mut bytes = vec![0x84];
        bytes.extend_from_slice(&self.body);
        let has_keys = !self.signatures.is_empty();
        minicbor::Encoder::new(&mut bytes)
            .map((self.witnesses.len() + usize::from(has_keys)) as u64)
            .map_err(|_| "cannot encode witnesses")?;
        if has_keys {
            bytes.push(0);
            let keys = NonEmptySet::try_from(self.signatures.values().cloned().collect::<Vec<_>>())
                .map_err(|_| "missing signatures")?;
            minicbor::encode(keys, &mut bytes).map_err(|_| "cannot encode signatures")?;
        }
        for (key, value) in &self.witnesses {
            bytes.push(*key);
            bytes.extend_from_slice(value);
        }
        bytes.extend_from_slice(&self.tail);
        if bytes.len() > MAX_TX_BYTES {
            return Err("signed transaction exceeds 512 KiB".into());
        }
        Ok(hex::encode(bytes))
    }
}

fn item(decoder: &mut minicbor::Decoder<'_>) -> Result<Vec<u8>, String> {
    let start = decoder.position();
    decoder.skip().map_err(|_| "invalid CBOR item")?;
    Ok(decoder.input()[start..decoder.position()].to_vec())
}

impl crate::ledger::SigningTransaction for Transaction {
    type TransactionId = super::TxId;
    type Signer = super::SignerId;

    fn decode(encoded: &str) -> Result<Self, String> {
        Self::decode(encoded)
    }
    fn encode(&self) -> Result<String, String> {
        self.to_hex()
    }
    fn same_payload(&self, other: &Self) -> bool {
        self.same_payload(other)
    }
    fn has_signature(&self, signer: &Self::Signer) -> bool {
        self.signatures.contains_key(signer)
    }
    fn signers(&self) -> impl Iterator<Item = Self::Signer> {
        self.signatures.keys().copied()
    }
    fn preserves_signatures(&self, original: &Self) -> bool {
        original
            .signatures
            .iter()
            .all(|(key, witness)| self.signatures.get(key) == Some(witness))
    }
    fn merge_signatures(&mut self, other: Self) {
        self.signatures.extend(other.signatures);
    }
}
