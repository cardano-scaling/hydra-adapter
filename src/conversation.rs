//! Menu definitions and decisions. No transport, JSON, storage, or network effects belong here.
pub(crate) mod menu;

use crate::{cardano::AssetId, identity::VerifiedParticipant, offer::OfferInventory};
use menu::{Availability, Menu, MenuEntry};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UserAction {
    ViewHeadStatus,
    BrowseOffers,
    ConnectAddress,
    CheckAddressStatus,
    ViewFunds,
    Deposit,
    Withdraw,
    CreateOffer,
    AcceptOffer,
    ViewTrades,
    CancelTrade,
}

#[derive(Clone)]
pub(crate) enum AssetAction {
    Select(AssetId),
    Back,
}

impl UserAction {
    // This order is the main menu's numbering contract. Number before hiding
    // items so verification never changes the meaning of an existing number.
    const ALL: [Self; 11] = [
        Self::ViewHeadStatus,
        Self::BrowseOffers,
        Self::ConnectAddress,
        Self::CheckAddressStatus,
        Self::ViewFunds,
        Self::Deposit,
        Self::Withdraw,
        Self::CreateOffer,
        Self::AcceptOffer,
        Self::ViewTrades,
        Self::CancelTrade,
    ];

    fn definition(self, verified: bool) -> Option<(&'static str, Availability)> {
        use Availability::{Available, Todo, Unavailable};
        Some(match self {
            Self::ViewHeadStatus => ("View Head status", Available),
            Self::BrowseOffers => ("Browse trade offers", Available),
            Self::ConnectAddress if verified => return None,
            Self::ConnectAddress => ("Connect address", Available),
            Self::CheckAddressStatus => ("Check address status", Available),
            Self::ViewFunds => (
                "View my funds",
                if verified {
                    Available
                } else {
                    Unavailable("Verify an address first")
                },
            ),
            Self::Deposit => (
                "Deposit from L1",
                Todo("Find L1 funds and prepare a deposit"),
            ),
            Self::Withdraw => (
                "Withdraw to L1 (decommit)",
                Todo("Withdraw ADA or tokens with Head participant approval"),
            ),
            Self::CreateOffer => (
                "Create an offer",
                if verified {
                    Available
                } else {
                    Unavailable("Verify an address first")
                },
            ),
            Self::AcceptOffer => ("Accept an offer", Todo("Join a trade and review its terms")),
            Self::ViewTrades => (
                "View my trades",
                Todo("Show your trades and signing progress"),
            ),
            Self::CancelTrade => ("Cancel a trade", Todo("Cancel an eligible trade")),
        })
    }
}

pub(crate) enum ConversationState {
    MainMenu,
    LoadingInventory,
    AssetMenu(OfferInventory),
}

impl ConversationState {
    pub(crate) fn active_menu(&self, verified: bool) -> ActiveMenu {
        match self {
            Self::MainMenu => ActiveMenu::Main(main_menu(verified)),
            Self::LoadingInventory => ActiveMenu::LoadingInventory,
            Self::AssetMenu(inventory) => ActiveMenu::Asset(asset_menu(inventory)),
        }
    }
    pub(crate) fn transition(&mut self, decision: &MenuDecision) {
        match (&*self, decision) {
            (Self::MainMenu, MenuDecision::CreateOffer(_)) => {
                *self = Self::LoadingInventory;
            }
            (Self::AssetMenu(_), MenuDecision::BackToMainMenu) => {
                *self = Self::MainMenu;
            }
            _ => {
                // No state change for other decisions.
            }
        }
    }

    pub(crate) fn inventory_load_failed(&mut self) {
        if matches!(self, Self::LoadingInventory) {
            *self = Self::MainMenu;
        }
    }
}

pub(crate) enum ActiveMenu {
    Main(Menu<UserAction>),
    LoadingInventory,
    Asset(Menu<AssetAction>),
}

pub(crate) fn main_menu(verified: bool) -> Menu<UserAction> {
    Menu::new(
        "Select an action:",
        UserAction::ALL.map(|action| {
            action
                .definition(verified)
                .map(|(description, availability)| MenuEntry {
                    action,
                    description: description.into(),
                    availability,
                })
        }),
    )
}

