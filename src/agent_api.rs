use crate::{
    HeadStateKind, HydraClient, UtxoFilter,
    identity::{IdentityError, IdentitySessions, UserAction, parse_user_action},
    trade_store::TradeStore,
    workflow::TradeId,
};
use a2a::{
    A2AError, AgentCapabilities, AgentCard, AgentInterface, AgentSkill, StreamResponse,
    TRANSPORT_PROTOCOL_HTTP_JSON,
};
use a2a_server::{
    AgentExecutor, DefaultRequestHandler, ExecutorContext, InMemoryTaskStore, StaticAgentCard,
    agent_card::agent_card_router, rest::rest_router,
};
use futures_util::{StreamExt, stream::BoxStream};
use serde::Deserialize;
use serde_json::json;
use std::sync::{Arc, Mutex};

struct HydraAgent {
    client: HydraClient,
    signing: Option<crate::signing::SigningSession>,
    trades: Arc<Mutex<TradeStore>>,
    identities: IdentitySessions,
}

impl HydraAgent {
    fn new(
        client: HydraClient,
        signing: Option<crate::signing::SigningSession>,
        trade_store: Arc<Mutex<TradeStore>>,
        identities: IdentitySessions,
    ) -> Self {
        Self {
            client,
            signing,
            trades: trade_store,
            identities,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
enum AgentRequest {
    HeadState {},
    SigningStatus {},
    Menu {
        input: Option<String>,
        #[serde(rename = "sessionToken")]
        session_token: Option<String>,
    },
}

impl AgentExecutor for HydraAgent {
    fn execute(
        &self,
        ctx: ExecutorContext,
    ) -> BoxStream<'static, Result<StreamResponse, A2AError>> {
        let client = self.client.clone();
        let signing = self.signing.clone();
        let trades = Arc::clone(&self.trades);
        let identities = self.identities.clone();
        futures_util::stream::once(async move {
            let message = match ctx.message {
                Some(message) => message,
                None => return Err(A2AError::invalid_params("Message is required")),
            };
            let request = decode_request(&message)?;

            match request {
                AgentRequest::SigningStatus {} => {
                    let signing = signing.ok_or_else(|| {
                        A2AError::invalid_params("No signing request is configured")
                    })?;
                    let mut reply = a2a::Message::new(
                        a2a::Role::Agent,
                        vec![a2a::Part::data(signing.status())],
                    );
                    reply.context_id = Some(ctx.context_id);
                    Ok(StreamResponse::Message(reply))
                }
                AgentRequest::HeadState {} => {
                    let head = client
                        .head()
                        .await
                        .map_err(|err| A2AError::internal(err.to_string()))?;
                    let data = serde_json::to_value(head)
                        .map_err(|err| A2AError::internal(err.to_string()))?;
                    let mut reply =
                        a2a::Message::new(a2a::Role::Agent, vec![a2a::Part::data(data)]);
                    reply.context_id = Some(ctx.context_id);
                    Ok(StreamResponse::Message(reply))
                }
                AgentRequest::Menu {
                    input,
                    session_token,
                } => {
                    let mut data = identities
                        .menu(&ctx.context_id, session_token.as_deref(), input.as_deref())
                        .map_err(|error| match error {
                            IdentityError::Invalid(message) => A2AError::invalid_params(message),
                            _ => A2AError::internal("Identity sessions are unavailable"),
                        })?;

                    let user_action = input.as_deref().and_then(parse_user_action);

                    if user_action == Some(UserAction::ViewHeadStatus)
                        && data.get("error").is_none()
                    {
                        data["head"] = match client.head().await {
                            Ok(head) => json!({
                                "status":"available", "state":head.state,
                                "headId":head.head_id, "readyToFanout":head.ready_to_fanout,
                            }),
                            Err(error) => json!({
                                "status":"unavailable", "code":error.code(),
                                "message":error.to_string(),
                            }),
                        };
                    }
                    if user_action == Some(UserAction::BrowseOffers) {
                        data["offers"] = serde_json::to_value(offer_ids(&trades)?)
                            .map_err(|error| A2AError::internal(error.to_string()))?;
                    }
                    if matches!(
                        user_action,
                        Some(UserAction::ViewFunds | UserAction::CreateOffer)
                    ) && data.get("error").is_none()
                    {
                        let credential = session_token.as_deref().ok_or_else(|| {
                            A2AError::invalid_params("A verified session is required")
                        })?;
                        let address = identities
                            .verified_address(&ctx.context_id, credential)
                            .map_err(|error| match error {
                                IdentityError::Invalid(message) => {
                                    A2AError::invalid_params(message)
                                }
                                _ => A2AError::internal("Identity sessions are unavailable"),
                            })?;
                        if user_action == Some(UserAction::ViewFunds) {
                            let l2 = match funds(&client, &address).await {
                                Ok((head, outputs)) => json!({
                                    "status": "available",
                                    "headId": head.head_id,
                                    "utxos": outputs.utxos,
                                }),
                                Err(error) => json!({
                                    "status": "unavailable",
                                    "code": error.code(),
                                    "message": error.to_string(),
                                }),
                            };
                            data["funds"] = json!({
                                "address": address,
                                "l1": {
                                    "status": "notConfigured",
                                    "message": "L1 queries not configured",
                                },
                                "l2": l2,
                            });
                        } else {
                            data["offer_assets"] = match offer_assets(&client, &address).await {
                                Ok(assets) => json!({
                                    "status": "available",
                                    "assets": assets,
                                }),
                                Err(error) => json!({
                                    "status": "unavailable",
                                    "code": error.code(),
                                    "message": error.to_string(),
                                }),
                            };
                        }
                    }
                    let mut reply =
                        a2a::Message::new(a2a::Role::Agent, vec![a2a::Part::data(data)]);
                    reply.context_id = Some(ctx.context_id);
                    Ok(StreamResponse::Message(reply))
                }
            }
        })
        .boxed()
    }

    fn cancel(&self, ctx: ExecutorContext) -> BoxStream<'static, Result<StreamResponse, A2AError>> {
        let error = A2AError::task_not_cancelable(&ctx.task_id);
        futures_util::stream::once(async move { Err(error) }).boxed()
    }
}

async fn funds(
    client: &HydraClient,
    address: &str,
) -> Result<(crate::HeadInformation, crate::UtxoInformation), crate::QueryError> {
    let head = client.head().await?;
    if head.state != HeadStateKind::Open {
        return Err(crate::QueryError::HeadNotOpen(format!("{:?}", head.state)));
    }
    let filter = UtxoFilter::new(Some(address), None)?;
    let utxo = client.utxos(&filter).await?;
    Ok((head, utxo))
}

async fn offer_assets(
    client: &HydraClient,
    address: &str,
) -> Result<Vec<crate::AssetAmount>, crate::QueryError> {
    let (_, outputs) = funds(client, address).await?;
    outputs.asset_balances()
}

fn head_skill() -> AgentSkill {
    AgentSkill {
        id: "head-state".to_string(),
        name: "Read Head state".to_string(),
        description: "Read the current Head state and identifier of the connected Hydra Head"
            .to_string(),
        tags: vec!["hydra".to_string(), "head".to_string()],
        examples: None,
        input_modes: None,
        output_modes: None,
        security_requirements: None,
    }
}

fn menu_skill() -> AgentSkill {
    AgentSkill {
        id: "menu".to_string(),
        name: "Trade menu".to_string(),
        description: "View Head status, browse offers, verify an address and view its Head funds through numbered actions. Copy server-provided labels exactly. Show unavailable actions with their reason or TODO. Preserve sessionToken and contextId. Forward user input unchanged. Never request private keys."
            .to_string(),
        tags: vec!["hydra".to_string(), "menu".to_string()],
        examples: Some(vec![
            r#"{"operation":"menu"}"#.to_owned(),
            r#"{"operation":"menu","input": "1"}"#.to_owned(),
        ]),
        input_modes: None,
        output_modes: None,
        security_requirements: None,
    }
}

fn offer_ids(trades: &Mutex<TradeStore>) -> Result<Vec<TradeId>, A2AError> {
    let trade_offers = trades
        .lock()
        .map_err(|_| A2AError::internal("Failed to lock trade store".to_string()))?;
    Ok(trade_offers.offers().map(|trade| trade.id()).collect())
}

pub(crate) fn agent_card(endpoint_url: &str, signing: bool) -> AgentCard {
    let mut skills = vec![head_skill(), menu_skill()];
    if signing {
        skills.push(AgentSkill {
            id: "signing-status".into(), name: "Prepared transaction signing".into(),
            description: "Get user signing links and the outcome of the operator-prepared transaction. Never request private keys.".into(),
            tags: vec!["hydra".into(), "signing".into()], examples: None, input_modes: None, output_modes: None, security_requirements: None,
        });
    }
    AgentCard {
        name: "Hydra adapter".to_string(),
        description: "Read live information from the connected Hydra Head.".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        supported_interfaces: vec![AgentInterface::new(
            endpoint_url,
            TRANSPORT_PROTOCOL_HTTP_JSON,
        )],
        capabilities: AgentCapabilities::default(),
        default_input_modes: vec!["application/json".to_string()],
        default_output_modes: vec!["application/json".to_string()],
        skills,
        provider: None,
        documentation_url: None,
        icon_url: None,
        security_schemes: None,
        security_requirements: None,
        signatures: None,
    }
}

pub(crate) fn discovery_router(endpoint_url: &str, signing: bool) -> axum::Router {
    let card = agent_card(endpoint_url, signing);
    agent_card_router(Arc::new(StaticAgentCard::new(card)))
}

pub(crate) fn request_router(
    client: HydraClient,
    signing: Option<crate::signing::SigningSession>,
    trade_store: Arc<Mutex<TradeStore>>,
    identities: IdentitySessions,
) -> axum::Router {
    let executor = HydraAgent::new(client, signing, trade_store, identities);
    let task_store = InMemoryTaskStore::new();
    let handler = Arc::new(
        DefaultRequestHandler::new(executor, task_store)
            .with_default_input_modes(vec!["application/json".to_owned()]),
    );
    rest_router(handler)
}

fn decode_request(message: &a2a::Message) -> Result<AgentRequest, A2AError> {
    if message.role != a2a::Role::User || message.parts.len() != 1 {
        return Err(A2AError::invalid_params(
            "Expected a user message containing one part",
        ));
    }

    match &message.parts[0].content {
        a2a::PartContent::Data(data) => {
            AgentRequest::deserialize(data).map_err(|err| A2AError::invalid_params(err.to_string()))
        }
        _ => Err(A2AError::invalid_params("JSON data part is required")),
    }
}

#[cfg(test)]
mod tests {
    use super::{HydraAgent, UserAction, offer_ids, parse_user_action};
    use crate::{
        HydraClient, HydraConfig, TradeStore,
        workflow::{ParticipantId, TradeRole, TradeState},
    };
    use std::sync::{Arc, Mutex};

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

