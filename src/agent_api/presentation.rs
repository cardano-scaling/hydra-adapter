//! A2A response projection. These JSON fields never authorize an action.
use crate::{
    application::{MenuContent, MenuReply},
    conversation::{MenuDecision, UserAction, is_available},
    identity::{IdentityView, MenuSession, presentation::identity},
};
use serde_json::{Value, json};

fn option(number: u8, description: &str, available: bool) -> Value {
    json!({
        "number": number,
        "label": format!("[{number}] {description}"),
        "description": description,
        "available": available,
    })
}

pub(crate) fn menu_session(session: &MenuSession) -> Value {
    let verified = matches!(session.identity, IdentityView::Verified(_));
    let mut options = vec![
        option(
            1,
            "View Head status",
            is_available(UserAction::ViewHeadStatus, verified),
        ),
        option(
            2,
            "Browse trade offers",
            is_available(UserAction::BrowseOffers, verified),
        ),
    ];
    if is_available(UserAction::ConnectAddress, verified) {
        options.push(option(3, "Connect address", true));
    }
    options.push(option(
        4,
        "Check address status",
        is_available(UserAction::CheckAddressStatus, verified),
    ));
    let mut funds = option(
        5,
        "View my funds",
        is_available(UserAction::ViewFunds, verified),
    );
    if !verified {
        funds["reason"] = json!("Verify an address first");
    }
    options.push(funds);
    for (number, description, todo) in [
        (6, "Deposit from L1", "Find L1 funds and prepare a deposit"),
        (
            7,
            "Withdraw to L1 (decommit)",
            "Withdraw ADA or tokens with Head participant approval",
        ),
        (8, "Create an offer", "Choose assets and set trade terms"),
        (9, "Accept an offer", "Join a trade and review its terms"),
        (
            10,
            "View my trades",
            "Show your trades and signing progress",
        ),
        (11, "Cancel a trade", "Cancel an eligible trade"),
    ] {
        let mut item = option(number, description, false);
        item["todo"] = json!(todo);
        options.push(item);
    }
    let mut data = json!({
        "prompt": "Select an action:",
        "options": options,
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
