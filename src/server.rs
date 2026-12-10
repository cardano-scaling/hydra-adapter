//! Thin HTTP routes over the Hydra query and submission client.
use crate::{
    HydraClient, QueryError, UtxoFilter,
    agent_api::{discovery_router, request_router},
};
use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

pub fn router(client: HydraClient) -> Router {
    Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route("/v1/head", get(head))
        .route("/v1/utxos", get(utxos))
        .route("/v1/protocol-parameters", get(parameters))
        .route(
            "/v1/transactions",
            post(submit).layer(DefaultBodyLimit::max(
                crate::submission::MAX_SUBMISSION_BODY_BYTES,
            )),
        )
        .route(
            "/v1/transactions/stream",
            post(submit_stream).layer(DefaultBodyLimit::max(
                crate::submission::MAX_SUBMISSION_BODY_BYTES,
            )),
        )
        .fallback(|| async {
            error_response(StatusCode::NOT_FOUND, "not_found", "route not found")
        })
        .method_not_allowed_fallback(|| async {
            error_response(
                StatusCode::METHOD_NOT_ALLOWED,
                "method_not_allowed",
                "method not allowed",
            )
        })
        .with_state(client)
        .layer(middleware::from_fn(no_cache))
}

pub fn router_with_a2a(client: HydraClient, endpoint_url: &str) -> Router {
    router(client.clone())
        .merge(discovery_router(endpoint_url))
        .merge(request_router(client))
}

async fn no_cache(request: axum::extract::Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoQuery {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filters {
    address: Option<String>,
    asset: Option<String>,
}

fn query<T>(result: Result<Query<T>, QueryRejection>) -> Result<T, QueryError> {
    result
        .map(|Query(value)| value)
        .map_err(|_| QueryError::InvalidQuery("invalid or unsupported query parameters".into()))
}

async fn head(
    State(client): State<HydraClient>,
    params: Result<Query<NoQuery>, QueryRejection>,
) -> Result<Json<crate::HeadInformation>, QueryError> {
    query(params)?;
    client.head().await.map(Json)
}

async fn utxos(
    State(client): State<HydraClient>,
    params: Result<Query<Filters>, QueryRejection>,
) -> Result<Json<crate::UtxoInformation>, QueryError> {
    let params = query(params)?;
    let filter = UtxoFilter::new(params.address.as_deref(), params.asset.as_deref())?;
    client.utxos(&filter).await.map(Json)
}

async fn parameters(
    State(client): State<HydraClient>,
    params: Result<Query<NoQuery>, QueryRejection>,
) -> Result<Json<crate::ProtocolParameters>, QueryError> {
    query(params)?;
    client.protocol_parameters().await.map(Json)
}

impl IntoResponse for QueryError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::InvalidQuery(_) | Self::InvalidTransaction(_) => StatusCode::BAD_REQUEST,
            Self::HeadNotOpen(_) => StatusCode::CONFLICT,
            Self::HeadMismatch { .. } => StatusCode::CONFLICT,
            Self::SnapshotUnavailable => StatusCode::NOT_FOUND,
            Self::Timeout => StatusCode::GATEWAY_TIMEOUT,
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::Configuration(_) => StatusCode::INTERNAL_SERVER_ERROR,
            _ => StatusCode::BAD_GATEWAY,
        };
        let mut response = json!({"error": {"code": self.code(), "message": self.to_string()}});
        match self {
            Self::HeadMismatch { expected, actual } => {
                response["error"]["expectedHeadId"] = json!(expected);
                response["error"]["actualHeadId"] = json!(actual);
            }
            Self::HeadNotOpen(state) => {
                response["error"]["actualState"] = json!(state);
            }
            Self::UpstreamStatus(status) => {
                response["error"]["upstreamStatus"] = json!(status);
            }
            _ => {}
        }
        (status, Json(response)).into_response()
    }
}

fn error_response(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(json!({"error": {"code": code, "message": message}})),
    )
        .into_response()
}

async fn submit(
    State(client): State<HydraClient>,
    params: Result<Query<NoQuery>, QueryRejection>,
    body: Result<Json<crate::SubmissionRequest>, JsonRejection>,
) -> Response {
    if let Err(error) = query(params) {
        return error.into_response();
    }
    let request = match body {
        Ok(Json(request)) => request,
        Err(error) => {
            let (status, code, message) = match error.status() {
                StatusCode::PAYLOAD_TOO_LARGE => (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "request_too_large",
                    "transaction request exceeds 1049600 bytes",
                ),
                StatusCode::UNSUPPORTED_MEDIA_TYPE => (
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "unsupported_media_type",
                    "expected application/json",
                ),
                _ => (
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "expected headId and cborHex in a JSON object",
                ),
            };
            return error_response(status, code, message);
        }
    };
    match client.submit_transaction(&request).await {
        Ok(outcome) => outcome.into_response(),
        Err(error) => error.into_response(),
    }
}

async fn submit_stream(
    State(client): State<HydraClient>,
    params: Result<Query<NoQuery>, QueryRejection>,
    body: Result<Json<crate::SubmissionRequest>, JsonRejection>,
) -> Response {
    if let Err(error) = query(params) {
        return error.into_response();
    }
    let request = match body {
        Ok(Json(request)) => request,
        Err(error) => {
            let (status, code, message) = match error.status() {
                StatusCode::PAYLOAD_TOO_LARGE => (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "request_too_large",
                    "transaction request exceeds 1049600 bytes",
                ),
                StatusCode::UNSUPPORTED_MEDIA_TYPE => (
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "unsupported_media_type",
                    "expected application/json",
                ),
                _ => (
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "expected headId and cborHex in a JSON object",
                ),
            };
            return error_response(status, code, message);
        }
    };
    let events = futures_util::stream::once(async move {
        let result = client
            .submit_transaction_and_wait(&request, Duration::from_secs(30))
            .await;
        match result {
            Ok(outcome) => outcome_event(&outcome),
            Err(error) => error_event(&error),
        }
    });

    Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response()
}

impl IntoResponse for crate::SubmissionOutcome {
    fn into_response(self) -> Response {
        use crate::{SubmissionOutcome as Outcome, SubmissionUncertainty as Reason};
        let status = match &self {
            Outcome::Confirmed { .. } => StatusCode::OK,
            Outcome::Pending { .. } => StatusCode::ACCEPTED,
            Outcome::Invalid { .. } => StatusCode::BAD_REQUEST,
            Outcome::Rejected { .. } => StatusCode::SERVICE_UNAVAILABLE,
            Outcome::Unknown {
                reason: Reason::Timeout,
                ..
            } => StatusCode::GATEWAY_TIMEOUT,
            Outcome::Unknown {
                reason: Reason::Transport,
                ..
            } => StatusCode::SERVICE_UNAVAILABLE,
            Outcome::Unknown { .. } => StatusCode::BAD_GATEWAY,
        };
        (status, Json(self)).into_response()
    }
}

fn outcome_event(outcome: &crate::SubmissionOutcome) -> Result<Event, axum::Error> {
    Event::default().event("outcome").json_data(outcome)
}

fn error_event(error: &QueryError) -> Result<Event, axum::Error> {
    Event::default()
        .event("error")
        .json_data(json!({"code": error.code(), "message": error.to_string()}))
}