    #[test]
    fn offer_ids_returns_owned_results_and_reflects_store_updates() {
        let store = Mutex::new(TradeStore::default());
        assert!(offer_ids(&store).unwrap().is_empty());
        let seller = ParticipantId::new();
        let id = store.lock().unwrap().create_trade(seller);

        let offered = offer_ids(&store).unwrap();
        assert_eq!(offered, vec![id]);
        assert_eq!(
            serde_json::to_value(&offered).unwrap(),
            serde_json::json!([id])
        );

        store.lock().unwrap().cancel(&id, seller).unwrap();

        assert!(offer_ids(&store).unwrap().is_empty());
        assert_eq!(offered, vec![id]);
        assert!(store.lock().unwrap().get(&id).is_some());
    }

    #[test]
    fn offer_ids_reports_a_poisoned_store_as_an_error() {
        let store = Mutex::new(TradeStore::default());
        let panic = std::panic::catch_unwind(|| {
            let _guard = store.lock().unwrap();
            panic!("simulate a panic while updating the store");
        });

        assert!(panic.is_err());
        assert!(store.is_poisoned());
        assert!(offer_ids(&store).is_err());
    }

    #[test]
    fn agents_share_existing_trades_and_recreation_preserves_changes() {
        let client = HydraClient::new(HydraConfig {
            node_url: "http://127.0.0.1:1".into(),
        })
        .unwrap();
        let seller = ParticipantId::new();
        let buyer = ParticipantId::new();
        let store = Arc::new(Mutex::new(TradeStore::default()));
        let id = store.lock().unwrap().create_trade(seller);
        let identities = crate::identity::IdentitySessions::new(
            "http://localhost:8080",
            crate::signing::SigningNetwork::Preview,
        )
        .unwrap();
        let first = HydraAgent::new(client.clone(), None, Arc::clone(&store), identities.clone());
        let second = HydraAgent::new(client.clone(), None, Arc::clone(&store), identities.clone());

        first
            .trades
            .lock()
            .unwrap()
            .accept_trade(&id, buyer)
            .unwrap();

        {
            let trades = second.trades.lock().unwrap();
            let trade = trades.get(&id).unwrap();
            assert_eq!(trade.state(), TradeState::Agreed);
            assert_eq!(trade.role_of(buyer), Some(TradeRole::Buyer));
        }
        drop(first);
        drop(second);

        let recreated = HydraAgent::new(client, None, Arc::clone(&store), identities);
        recreated
            .trades
            .lock()
            .unwrap()
            .cancel(&id, seller)
            .unwrap();
        assert_eq!(
            store.lock().unwrap().get(&id).unwrap().state(),
            TradeState::Cancelled
        );
    }
}