pub(crate) fn asset_menu(inventory: &OfferInventory) -> Menu<AssetAction> {
    let mut entries = inventory
        .assets()
        .iter()
        .map(|(asset_id, quantity)| {
            let hex_policy = hex::encode(asset_id.policy());
            let asset_name = hex::encode(asset_id.name());
            MenuEntry {
                action: AssetAction::Select(asset_id.clone()),
                description: format!("{hex_policy} Name: {asset_name} quantity: {quantity}"),
                availability: Availability::Available,
            }
        })
        .collect::<Vec<_>>();
    entries.push(MenuEntry {
        action: AssetAction::Back,
        description: "Back to main menu".into(),
        availability: Availability::Available,
    });
    Menu::new("Select an asset:", entries.into_iter().map(Some))
}

pub(crate) enum MenuInput {
    Open,
    Invalid,
    Action(UserAction),
    Asset(AssetAction),
}

impl MenuInput {
    pub(crate) fn parse(input: Option<&str>, menu: &ActiveMenu) -> Self {
        match input {
            None => Self::Open,
            Some(input) => match menu {
                ActiveMenu::Main(menu) => menu
                    .resolve(input)
                    .copied()
                    .map_or(Self::Invalid, Self::Action),
                ActiveMenu::LoadingInventory => Self::Open,
                ActiveMenu::Asset(menu) => menu
                    .resolve(input)
                    .cloned()
                    .map_or(Self::Invalid, Self::Asset),
            },
        }
    }
}

pub(crate) enum MenuDecision {
    ShowMenu,
    BackToMainMenu,
    RejectInput,
    ViewHeadStatus,
    BrowseOffers,
    ConnectAddress,
    ViewFunds(VerifiedParticipant),
    CreateOffer(VerifiedParticipant),
}

pub(crate) fn is_available(action: UserAction, verified: bool) -> bool {
    action
        .definition(verified)
        .is_some_and(|(_, availability)| availability.is_available())
}

