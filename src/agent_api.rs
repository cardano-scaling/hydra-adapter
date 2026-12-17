mod presentation;

use crate::{
    HydraClient,
    application::{Application, ApplicationError},
    identity::{IdentityError, IdentitySessions},
    trade_store::TradeStore,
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
use std::sync::{Arc, Mutex};

struct HydraAgent {
    application: Application,
}

impl HydraAgent {
    fn new(
        client: HydraClient,
        signing: Option<crate::signing::SigningSession>,
        trade_store: Arc<Mutex<TradeStore>>,
        identities: IdentitySessions,
    ) -> Self {
        Self {
            application: Application::new(client, signing, trade_store, identities),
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
        let application = self.application.clone();
        futures_util::stream::once(async move {
            let message = ctx
                .message
                .ok_or_else(|| A2AError::invalid_params("Message is required"))?;
            let request = decode_request(&message)?;
            let data = match request {
                AgentRequest::SigningStatus {} => {
                    serde_json::to_value(application.signing_status().map_err(application_error)?)
                        .map_err(|error| A2AError::internal(error.to_string()))?
                }
                AgentRequest::HeadState {} => serde_json::to_value(
                    application
                        .head()
                        .await
                        .map_err(|error| A2AError::internal(error.to_string()))?,
                )
                .map_err(|error| A2AError::internal(error.to_string()))?,
                AgentRequest::Menu {
                    input,
                    session_token,
                } => serde_json::to_value(presentation::menu(
                    &application
                        .menu(&ctx.context_id, session_token.as_deref(), input.as_deref())
                        .await
                        .map_err(application_error)?,
                ))
                .map_err(|error| A2AError::internal(error.to_string()))?,
            };
            let mut reply = a2a::Message::new(a2a::Role::Agent, vec![a2a::Part::data(data)]);
            reply.context_id = Some(ctx.context_id);
            Ok(StreamResponse::Message(reply))
        })
        .boxed()
    }

    fn cancel(&self, ctx: ExecutorContext) -> BoxStream<'static, Result<StreamResponse, A2AError>> {
        let error = A2AError::task_not_cancelable(&ctx.task_id);
        futures_util::stream::once(async move { Err(error) }).boxed()
    }
}

fn application_error(error: ApplicationError) -> A2AError {
    match error {
        ApplicationError::Identity(IdentityError::Invalid(message)) => {
            A2AError::invalid_params(message)
        }
        ApplicationError::Identity(_) => A2AError::internal("Identity sessions are unavailable"),
        ApplicationError::StoreUnavailable => A2AError::internal("Failed to lock trade store"),
        ApplicationError::SigningNotConfigured => {
            A2AError::invalid_params("No signing request is configured")
        }
    }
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
pub(crate) fn menu_session_for_test(session: &crate::identity::MenuSession) -> serde_json::Value {
    serde_json::to_value(presentation::menu_session(session)).expect("serialize menu session")
}
