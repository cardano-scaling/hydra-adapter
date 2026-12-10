use a2a::{AgentCapabilities, AgentCard, AgentInterface, AgentSkill, TRANSPORT_PROTOCOL_HTTP_JSON};
use a2a_server::{StaticAgentCard, agent_card::agent_card_router};
use std::sync::Arc;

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

pub(crate) fn agent_card(endpoint_url: &str) -> AgentCard {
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
        skills: vec![head_skill()],
        provider: None,
        documentation_url: None,
        icon_url: None,
        security_schemes: None,
        security_requirements: None,
        signatures: None,
    }
}

pub(crate) fn discovery_router(endpoint_url: &str) -> axum::Router {
    let card = agent_card(endpoint_url);
    agent_card_router(Arc::new(StaticAgentCard::new(card)))
}
