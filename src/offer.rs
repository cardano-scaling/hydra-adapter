use crate::{
    HeadId,
    cardano::{AssetBalances, AssetId, address::ParticipantAddress},
    identity::VerifiedParticipant,
};
use pallas_primitives::Coin;
use std::num::NonZeroU128;

const LOVELACE_PER_ADA: Coin = 1_000_000;

/// Parse an ADA total exactly. A fraction must be one to six decimal digits.
pub(crate) fn parse_ada(input: &str) -> Option<Coin> {
    let input = input.trim();
    let (whole, fraction) = input.split_once('.').unwrap_or((input, "0"));
    if !(1..=6).contains(&fraction.len())
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }

    let whole = whole.parse::<Coin>().ok()?.checked_mul(LOVELACE_PER_ADA)?;
    let scale = 10_u64.pow(6 - u32::try_from(fraction.len()).ok()?);
    let total = whole.checked_add(fraction.parse::<Coin>().ok()? * scale)?;
    (total > 0).then_some(total)
}

pub(crate) fn format_ada(lovelace: Coin) -> String {
    let whole = lovelace / LOVELACE_PER_ADA;
    let fraction = lovelace % LOVELACE_PER_ADA;
    format!("{whole}.{fraction:06}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

pub(crate) fn parse_quantity(available: u128, input: &str) -> Option<NonZeroU128> {
    if input.trim().eq_ignore_ascii_case("all") {
        return NonZeroU128::new(available);
    }
    let quantity = input.trim().parse::<NonZeroU128>().ok()?;
    (quantity.get() <= available).then_some(quantity)
}

#[derive(Debug)]
pub(crate) struct Offer {
    head_id: HeadId,
    seller: ParticipantAddress,
    asset_id: AssetId,
    quantity: NonZeroU128,
    requested_lovelace: Coin,
}

impl Offer {
    pub(crate) fn quantity(&self) -> NonZeroU128 {
        self.quantity
    }

    pub(crate) fn requested_lovelace(&self) -> Coin {
        self.requested_lovelace
    }

    pub(crate) fn asset_id(&self) -> &AssetId {
        &self.asset_id
    }

    pub(crate) fn seller(&self) -> &ParticipantAddress {
        &self.seller
    }

    pub(crate) fn head_id(&self) -> HeadId {
        self.head_id
    }
}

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

    pub(crate) fn prepare_offer(
        &self,
        asset_id: AssetId,
        quantity: NonZeroU128,
        requested_lovelace: Coin,
    ) -> Option<Offer> {
        let available = self.assets.iter().find(|(id, _)| *id == asset_id)?.1;
        if quantity.get() > available || requested_lovelace == 0 {
            return None;
        }
        Some(Offer {
            head_id: self.head_id,
            seller: self.owner.address.clone(),
            asset_id,
            quantity,
            requested_lovelace,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Network, workflow::ParticipantId};

    #[test]
    fn ada_totals_are_exact_to_one_lovelace() {
        for (input, expected, display) in [
            ("1", 1_000_000, "1"),
            (" 2.500000 ", 2_500_000, "2.5"),
            ("0.000001", 1, "0.000001"),
            ("10.000010", 10_000_010, "10.00001"),
            ("18446744073709.551615", Coin::MAX, "18446744073709.551615"),
        ] {
            assert_eq!(parse_ada(input), Some(expected));
            assert_eq!(format_ada(expected), display);
            assert_eq!(parse_ada(display), Some(expected));
        }
    }

    #[test]
    fn ada_total_rejects_zero_invalid_precision_and_overflow() {
        for input in [
            "",
            "0",
            "0.000000",
            "-1",
            "+1",
            "1.",
            ".5",
            "2.3.4",
            "1e3",
            "1.0000001",
            "2.0000000",
            "2 ADA",
            "0.+5",
            "18446744073709.551616",
            "18446744073710",
            "18446744073709551616",
        ] {
            assert_eq!(parse_ada(input), None, "{input:?}");
        }
    }

    #[test]
    fn inventory_retains_its_verified_owner_and_head() {
        let participant_id = ParticipantId::new();
        let head_id = "ab".repeat(28).try_into().unwrap();
        let address = ParticipantAddress::for_test();
        let owner = VerifiedParticipant {
            participant_id,
            address: address.clone(),
            network: Network::Preview,
        };
        let inventory = OfferInventory::new(owner, head_id, AssetBalances::default());

        assert_eq!(inventory.owner.participant_id, participant_id);
        assert_eq!(inventory.owner.address, address);
        assert_eq!(inventory.owner.network, Network::Preview);
        assert_eq!(inventory.head_id, head_id);
    }

    fn hydra_inventory() -> (OfferInventory, AssetId) {
        let owner = VerifiedParticipant {
            participant_id: ParticipantId::new(),
            address: ParticipantAddress::for_test(),
            network: Network::Preview,
        };
        let head_id = "ab".repeat(28).try_into().unwrap();
        let asset = AssetId::new(&[1; 28], b"HYDRA").unwrap();
        let mut balances = AssetBalances::default();
        balances.add(asset.clone(), 1_000).unwrap();
        (OfferInventory::new(owner, head_id, balances), asset)
    }

    #[test]
    fn prepare_offer_preserves_the_selected_batch_and_total() {
        let (inventory, asset) = hydra_inventory();
        let quantity = NonZeroU128::new(10).unwrap();
        let offer = inventory
            .prepare_offer(asset.clone(), quantity, 5_000_000)
            .unwrap();

        assert_eq!(offer.head_id(), inventory.head_id);
        assert_eq!(offer.seller(), &inventory.owner().address);
        assert_eq!(offer.asset_id(), &asset);
        assert_eq!(offer.quantity(), quantity);
        assert_eq!(offer.requested_lovelace(), 5_000_000);
        assert_eq!(inventory.assets(), &[(asset, 1_000)]);
    }

    #[test]
    fn prepare_offer_checks_the_exact_asset_and_available_balance() {
        let (inventory, asset) = hydra_inventory();
        let other = AssetId::new(&[2; 28], b"HYDRA").unwrap();
        let all = NonZeroU128::new(1_000).unwrap();
        let too_many = NonZeroU128::new(1_001).unwrap();

        assert!(inventory.prepare_offer(other, all, 1).is_none());
        assert!(
            inventory
                .prepare_offer(asset.clone(), too_many, 1)
                .is_none()
        );
        assert!(inventory.prepare_offer(asset, all, 1).is_some());
    }

    #[test]
    fn prepare_offer_rejects_a_zero_total() {
        let (inventory, asset) = hydra_inventory();
        assert!(
            inventory
                .prepare_offer(asset, NonZeroU128::MIN, 0)
                .is_none()
        );
    }
}
