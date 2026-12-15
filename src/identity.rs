use std::{error::Error, fmt::Display, time::Instant};

use crate::workflow::ParticipantId;
use pallas_addresses::{Address, ShelleyAddress, ShelleyPaymentPart};
use pallas_crypto::hash::Hash;

pub(crate) mod presentation;
mod proof;
mod sessions;
mod web;

pub(crate) use sessions::{
    ChallengeView, IdentityError, IdentitySessions, IdentityView, MenuSession, VerificationView,
    VerifiedParticipant,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParticipantAddress {
    address: ShelleyAddress,
}

pub(crate) struct OwnershipChallenge {
    participant_id: ParticipantId,
    address: ParticipantAddress,
    payload: Vec<u8>,
    expires_at: Instant,
}

#[derive(Debug)]
pub(crate) enum ParticipantAddressError {
    InvalidAddress(pallas_addresses::Error),
    UnsupportedAddress,
}

impl TryFrom<&str> for ParticipantAddress {
    type Error = ParticipantAddressError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        let addr: Address = value
            .parse()
            .map_err(ParticipantAddressError::InvalidAddress)?;
        match addr {
            Address::Shelley(address) => match address.payment() {
                ShelleyPaymentPart::Key(_) => Ok(Self { address }),
                ShelleyPaymentPart::Script(_) => Err(ParticipantAddressError::UnsupportedAddress),
            },

            _ => Err(ParticipantAddressError::UnsupportedAddress),
        }
    }
}

impl Display for ParticipantAddressError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParticipantAddressError::InvalidAddress(error) => write!(f, "invalid address: {error}"),
            ParticipantAddressError::UnsupportedAddress => {
                write!(
                    f,
                    "unsupported address type (must be Shelley with payment key)"
                )
            }
        }
    }
}

impl Error for ParticipantAddressError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            ParticipantAddressError::InvalidAddress(error) => Some(error),
            ParticipantAddressError::UnsupportedAddress => None,
        }
    }
}

impl ParticipantAddress {
    pub(crate) fn payment_key_hash(&self) -> &Hash<28> {
        self.address.payment().as_hash()
    }
}

impl OwnershipChallenge {
    fn new(
        participant_id: ParticipantId,
        address: ParticipantAddress,
        origin: &str,
        expires_at: Instant,
    ) -> Self {
        let payload = serde_json::json!({
            "purpose": "hydra-adapter/address-ownership/v1",
            "origin": origin,
            "participantId": participant_id,
            "address": hex::encode(address.address.to_vec()),
            "nonce": uuid::Uuid::new_v4(),
        })
        .to_string()
        .into_bytes();
        Self {
            participant_id,
            address,
            payload,
            expires_at,
        }
    }

    pub(crate) fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }
}

#[cfg(test)]
mod tests {
    use super::{OwnershipChallenge, ParticipantAddress, ParticipantAddressError};
    use crate::workflow::ParticipantId;
    use pallas_addresses::{
        Address, Network, Pointer, ShelleyAddress, ShelleyDelegationPart, ShelleyPaymentPart,
        StakeAddress, StakePayload,
    };
    use pallas_crypto::hash::Hash;
    use std::{
        error::Error,
        time::{Duration, Instant},
    };

    #[test]
    fn ownership_challenge_expires_at_its_deadline() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let challenge = OwnershipChallenge {
            participant_id: ParticipantId::new(),
            address: ParticipantAddress {
                address: ShelleyAddress::new(
                    Network::Testnet,
                    ShelleyPaymentPart::Key([1; 28].into()),
                    ShelleyDelegationPart::Null,
                ),
            },
            payload: b"test challenge".to_vec(),
            expires_at: deadline,
        };

        assert!(!challenge.is_expired(deadline - Duration::from_nanos(1)));
        assert!(challenge.is_expired(deadline));
        assert!(challenge.is_expired(deadline + Duration::from_nanos(1)));
    }

    #[test]
    fn standard_error_interface_preserves_the_parse_failure() {
        let error = ParticipantAddress::try_from("not-an-address").unwrap_err();
        let error: &dyn Error = &error;
        let source = error.source().expect("original parse error");

        assert!(source.downcast_ref::<pallas_addresses::Error>().is_some());
        assert!(error.to_string().contains(&source.to_string()));
        assert!(
            ParticipantAddressError::UnsupportedAddress
                .source()
                .is_none()
        );
    }

    #[test]
    fn accepts_payment_keys_and_preserves_the_complete_address() {
        for network in [Network::Testnet, Network::Mainnet] {
            for delegation in [
                ShelleyDelegationPart::Null,
                ShelleyDelegationPart::Key([2; 28].into()),
                ShelleyDelegationPart::Script([3; 28].into()),
                ShelleyDelegationPart::Pointer(Pointer::new(1, 2, 3)),
            ] {
                let address = ShelleyAddress::new(
                    network,
                    ShelleyPaymentPart::Key([1; 28].into()),
                    delegation,
                );
                let text = address.to_bech32().unwrap();

                let participant = ParticipantAddress::try_from(text.as_str()).unwrap();

                assert_eq!(participant.payment_key_hash(), &Hash::from([1; 28]));
                assert_eq!(participant.address, address);
            }
        }
    }

    #[test]
    fn rejects_script_payments_even_with_a_staking_key() {
        let address = ShelleyAddress::new(
            Network::Testnet,
            ShelleyPaymentPart::Script([1; 28].into()),
            ShelleyDelegationPart::Key([2; 28].into()),
        )
        .to_bech32()
        .unwrap();

        assert!(matches!(
            ParticipantAddress::try_from(address.as_str()),
            Err(ParticipantAddressError::UnsupportedAddress)
        ));
    }

    #[test]
    fn rejects_stake_addresses() {
        for payload in [
            StakePayload::Stake([1; 28].into()),
            StakePayload::Script([2; 28].into()),
        ] {
            let address = StakeAddress::new(Network::Testnet, payload)
                .to_bech32()
                .unwrap();

            assert!(matches!(
                ParticipantAddress::try_from(address.as_str()),
                Err(ParticipantAddressError::UnsupportedAddress)
            ));
        }
    }

    #[test]
    fn rejects_a_valid_byron_address_as_unsupported() {
        let address = "Ae2tdPwUPEZLs4HtbuNey7tK4hTKrwNwYtGqp7bDfCy2WdR3P6735W5Yfpe";
        assert!(matches!(address.parse::<Address>(), Ok(Address::Byron(_))));

        assert!(matches!(
            ParticipantAddress::try_from(address),
            Err(ParticipantAddressError::UnsupportedAddress)
        ));
    }

    #[test]
    fn preserves_parse_errors_for_malformed_input() {
        let valid = ShelleyAddress::new(
            Network::Testnet,
            ShelleyPaymentPart::Key([1; 28].into()),
            ShelleyDelegationPart::Null,
        )
        .to_bech32()
        .unwrap();
        let truncated = &valid[..valid.len() - 1];

        for input in ["", "not-an-address", truncated] {
            match ParticipantAddress::try_from(input) {
                Err(ParticipantAddressError::InvalidAddress(error)) => {
                    assert!(!error.to_string().is_empty());
                }
                other => panic!("expected a parse error for {input:?}, got {other:?}"),
            }
        }
    }
}
