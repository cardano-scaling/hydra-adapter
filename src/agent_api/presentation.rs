//! A2A response projection. These JSON fields never authorize an action.
use crate::{
    application::{MenuContent, MenuReply},
    conversation::{
        MenuDecision,
        menu::{Availability, Menu},
    },
    identity::{MenuSession, presentation::identity},
};
use serde::Serialize;
use serde_json::{Value, json};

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

pub(crate) fn menu_session(session: &MenuSession) -> Value {
    let mut data = json!({
        "prompt": session.menu.prompt(),
        "options": menu_options(&session.menu),
        "sessionToken": session.token,
        "identity": identity(&session.identity),
    });
    if matches!(session.decision, MenuDecision::RejectInput) {
        data["error"] = json!("Choose one of the available numbers");
    }
    if let Some(verification) = &session.verification {
        data["verificationUrl"] = json!(verification.url);
        data["verificationExpiresAt"] = json!(verification.expires_at);
    }
    data
}

pub(super) fn menu(reply: MenuReply) -> Value {
    let mut data = menu_session(&reply.session);
    match reply.content {
        MenuContent::None => {}
        MenuContent::Head(result) => {
            data["head"] = match result {
                Ok(head) => json!({
                    "status": "available", "state": head.state,
                    "headId": head.head_id, "readyToFanout": head.ready_to_fanout,
                }),
                Err(error) => failure(error),
            };
        }
        MenuContent::Offers(offers) => data["offers"] = json!(offers),
        MenuContent::Funds(funds) => {
            let l2 = match funds.result {
                Ok(funds) => json!({
                    "status": "available", "headId": funds.head.head_id,
                    "utxos": funds.outputs.utxos,
                }),
                Err(error) => failure(error),
            };
            data["funds"] = json!({
                "address": funds.address,
                "l1": { "status": "notConfigured", "message": "L1 queries not configured" },
                "l2": l2,
            });
        }
    }
    data
}

fn failure(error: crate::QueryError) -> Value {
    json!({"status": "unavailable", "code": error.code(), "message": error.to_string()})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::{UserAction, main_menu};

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
            for option in options
                .iter()
                .filter(|item| item["number"].as_u64().unwrap() >= 6)
            {
                assert_eq!(option["available"], false);
                assert!(option["todo"].is_string());
                assert!(option.get("reason").is_none());
            }
        }
    }
}