pub(crate) fn decide(input: MenuInput, participant: Option<VerifiedParticipant>) -> MenuDecision {
    let action = match input {
        MenuInput::Open => return MenuDecision::ShowMenu,
        MenuInput::Invalid => return MenuDecision::RejectInput,
        MenuInput::Action(action) => action,
        MenuInput::Asset(AssetAction::Back) => return MenuDecision::BackToMainMenu,
        MenuInput::Asset(AssetAction::Select(_)) => return MenuDecision::RejectInput,
    };
    if !is_available(action, participant.is_some()) {
        return MenuDecision::RejectInput;
    }
    match action {
        UserAction::ViewHeadStatus => MenuDecision::ViewHeadStatus,
        UserAction::BrowseOffers => MenuDecision::BrowseOffers,
        UserAction::ConnectAddress => MenuDecision::ConnectAddress,
        UserAction::CheckAddressStatus => MenuDecision::ShowMenu,
        UserAction::ViewFunds => match participant {
            Some(participant) => MenuDecision::ViewFunds(participant),
            None => MenuDecision::RejectInput,
        },
        UserAction::CreateOffer => match participant {
            Some(participant) => MenuDecision::CreateOffer(participant),
            None => MenuDecision::RejectInput,
        },
        UserAction::Deposit
        | UserAction::Withdraw
        | UserAction::AcceptOffer
        | UserAction::ViewTrades
        | UserAction::CancelTrade => MenuDecision::RejectInput,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Network, workflow::ParticipantId};

    fn verified() -> VerifiedParticipant {
        VerifiedParticipant {
            participant_id: ParticipantId::new(),
            address: "verified address".into(),
            network: Network::Preview,
        }
    }

    #[test]
    fn funds_decision_requires_verified_identity_and_preserves_it() {
        assert!(matches!(
            decide(MenuInput::Action(UserAction::ViewFunds), None),
            MenuDecision::RejectInput
        ));
        let participant = verified();
        let expected_id = participant.participant_id;
        let MenuDecision::ViewFunds(authorized) =
            decide(MenuInput::Action(UserAction::ViewFunds), Some(participant))
        else {
            panic!("verified participant should be allowed to view funds");
        };
        assert_eq!(authorized.participant_id, expected_id);
        assert_eq!(authorized.address, "verified address");
    }

    #[test]
    fn create_offer_requires_and_preserves_the_verified_participant() {
        let input = || MenuInput::Action(UserAction::CreateOffer);
        assert!(matches!(decide(input(), None), MenuDecision::RejectInput));
        let owner = verified();
        let MenuDecision::CreateOffer(participant) = decide(input(), Some(owner.clone())) else {
            panic!("verified participant should be able to choose an asset");
        };
        assert_eq!(participant.participant_id, owner.participant_id);
        assert_eq!(participant.address, owner.address);
        assert_eq!(participant.network, owner.network);
    }

    #[test]
    fn unavailable_actions_and_invalid_input_never_become_commands() {
        for participant in [None, Some(verified())] {
            assert!(matches!(
                decide(MenuInput::Invalid, participant),
                MenuDecision::RejectInput
            ));
        }
        assert!(matches!(
            decide(
                MenuInput::Action(UserAction::ConnectAddress),
                Some(verified())
            ),
            MenuDecision::RejectInput
        ));
    }

    #[test]
    fn display_eligibility_and_execution_agree_for_all_main_menu_actions() {
        for verified in [false, true] {
            for (action, guest_allowed, verified_allowed) in [
                (UserAction::ViewHeadStatus, true, true),
                (UserAction::BrowseOffers, true, true),
                (UserAction::ConnectAddress, true, false),
                (UserAction::CheckAddressStatus, true, true),
                (UserAction::ViewFunds, false, true),
                (UserAction::Deposit, false, false),
                (UserAction::Withdraw, false, false),
                (UserAction::CreateOffer, false, true),
                (UserAction::AcceptOffer, false, false),
                (UserAction::ViewTrades, false, false),
                (UserAction::CancelTrade, false, false),
            ] {
                let expected = if verified {
                    verified_allowed
                } else {
                    guest_allowed
                };
                let participant = verified.then(self::verified);
                let rejected = matches!(
                    decide(MenuInput::Action(action), participant),
                    MenuDecision::RejectInput
                );
                assert_eq!(
                    is_available(action, verified),
                    expected,
                    "action: {action:?}"
                );
                assert_eq!(rejected, !expected, "action: {action:?}");
            }
        }
    }

    #[test]
    fn menu_action_accepts_the_displayed_number_with_surrounding_whitespace() {
        for input in ["1", " 1 ", "\t1\n"] {
            assert_eq!(
                main_menu(false).resolve(input),
                Some(&UserAction::ViewHeadStatus)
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
            guest.items().map(|item| item.number()).collect::<Vec<_>>(),
            (1..=11).collect::<Vec<_>>()
        );
        assert_eq!(
            verified
                .items()
                .map(|item| item.number())
                .collect::<Vec<_>>(),
            vec![1, 2, 4, 5, 6, 7, 8, 9, 10, 11]
        );
        assert_eq!(guest.resolve("3"), Some(&UserAction::ConnectAddress));
        assert_eq!(verified.resolve("3"), None);
        assert_eq!(verified.resolve("4"), Some(&UserAction::CheckAddressStatus));
        assert_eq!(guest.resolve("5"), None);
        assert_eq!(verified.resolve("5"), Some(&UserAction::ViewFunds));
        assert_eq!(guest.resolve("8"), None);
        assert_eq!(verified.resolve("8"), Some(&UserAction::CreateOffer));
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
        let balances = AssetBalances::from_entries([
            (binary_name.clone(), 7),
            (unnamed.clone(), u128::from(u64::MAX)),
            (unnamed.clone(), 1),
        ])
        .unwrap();
        let inventory =
            OfferInventory::new(verified(), "ab".repeat(28).try_into().unwrap(), balances);
        let menu = asset_menu(&inventory);
        let choices = menu.items().collect::<Vec<_>>();

        assert_eq!(choices.len(), 3);
        assert_eq!(
            choices
                .iter()
                .map(|choice| choice.number())
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert!(
            choices
                .iter()
                .all(|choice| choice.availability().is_available())
        );
        assert_eq!(
            choices[0].description(),
            format!("{} Name:  quantity: 18446744073709551616", "11".repeat(28))
        );
        assert_eq!(
            choices[1].description(),
            format!("{} Name: 00ff quantity: 7", "11".repeat(28))
        );
        assert_eq!(choices[2].description(), "Back to main menu");
        assert!(matches!(menu.resolve("1"), Some(AssetAction::Select(asset)) if asset == &unnamed));
        assert!(
            matches!(menu.resolve(" 2\n"), Some(AssetAction::Select(asset)) if asset == &binary_name)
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
    fn empty_asset_inventory_still_offers_back_to_main_menu() {
        let inventory = OfferInventory::new(
            verified(),
            "ab".repeat(28).try_into().unwrap(),
            crate::assets::AssetBalances::default(),
        );
        let menu = asset_menu(&inventory);
        let choices = menu.items().collect::<Vec<_>>();

        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].number(), 1);
        assert_eq!(choices[0].description(), "Back to main menu");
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
