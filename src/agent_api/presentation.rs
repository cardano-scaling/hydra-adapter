//! A2A response projection. These JSON fields never authorize an action.
use crate::{
    HeadId, HeadInformation, OutputInformation,
    application::{MenuContent, MenuReply},
    conversation::{
        ActiveMenu, MenuDecision,
        menu::{Availability, Menu},
    },
    identity::{IdentityView, MenuSession, VerificationLink},
    workflow::TradeId,
};
use serde::Serialize;

#[derive(Serialize)]
struct MenuOption<'a> {
    number: usize,
    label: String,
    description: &'a str,
    available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    todo: Option<&'a str>,
}

#[derive(Serialize)]
enum MenuError {
    #[serde(rename = "Choose one of the available numbers")]
    InvalidSelection,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
enum QueryStatus<T> {
    Available(T),
    Unavailable { code: &'static str, message: String },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum MenuDetails<'a> {
    Head(QueryStatus<&'a HeadInformation>),
    Funds(FundsResponse<'a>),
    Offers(&'a [TradeId]),
    InventoryUnavailable { code: &'static str, message: String },
}

#[derive(Serialize)]
#[serde(tag = "status", content = "message", rename_all = "camelCase")]
enum L1Status {
    NotConfigured(&'static str),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct L2Funds<'a> {
    head_id: Option<HeadId>,
    utxos: &'a [OutputInformation],
}

#[derive(Serialize)]
struct FundsResponse<'a> {
    address: &'a str,
    l1: L1Status,
    l2: QueryStatus<L2Funds<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MenuResponse<'a> {
    prompt: &'a str,
    options: Vec<MenuOption<'a>>,
    session_token: &'a str,
    identity: &'a IdentityView,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<MenuError>,
    #[serde(flatten)]
    verification: Option<&'a VerificationLink>,
    #[serde(flatten)]
    details: Option<MenuDetails<'a>>,
}

fn menu_options<Action>(menu: &Menu<Action>) -> Vec<MenuOption<'_>> {
    menu.items()
        .map(|item| {
            let (reason, todo) = match item.availability() {
                Availability::Available => (None, None),
                Availability::Unavailable(reason) => (Some(reason), None),
                Availability::Todo(todo) => (None, Some(todo)),
            };
            MenuOption {
                number: item.number(),
                label: format!("[{}] {}", item.number(), item.description()),
                description: item.description(),
                available: item.availability().is_available(),
                reason,
                todo,
            }
        })
        .collect()
}

pub(super) fn menu_session(session: &MenuSession) -> MenuResponse<'_> {
    let (prompt, options) = match &session.menu {
        ActiveMenu::Main(menu) => (menu.prompt(), menu_options(menu)),
        ActiveMenu::LoadingInventory => ("Loading your assets...", Vec::new()),
        ActiveMenu::Asset(menu) => (menu.prompt(), menu_options(menu)),
    };
    let mut response = MenuResponse {
        prompt,
        options,
        session_token: &session.token,
        identity: &session.identity,
        error: None,
        verification: session.verification.as_ref(),
        details: None,
    };

    if matches!(session.decision, MenuDecision::RejectInput) {
        response.error = Some(MenuError::InvalidSelection);
    }

    response
}

pub(super) fn menu(reply: &MenuReply) -> MenuResponse<'_> {
    let mut response = menu_session(&reply.session);
    match &reply.content {
        MenuContent::None => {}
        MenuContent::Head(result) => {
            let status = match result {
                Ok(head) => QueryStatus::Available(head),
                Err(error) => QueryStatus::Unavailable {
                    code: error.code(),
                    message: error.to_string(),
                },
            };
            response.details = Some(MenuDetails::Head(status));
        }
        MenuContent::Offers(offers) => response.details = Some(MenuDetails::Offers(offers)),
        MenuContent::Funds(funds) => {
            let l2 = match &funds.result {
                Ok(funds) => QueryStatus::Available(L2Funds {
                    head_id: funds.head.head_id,
                    utxos: &funds.outputs.utxos,
                }),
                Err(error) => QueryStatus::Unavailable {
                    code: error.code(),
                    message: error.to_string(),
                },
            };
            response.details = Some(MenuDetails::Funds(FundsResponse {
                address: funds.address.as_str(),
                l1: L1Status::NotConfigured("L1 query is not configured"),
                l2,
            }))
        }
        MenuContent::InventoryUnavailable(error) => {
            response.details = Some(MenuDetails::InventoryUnavailable {
                code: error.code(),
                message: error.to_string(),
            });
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::{UserAction, main_menu};
    use serde_json::json;

    #[test]
    fn rendered_choices_preserve_typed_numbers_labels_and_availability() {
        for verified in [false, true] {
            let menu = main_menu(verified);
            let options = serde_json::to_value(menu_options(&menu)).unwrap();
            let options = options.as_array().unwrap();
            assert_eq!(options.len(), if verified { 10 } else { 11 });

            for (typed, rendered) in menu.items().zip(options) {
                let number = typed.number().to_string();
                assert_eq!(rendered["number"], typed.number());
                assert_eq!(rendered["description"], typed.description());
                assert_eq!(
                    rendered["label"],
                    format!("[{number}] {}", typed.description())
                );
                assert_eq!(rendered["available"], menu.resolve(&number).is_some());
            }

            let head = options.iter().find(|item| item["number"] == 1).unwrap();
            assert_eq!(head["label"], "[1] View Head status");
            assert_eq!(menu.resolve("1"), Some(&UserAction::ViewHeadStatus));
            let funds = options.iter().find(|item| item["number"] == 5).unwrap();
            assert_eq!(
                funds.get("reason"),
                (!verified).then_some(&json!("Verify an address first"))
            );
            let create = options.iter().find(|item| item["number"] == 8).unwrap();
            assert_eq!(create["available"], verified);
            assert_eq!(create.get("reason"), funds.get("reason"));
            assert!(create.get("todo").is_none());
            for option in options.iter().filter(|item| {
                let number = item["number"].as_u64().unwrap();
                number >= 6 && number != 8
            }) {
                assert_eq!(option["available"], false);
                assert!(option["todo"].is_string());
                assert!(option.get("reason").is_none());
            }
        }
    }
}
