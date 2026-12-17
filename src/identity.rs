use std::time::Instant;

use crate::cardano::address::ParticipantAddress;
use crate::workflow::ParticipantId;

pub(crate) mod presentation;
mod sessions;
mod web;

pub(crate) use sessions::{
    ChallengeView, IdentityError, IdentitySessions, IdentityView, MenuSession, VerificationLink,
    VerificationView, VerifiedParticipant,
};

pub(crate) struct OwnershipChallenge {
    participant_id: ParticipantId,
    address: ParticipantAddress,
    payload: Vec<u8>,
    expires_at: Instant,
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
            "address": hex::encode(address.bytes()),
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
    use super::*;
    use pallas_addresses::{Network, ShelleyAddress, ShelleyDelegationPart, ShelleyPaymentPart};
    use std::time::Duration;
    #[test]
    fn ownership_challenge_expires_at_its_deadline() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let challenge = OwnershipChallenge {
            participant_id: ParticipantId::new(),
            address: ParticipantAddress::try_from(
                ShelleyAddress::new(
                    Network::Testnet,
                    ShelleyPaymentPart::Key([1; 28].into()),
                    ShelleyDelegationPart::Null,
                )
                .to_bech32()
                .unwrap()
                .as_str(),
            )
            .unwrap(),
            payload: b"test challenge".to_vec(),
            expires_at: deadline,
        };

        assert!(!challenge.is_expired(deadline - Duration::from_nanos(1)));
        assert!(challenge.is_expired(deadline));
        assert!(challenge.is_expired(deadline + Duration::from_nanos(1)));
    }
}
