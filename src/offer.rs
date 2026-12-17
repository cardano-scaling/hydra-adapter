use crate::{
    HeadId,
    cardano::{AssetBalances, AssetId},
    identity::VerifiedParticipant,
};

pub(crate) struct OfferInventory {
    owner: VerifiedParticipant,
    head_id: HeadId,
    assets: Vec<(AssetId, u128)>,
}

impl OfferInventory {
    pub(crate) fn new(
        owner: VerifiedParticipant,
        head_id: HeadId,
        balances: AssetBalances,
    ) -> Self {
        let assets = balances.into_entries().collect();
        Self {
            owner,
            head_id,
            assets,
        }
    }

    pub(crate) fn assets(&self) -> &[(AssetId, u128)] {
        &self.assets
    }

    pub(crate) fn owner(&self) -> &VerifiedParticipant {
        &self.owner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Network, workflow::ParticipantId};

    #[test]
    fn inventory_retains_its_verified_owner_and_head() {
        let participant_id = ParticipantId::new();
        let head_id = "ab".repeat(28).try_into().unwrap();
        let owner = VerifiedParticipant {
            participant_id,
            address: "verified address".into(),
            network: Network::Preview,
        };
        let inventory = OfferInventory::new(owner, head_id, AssetBalances::default());

        assert_eq!(inventory.owner.participant_id, participant_id);
        assert_eq!(inventory.owner.address, "verified address");
        assert_eq!(inventory.owner.network, Network::Preview);
        assert_eq!(inventory.head_id, head_id);
    }
}
