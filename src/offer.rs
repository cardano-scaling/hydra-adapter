use crate::{
    HeadId,
    cardano::{AssetBalances, AssetId},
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

    pub(crate) fn head_id(&self) -> HeadId {
        self.head_id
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
