use crate::HydraClient;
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
use std::sync::Arc;

struct HydraAgent {
    client: HydraClient,
    signing: Option<crate::signing::SigningSession>,
}

impl HydraAgent {
    fn new(client: HydraClient, signing: Option<crate::signing::SigningSession>) -> Self {
        Self { client, signing }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Operation {
    HeadState,
    SigningStatus,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentRequest {
    operation: Operation,
}

impl AgentExecutor for HydraAgent {
    fn execute(
        &self,
        ctx: ExecutorContext,
    ) -> BoxStream<'static, Result<StreamResponse, A2AError>> {
        let client = self.client.clone();
        let signing = self.signing.clone();
        futures_util::stream::once(async move {
            let message = match ctx.message {
                Some(message) => message,
                None => return Err(A2AError::invalid_params("Message is required")),
            };
            let request = decode_request(&message)?;
            match request.operation {
                Operation::SigningStatus => {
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
                Operation::HeadState => {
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
            }
        })
        .boxed()
    }

    fn cancel(&self, ctx: ExecutorContext) -> BoxStream<'static, Result<StreamResponse, A2AError>> {
        let error = A2AError::task_not_cancelable(&ctx.task_id);
        futures_util::stream::once(async move { Err(error) }).boxed()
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

pub(crate) fn agent_card(endpoint_url: &str, signing: bool) -> AgentCard {
    let mut skills = vec![head_skill()];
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
) -> axum::Router {
    let executor = HydraAgent::new(client, signing);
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
