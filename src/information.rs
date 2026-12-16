use crate::{HeadId, QueryError};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum HeadStateKind {
    Idle,
    Open,
    Closed,
    FanoutProgress,
    Finalized,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadInformation {
    pub state: HeadStateKind,
    pub head_id: Option<HeadId>,
    pub ready_to_fanout: Option<bool>,
}
#[derive(Deserialize)]
#[serde(tag = "tag", content = "contents")]
enum WireHead {
    Idle(EmptyState),
    Open(Identity),
    Closed(ClosedState),
    FanoutProgress(ClosedState),
    Finalized(Identity),
}
#[derive(Deserialize)]
struct EmptyState {}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Identity {
    head_id: HeadId,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosedState {
    head_id: HeadId,
    ready_to_fanout_sent: bool,
}
impl HeadInformation {
    pub(crate) fn decode(json: Json) -> Result<Self, QueryError> {
        if let Some(tag) = json.get("tag").and_then(Json::as_str)
            && !matches!(
                tag,
                "Idle" | "Open" | "Closed" | "FanoutProgress" | "Finalized"
            )
        {
            return Err(QueryError::UnsupportedState(tag.into()));
        }
        let wire: WireHead = serde_json::from_value(json)
            .map_err(|error| QueryError::InvalidResponse(error.to_string()))?;
        let (state, head_id, ready_to_fanout) = match wire {
            WireHead::Idle(_) => (HeadStateKind::Idle, None, None),
            WireHead::Open(s) => (HeadStateKind::Open, Some(s.head_id), None),
            WireHead::Closed(s) => (
                HeadStateKind::Closed,
                Some(s.head_id),
                Some(s.ready_to_fanout_sent),
            ),
            WireHead::FanoutProgress(s) => (
                HeadStateKind::FanoutProgress,
                Some(s.head_id),
                Some(s.ready_to_fanout_sent),
            ),
            WireHead::Finalized(s) => (HeadStateKind::Finalized, Some(s.head_id), None),
        };
        Ok(Self {
            state,
            head_id,
            ready_to_fanout,
        })
    }
}
