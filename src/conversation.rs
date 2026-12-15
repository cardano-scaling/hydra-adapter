//! Main-menu decisions. No transport, JSON, storage, or network effects belong here.
use crate::identity::VerifiedParticipant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UserAction {
    ViewHeadStatus,
    BrowseOffers,
    ConnectAddress,
    CheckAddressStatus,
    ViewFunds,
    CreateOffer,
}

pub(crate) fn parse_user_action(input: &str) -> Option<UserAction> {
    match input.trim() {
        "1" => Some(UserAction::ViewHeadStatus),
        "2" => Some(UserAction::BrowseOffers),
        "3" => Some(UserAction::ConnectAddress),
        "4" => Some(UserAction::CheckAddressStatus),
        "5" => Some(UserAction::ViewFunds),
        "8" => Some(UserAction::CreateOffer),
        _ => None,
    }
}

pub(crate) enum MenuInput {
    Open,
    Invalid,
    Action(UserAction),
}

impl MenuInput {
    pub(crate) fn parse(input: Option<&str>) -> Self {
        match input {
            None => Self::Open,
            Some(input) => parse_user_action(input).map_or(Self::Invalid, Self::Action),
        }
    }
}

pub(crate) enum MenuDecision {
    ShowMenu,
    RejectInput,
    ViewHeadStatus,
    BrowseOffers,
    ConnectAddress,
    ViewFunds(VerifiedParticipant),
}

pub(crate) fn is_available(action: UserAction, verified: bool) -> bool {
    match action {
        UserAction::ViewHeadStatus | UserAction::BrowseOffers | UserAction::CheckAddressStatus => {
            true
        }
        UserAction::ConnectAddress => !verified,
        UserAction::ViewFunds => verified,
        UserAction::CreateOffer => false,
    }
}

pub(crate) fn decide(input: MenuInput, participant: Option<VerifiedParticipant>) -> MenuDecision {
    let action = match input {
        MenuInput::Open => return MenuDecision::ShowMenu,
        MenuInput::Invalid => return MenuDecision::RejectInput,
        MenuInput::Action(action) => action,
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
        UserAction::CreateOffer => MenuDecision::RejectInput,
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
    fn unavailable_actions_and_invalid_input_never_become_commands() {
        for participant in [None, Some(verified())] {
            assert!(matches!(
                decide(
                    MenuInput::Action(UserAction::CreateOffer),
                    participant.clone()
                ),
                MenuDecision::RejectInput
            ));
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
                (UserAction::CreateOffer, false, false),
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
            assert_eq!(parse_user_action(input), Some(UserAction::ViewHeadStatus));
        }
    }

    #[test]
    fn menu_action_rejects_text_and_unoffered_numbers() {
        for input in [
            "", " ", "0", "6", "10", "01", "+1", "1.0", "1 please", "buy", "1 2",
        ] {
            assert_eq!(parse_user_action(input), None, "input: {input:?}");
        }
    }
}
