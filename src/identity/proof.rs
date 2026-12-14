use super::{IdentityError, OwnershipChallenge};
use coset::{
    CborSerializable, CoseKey, CoseSign1, Label, RegisteredLabel, TaggedCborSerializable,
    cbor::value::Value, iana,
};
use pallas_crypto::{
    hash::Hasher,
    key::ed25519::{PublicKey, Signature},
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum OwnershipProof {
    Wallet {
        signature: String,
        key: String,
    },
    KeyFile {
        #[serde(rename = "publicKey")]
        public_key: String,
        signature: String,
    },
}

fn invalid() -> IdentityError {
    IdentityError::Invalid(
        "The signature does not prove control of this address for this request".into(),
    )
}

fn bytes(hex: &str) -> Result<Vec<u8>, IdentityError> {
    if hex.len() > 16 * 1024 {
        return Err(invalid());
    }
    hex::decode(hex).map_err(|_| invalid())
}

fn verify_key(
    challenge: &OwnershipChallenge,
    public: &[u8],
    signature: &[u8],
    message: &[u8],
) -> Result<(), IdentityError> {
    let public: [u8; 32] = public.try_into().map_err(|_| invalid())?;
    let signature: [u8; 64] = signature.try_into().map_err(|_| invalid())?;
    if &Hasher::<224>::hash(&public) != challenge.address.payment_key_hash()
        || !PublicKey::from(public).verify_strict(message, &Signature::from(signature))
    {
        return Err(invalid());
    }
    Ok(())
}

impl OwnershipProof {
    pub(super) fn verify(&self, challenge: &OwnershipChallenge) -> Result<(), IdentityError> {
        match self {
            Self::KeyFile {
                public_key,
                signature,
            } => verify_key(
                challenge,
                &bytes(public_key)?,
                &bytes(signature)?,
                &challenge.payload,
            ),
            Self::Wallet { signature, key } => {
                let signature = bytes(signature)?;
                let signed = CoseSign1::from_slice(&signature)
                    .or_else(|_| CoseSign1::from_tagged_slice(&signature))
                    .map_err(|_| invalid())?;
                let key = CoseKey::from_slice(&bytes(key)?).map_err(|_| invalid())?;
                let eddsa = Some(coset::Algorithm::Assigned(iana::Algorithm::EdDSA));
                let address_label = Label::Text("address".into());
                let address = signed
                    .protected
                    .header
                    .rest
                    .iter()
                    .find(|(label, _)| label == &address_label)
                    .map(|(_, value)| value);
                if signed.payload.as_deref() != Some(challenge.payload.as_slice())
                    || signed.protected.header.alg != eddsa
                    || key.alg != eddsa
                    || key.kty != RegisteredLabel::Assigned(iana::KeyType::OKP)
                    || address != Some(&Value::Bytes(challenge.address.address.to_vec()))
                    || !signed.protected.header.crit.is_empty()
                    || !signed.unprotected.crit.is_empty()
                    || signed.unprotected.alg.is_some()
                    || signed
                        .unprotected
                        .rest
                        .iter()
                        .any(|(label, _)| label == &address_label)
                    || signed
                        .protected
                        .header
                        .rest
                        .iter()
                        .chain(&signed.unprotected.rest)
                        .any(|(label, value)| {
                            label == &Label::Text("hashed".into()) && value != &Value::Bool(false)
                        })
                    || key.params.iter().any(|(label, _)| label == &Label::Int(-4))
                    || signed.protected.header.key_id != key.key_id
                {
                    return Err(invalid());
                }
                let curve = key
                    .params
                    .iter()
                    .find(|(label, _)| label == &Label::Int(-1))
                    .map(|(_, v)| v);
                if curve != Some(&Value::Integer(6.into())) {
                    return Err(invalid());
                }
                let Some(Value::Bytes(public)) = key
                    .params
                    .iter()
                    .find(|(label, _)| label == &Label::Int(-2))
                    .map(|(_, v)| v)
                else {
                    return Err(invalid());
                };
                // coset preserves the original protected-header bytes in the signing structure.
                signed.verify_signature(&[], |signature, message| {
                    verify_key(challenge, public, signature, message)
                })
            }
        }
    }
}
