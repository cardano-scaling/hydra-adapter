//! The menu reply is serialized directly. It never contains executable actions.
use super::{
    OfferDraft, OfferStep,
    menu::{Availability, Menu},
};
use crate::{
    HeadId, HeadInformation, OutputInformation, QueryError,
    cardano::address::ParticipantAddress,
    identity::{IdentityView, VerificationLink},
    offer::format_ada,
    workflow::TradeId,
};
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct MenuReply {
    #[serde(rename = "sessionToken")]
    pub token: String,
    pub identity: IdentityView,
    #[serde(flatten)]
    pub menu: MenuView,
    #[serde(flatten)]
    pub verification: Option<VerificationLink>,
    #[serde(flatten)]
    pub content: Option<MenuContent>,
}

#[derive(Serialize)]
pub(crate) struct MenuView {
    pub prompt: String,
    options: Vec<MenuOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<MenuError>,
}

#[derive(Serialize)]
struct MenuOption {
    number: usize,
    label: String,
    description: String,
    available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    todo: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) enum MenuError {
    #[serde(rename = "Choose one of the available numbers")]
    InvalidSelection,
    #[serde(rename = "Enter a positive whole quantity within your available balance")]
    InvalidQuantity,
    #[serde(rename = "Enter a positive total in ADA with up to six decimal places")]
    InvalidAdaPrice,
    #[serde(rename = "This is a draft. Type back to edit the total.")]
    ReviewOnly,
}

impl MenuView {
    pub(super) fn loading() -> Self {
        Self::prompt("Loading your assets...".into())
    }

    pub(super) fn draft(offer: &OfferDraft) -> Self {
        let asset_id = match &offer.step {
            OfferStep::Review(reviewed) => reviewed.asset_id(),
            _ => &offer.asset_id,
        };
        let policy = hex::encode(asset_id.policy());
        let name = asset_id.display_name();
        let asset = format!("Policy {policy}, name {name}");
        let prompt = match offer.step {
            OfferStep::EnterQuantity { quantity } => {
                let available = offer.available;
                let instruction = match quantity {
                    None => "Enter a quantity or type all for the full balance.".into(),
                    Some(q) => format!(
                        "Draft quantity {q}. Type next to set the ADA total, enter a new quantity or type all."
                    ),
                };
                format!(
                    "{asset}. Available balance {available}. {instruction} Type back to choose another asset."
                )
            }
            OfferStep::EnterAdaPrice {
                quantity,
                requested_lovelace,
            } => {
                let instruction = match requested_lovelace {
                    None => "Enter the total in ADA, for example 2.5.".into(),
                    Some(amount) => format!(
                        "Current total {} ADA. Type next to keep it or enter a new total.",
                        format_ada(amount)
                    ),
                };
                format!(
                    "{asset}. Quantity {quantity}. {instruction} Type back to edit the quantity."
                )
            }
            OfferStep::Review(ref reviewed) => {
                let total = format_ada(reviewed.requested_lovelace());
                let quantity = reviewed.quantity();
                let head_id = reviewed.head_id();
                let name_hex = hex::encode(asset_id.name());
                let name_in_hex = if name_hex.is_empty() || name_hex == name {
                    String::new()
                } else {
                    format!(" (hex {name_hex})")
                };
                format!(
                    "Review draft for Head {head_id}. {asset}{name_in_hex}. Quantity {quantity}. Total requested {total} ADA. Nothing has been published. Type back to edit the total."
                )
            }
        };
        Self::prompt(prompt)
    }

    fn prompt(prompt: String) -> Self {
        Self {
            prompt,
            options: Vec::new(),
            error: None,
        }
    }

    pub(super) fn with_error(mut self, error: MenuError) -> Self {
        self.error = Some(error);
        self
    }
}

impl<Action> Menu<Action> {
    pub(super) fn invalid_selection(self) -> MenuView {
        MenuView::from(self).with_error(MenuError::InvalidSelection)
    }
}

impl<Action> From<Menu<Action>> for MenuView {
    fn from(menu: Menu<Action>) -> Self {
        let prompt = menu.prompt.into();
        let options = menu
            .into_items()
            .map(|(number, item)| {
                let (available, reason, todo) = match item.availability {
                    Availability::Available(_) => (true, None, None),
                    Availability::Unavailable(reason) => (false, Some(reason), None),
                    Availability::Todo(todo) => (false, None, Some(todo)),
                };
                MenuOption {
                    number,
                    label: format!("[{number}] {}", item.description),
                    description: item.description,
                    available,
                    reason,
                    todo,
                }
            })
            .collect();
        Self {
            prompt,
            options,
            error: None,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum MenuContent {
    Head(QueryStatus<HeadInformation>),
    Funds {
        address: ParticipantAddress,
        l1: L1Status,
        l2: QueryStatus<L2Funds>,
    },
    Offers(Vec<TradeId>),
    InventoryUnavailable {
        code: &'static str,
        message: String,
    },
}

impl MenuContent {
    pub(crate) fn inventory_unavailable(error: QueryError) -> Self {
        Self::InventoryUnavailable {
            code: error.code(),
            message: error.to_string(),
        }
    }

    pub(crate) fn funds(address: ParticipantAddress, result: Result<L2Funds, QueryError>) -> Self {
        Self::Funds {
            address,
            l1: L1Status::NotConfigured("L1 query is not configured"),
            l2: result.into(),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum QueryStatus<T> {
    Available(T),
    Unavailable { code: &'static str, message: String },
}

impl<T> From<Result<T, QueryError>> for QueryStatus<T> {
    fn from(result: Result<T, QueryError>) -> Self {
        match result {
            Ok(value) => Self::Available(value),
            Err(error) => Self::Unavailable {
                code: error.code(),
                message: error.to_string(),
            },
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "status", content = "message", rename_all = "camelCase")]
pub(crate) enum L1Status {
    NotConfigured(&'static str),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct L2Funds {
    pub head_id: Option<HeadId>,
    pub utxos: Vec<OutputInformation>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::{MenuDecision, main_menu};
    use serde_json::json;

    #[test]
    fn rendered_choices_preserve_typed_numbers_labels_and_availability() {
        for verified in [false, true] {
            let menu = main_menu(verified);
            let view = serde_json::to_value(MenuView::from(main_menu(verified))).unwrap();
            let options = view["options"].as_array().unwrap();
            assert_eq!(options.len(), if verified { 10 } else { 11 });

            for ((number, typed), rendered) in main_menu(verified).into_items().zip(options) {
                assert_eq!(rendered["number"], number);
                assert_eq!(rendered["description"], typed.description);
                assert_eq!(
                    rendered["label"],
                    format!("[{number}] {}", typed.description)
                );
                assert_eq!(
                    rendered["available"],
                    menu.resolve(&number.to_string()).is_some()
                );
            }

            let head = options.iter().find(|item| item["number"] == 1).unwrap();
            assert_eq!(head["label"], "[1] View Head status");
            assert_eq!(menu.resolve("1"), Some(MenuDecision::ViewHeadStatus));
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
