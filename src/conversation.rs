//! Menu definitions and decisions. No transport, JSON, storage, or network effects belong here.
mod menu;
pub(crate) mod reply;

use crate::{
    cardano::AssetId,
    offer::{Offer, OfferInventory, parse_ada, parse_quantity},
};
use menu::{Availability, Menu, MenuEntry};
use pallas_primitives::Coin;
use reply::{MenuError, MenuView};
use std::num::NonZeroU128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuDecision {
    ShowMenu,
    ViewHeadStatus,
    BrowseOffers,
    ConnectAddress,
    ViewFunds,
    CreateOffer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AssetAction<'a> {
    Select(&'a AssetId, u128),
    Back,
}

pub(crate) struct OfferDraft {
    asset_id: AssetId,
    available: u128,
    step: OfferStep,
}

enum OfferStep {
    EnterQuantity {
        quantity: Option<NonZeroU128>,
    },
    EnterAdaPrice {
        quantity: NonZeroU128,
        requested_lovelace: Option<Coin>,
    },
    Review(Offer),
}

impl OfferDraft {
    fn edit(&mut self, input: &str, inventory: &OfferInventory) -> Result<(), MenuError> {
        use OfferStep::*;
        self.step = match self.step {
            EnterQuantity { quantity } if input.eq_ignore_ascii_case("next") => EnterAdaPrice {
                quantity: quantity.ok_or(MenuError::InvalidQuantity)?,
                requested_lovelace: None,
            },
            EnterQuantity { .. } => {
                let amount =
                    parse_quantity(self.available, input).ok_or(MenuError::InvalidQuantity)?;
                EnterQuantity {
                    quantity: Some(amount),
                }
            }
            EnterAdaPrice {
                quantity,
                requested_lovelace,
            } => {
                let requested_lovelace = if input.eq_ignore_ascii_case("next") {
                    requested_lovelace
                } else {
                    parse_ada(input)
                }
                .ok_or(MenuError::InvalidAdaPrice)?;

                let offer = inventory
                    .prepare_offer(self.asset_id.clone(), quantity, requested_lovelace)
                    .ok_or(MenuError::InvalidQuantity)?;

                Review(offer)
            }
            Review(_) => return Err(MenuError::ReviewOnly),
        };
        Ok(())
    }
}

pub(crate) enum ConversationState {
    MainMenu,
    LoadingInventory,
    CreatingOffer {
        inventory: Box<OfferInventory>,
        draft: Option<Box<OfferDraft>>,
    },
}

impl ConversationState {
    pub(crate) fn choose_asset(inventory: OfferInventory) -> Self {
        Self::CreatingOffer {
            inventory: Box::new(inventory),
            draft: None,
        }
    }

    /// Apply one input. Local edits only change the draft and the displayed menu.
    pub(crate) fn handle(
        &mut self,
        input: Option<&str>,
        verified: bool,
    ) -> (MenuDecision, MenuView) {
        use MenuDecision::{CreateOffer, ShowMenu};

        let Some(input) = input.map(str::trim) else {
            return (ShowMenu, self.menu(verified));
        };

        match self {
            Self::MainMenu => {
                let menu = main_menu(verified);
                match menu.resolve(input) {
                    Some(CreateOffer) => {
                        *self = Self::LoadingInventory;
                        return (CreateOffer, self.menu(verified));
                    }
                    Some(action) => return (action, menu.into()),
                    None => return (ShowMenu, menu.invalid_selection()),
                }
            }
            Self::LoadingInventory => {}
            Self::CreatingOffer { inventory, draft } => match draft {
                None => {
                    let menu = asset_menu(inventory);
                    match menu.resolve(input) {
                        Some(AssetAction::Back) => *self = Self::MainMenu,
                        Some(AssetAction::Select(asset_id, available)) => {
                            *draft = Some(Box::new(OfferDraft {
                                asset_id: asset_id.clone(),
                                available,
                                step: OfferStep::EnterQuantity { quantity: None },
                            }));
                        }
                        None => return (ShowMenu, menu.invalid_selection()),
                    }
                }
                Some(offer) if input.eq_ignore_ascii_case("back") => {
                    use OfferStep::*;
                    match offer.step {
                        EnterQuantity { .. } => *draft = None,
                        EnterAdaPrice { quantity, .. } => {
                            offer.step = EnterQuantity {
                                quantity: Some(quantity),
                            }
                        }
                        Review(ref reviewed) => {
                            offer.step = EnterAdaPrice {
                                quantity: reviewed.quantity(),
                                requested_lovelace: Some(reviewed.requested_lovelace()),
                            }
                        }
                    }
                }
                Some(offer) => {
                    if let Err(error) = offer.edit(input, inventory) {
                        return (ShowMenu, self.menu(verified).with_error(error));
                    }
                }
            },
        }
        (ShowMenu, self.menu(verified))
    }

    pub(crate) fn menu(&self, verified: bool) -> MenuView {
        match self {
            Self::MainMenu => main_menu(verified).into(),
            Self::LoadingInventory => MenuView::loading(),
            Self::CreatingOffer {
                inventory,
                draft: None,
            } => asset_menu(inventory).into(),
            Self::CreatingOffer {
                draft: Some(offer), ..
            } => MenuView::draft(offer),
        }
    }

    pub(crate) fn inventory_load_failed(&mut self) {
        if matches!(self, Self::LoadingInventory) {
            *self = Self::MainMenu;
        }
    }
}

fn main_menu(verified: bool) -> Menu<MenuDecision> {
    use Availability::{Available, Todo, Unavailable};
    use MenuDecision::*;

    let entry = |description: &str, availability| {
        Some(MenuEntry {
            description: description.into(),
            availability,
        })
    };
    let verified_only = |action| {
        if verified {
            Available(action)
        } else {
            Unavailable("Verify an address first")
        }
    };

    // Keep the slot for Connect address when it is hidden. Later numbers stay fixed.
    Menu::new(
        "Select an action:",
        [
            entry("View Head status", Available(ViewHeadStatus)),
            entry("Browse trade offers", Available(BrowseOffers)),
            if verified {
                None
            } else {
                entry("Connect address", Available(ConnectAddress))
            },
            entry("Check address status", Available(ShowMenu)),
            entry("View my funds", verified_only(ViewFunds)),
            entry(
                "Deposit from L1",
                Todo("Find L1 funds and prepare a deposit"),
            ),
            entry(
                "Withdraw to L1 (decommit)",
                Todo("Withdraw ADA or tokens with Head participant approval"),
            ),
            entry("Create an offer", verified_only(CreateOffer)),
            entry("Accept an offer", Todo("Join a trade and review its terms")),
            entry(
                "View my trades",
                Todo("Show your trades and signing progress"),
            ),
            entry("Cancel a trade", Todo("Cancel an eligible trade")),
        ],
    )
}

fn asset_menu(inventory: &OfferInventory) -> Menu<AssetAction<'_>> {
    let entries = inventory.assets().iter().map(|(asset_id, quantity)| {
        let hex_policy = hex::encode(asset_id.policy());
        let asset_name = asset_id.display_name();
        MenuEntry {
            availability: Availability::Available(AssetAction::Select(asset_id, *quantity)),
            description: format!("{hex_policy} Name: {asset_name} quantity: {quantity}"),
        }
    });
    let back = MenuEntry {
        availability: Availability::Available(AssetAction::Back),
        description: "Back to main menu".into(),
    };
    Menu::new("Select an asset:", entries.chain([back]).map(Some))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cardano::address::ParticipantAddress, config::Network, identity::VerifiedParticipant,
        workflow::ParticipantId,
    };

    fn verified() -> VerifiedParticipant {
        VerifiedParticipant {
            participant_id: ParticipantId::new(),
            address: ParticipantAddress::for_test(),
            network: Network::Preview,
        }
    }

    #[test]
    fn unavailable_actions_and_invalid_input_never_become_commands() {
        for (input, verified) in [("bad", false), ("bad", true), ("3", true)] {
            let (decision, menu) = ConversationState::MainMenu.handle(Some(input), verified);
            assert_eq!(decision, MenuDecision::ShowMenu);
            assert_eq!(menu.error, Some(MenuError::InvalidSelection));
        }
    }

    #[test]
    fn display_eligibility_and_execution_agree_for_all_main_menu_actions() {
        use MenuDecision::*;
        for verified in [false, true] {
            let menu = main_menu(verified);
            let expected = [
                Some(ViewHeadStatus),
                Some(BrowseOffers),
                (!verified).then_some(ConnectAddress),
                Some(ShowMenu),
                verified.then_some(ViewFunds),
                None,
                None,
                verified.then_some(CreateOffer),
                None,
                None,
                None,
            ];
            for (index, choice) in expected.into_iter().enumerate() {
                let number = (index + 1).to_string();
                assert_eq!(menu.resolve(&number), choice, "input {number}");
                let (decision, view) = ConversationState::MainMenu.handle(Some(&number), verified);
                assert_eq!(decision, choice.unwrap_or(ShowMenu), "input {number}");
                assert_eq!(view.error.is_some(), choice.is_none(), "input {number}");
            }
        }
    }

    #[test]
    fn menu_action_accepts_the_displayed_number_with_surrounding_whitespace() {
        for input in ["1", " 1 ", "\t1\n"] {
            assert_eq!(
                main_menu(false).resolve(input),
                Some(MenuDecision::ViewHeadStatus)
            );
        }
    }

    #[test]
    fn menu_action_rejects_text_and_unoffered_numbers() {
        for input in [
            "", " ", "0", "6", "10", "01", "+1", "1.0", "1 please", "buy", "1 2",
        ] {
            assert_eq!(main_menu(false).resolve(input), None, "input: {input:?}");
        }
    }

    #[test]
    fn main_menu_numbers_are_unique_and_stable_after_verification() {
        let guest = main_menu(false);
        let verified = main_menu(true);
        assert_eq!(
            main_menu(false)
                .into_items()
                .map(|(number, _)| number)
                .collect::<Vec<_>>(),
            (1..=11).collect::<Vec<_>>()
        );
        assert_eq!(
            main_menu(true)
                .into_items()
                .map(|(number, _)| number)
                .collect::<Vec<_>>(),
            vec![1, 2, 4, 5, 6, 7, 8, 9, 10, 11]
        );
        assert_eq!(guest.resolve("3"), Some(MenuDecision::ConnectAddress));
        assert_eq!(verified.resolve("3"), None);
        assert_eq!(verified.resolve("4"), Some(MenuDecision::ShowMenu));
        assert_eq!(guest.resolve("5"), None);
        assert_eq!(verified.resolve("5"), Some(MenuDecision::ViewFunds));
        assert_eq!(guest.resolve("8"), None);
        assert_eq!(verified.resolve("8"), Some(MenuDecision::CreateOffer));
        for number in [6, 7, 9, 10, 11] {
            assert_eq!(guest.resolve(&number.to_string()), None);
            assert_eq!(verified.resolve(&number.to_string()), None);
        }
    }

    #[test]
    fn asset_menu_preserves_exact_identities_totals_and_inventory_order() {
        use crate::assets::AssetBalances;

        let unnamed = AssetId::new(&[0x11; 28], &[]).unwrap();
        let binary_name = AssetId::new(&[0x11; 28], &[0, 255]).unwrap();
        let mut balances = AssetBalances::default();
        balances.add(binary_name.clone(), 7).unwrap();
        balances.add(unnamed.clone(), u128::from(u64::MAX)).unwrap();
        balances.add(unnamed.clone(), 1).unwrap();
        let inventory =
            OfferInventory::new(verified(), "ab".repeat(28).try_into().unwrap(), balances);
        let menu = asset_menu(&inventory);
        let choices = asset_menu(&inventory).into_items().collect::<Vec<_>>();

        assert_eq!(choices.len(), 3);
        assert_eq!(
            choices
                .iter()
                .map(|(number, _)| *number)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert!(
            choices
                .iter()
                .all(|(_, entry)| matches!(entry.availability, Availability::Available(_)))
        );
        assert_eq!(
            choices[0].1.description,
            format!(
                "{} Name: (empty) quantity: 18446744073709551616",
                "11".repeat(28)
            )
        );
        assert_eq!(
            choices[1].1.description,
            format!("{} Name: 00ff quantity: 7", "11".repeat(28))
        );
        assert_eq!(choices[2].1.description, "Back to main menu");
        assert!(
            matches!(menu.resolve("1"), Some(AssetAction::Select(asset, n)) if asset == &unnamed && n == u128::from(u64::MAX) + 1)
        );
        assert!(
            matches!(menu.resolve(" 2\n"), Some(AssetAction::Select(asset, 7)) if asset == &binary_name)
        );
        assert!(matches!(menu.resolve("3"), Some(AssetAction::Back)));
        for input in ["0", "4", "01", "+1", "1 please", ""] {
            assert!(menu.resolve(input).is_none(), "input: {input:?}");
        }
        assert_eq!(
            inventory.assets(),
            &[(unnamed, u128::from(u64::MAX) + 1), (binary_name, 7)]
        );
    }

    #[test]
    fn review_adds_hex_only_to_readable_asset_names() {
        for (name, expected) in [
            (b"HYDRA".as_slice(), "\"HYDRA\" (hex 4859445241)"),
            (&[0, 255], "00ff"),
            (&[], "(empty)"),
        ] {
            let asset = AssetId::new(&[1; 28], name).unwrap();
            let mut balances = crate::assets::AssetBalances::default();
            balances.add(asset, 1).unwrap();
            let inventory =
                OfferInventory::new(verified(), "ab".repeat(28).try_into().unwrap(), balances);
            let mut state = ConversationState::choose_asset(inventory);
            for input in ["1", "1", "next", "5"] {
                let (_, menu) = state.handle(Some(input), true);
                assert_eq!(menu.error, None, "input {input}");
            }
            let prompt = state.menu(true).prompt;
            assert!(
                prompt.contains(&format!("name {expected}. Quantity")),
                "{prompt}"
            );
            assert!(
                prompt.contains("Quantity 1. Total requested 5 ADA."),
                "{prompt}"
            );
        }
    }

    #[test]
    fn edits_use_the_selected_assets_balance_and_back_clears_the_quantity() {
        fn assert_draft(state: &ConversationState, asset_id: &AssetId, quantity: Option<u128>) {
            let ConversationState::CreatingOffer {
                draft: Some(draft), ..
            } = state
            else {
                panic!("expected a draft at the quantity prompt");
            };
            assert_eq!(&draft.asset_id, asset_id);
            let OfferStep::EnterQuantity { quantity: actual } = draft.step else {
                panic!("expected the quantity prompt");
            };
            assert_eq!(actual.map(NonZeroU128::get), quantity);
        }

        let first = AssetId::new(&[1; 28], b"a").unwrap();
        let second = AssetId::new(&[1; 28], b"b").unwrap();
        let mut balances = crate::assets::AssetBalances::default();
        balances.add(first.clone(), u128::MAX).unwrap();
        balances.add(second.clone(), 7).unwrap();
        let inventory =
            OfferInventory::new(verified(), "ab".repeat(28).try_into().unwrap(), balances);
        let mut state = ConversationState::choose_asset(inventory);

        let (_, initial) = state.handle(Some("2"), true);
        assert!(initial.error.is_none());
        assert_draft(&state, &second, None);
        for (input, expected) in [("7", 7), ("3", 3), (" AlL ", 7)] {
            let (decision, menu) = state.handle(Some(input), true);
            assert_eq!(decision, MenuDecision::ShowMenu);
            assert!(menu.error.is_none());
            assert_draft(&state, &second, Some(expected));
        }
        let (decision, menu) = state.handle(Some("8"), true);
        assert_eq!(decision, MenuDecision::ShowMenu);
        assert_eq!(menu.error, Some(MenuError::InvalidQuantity));
        assert_draft(&state, &second, Some(7));

        let (_, assets) = state.handle(Some(" Back "), true);
        assert_eq!(assets.prompt, "Select an asset:");
        assert!(matches!(
            &state,
            ConversationState::CreatingOffer { draft: None, .. }
        ));
        let (_, next) = state.handle(Some("1"), true);
        assert!(next.prompt.contains(&u128::MAX.to_string()));
        assert!(!next.prompt.contains("Draft quantity"));
        assert_draft(&state, &first, None);
        let (_, menu) = state.handle(Some(&u128::MAX.to_string()), true);
        assert!(menu.error.is_none());
        assert_draft(&state, &first, Some(u128::MAX));
    }

    #[test]
    fn empty_asset_inventory_still_offers_back_to_main_menu() {
        let inventory = OfferInventory::new(
            verified(),
            "ab".repeat(28).try_into().unwrap(),
            crate::assets::AssetBalances::default(),
        );
        let menu = asset_menu(&inventory);
        let choices = asset_menu(&inventory).into_items().collect::<Vec<_>>();

        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].0, 1);
        assert_eq!(choices[0].1.description, "Back to main menu");
        assert!(matches!(menu.resolve("1"), Some(AssetAction::Back)));
        assert!(menu.resolve("2").is_none());
        assert!(inventory.assets().is_empty());
    }

    #[test]
    fn menu_rejects_noncanonical_and_overflowing_numbers() {
        for input in [
            "00",
            "01",
            "+1",
            "-1",
            "١",
            "１",
            "1\n2",
            "999999999999999999999999999999999999999999999999999999",
        ] {
            assert_eq!(main_menu(false).resolve(input), None, "input: {input:?}");
        }
    }
}
