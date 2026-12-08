//! Thin HTTP routes over the stateless Hydra query client.
use crate::{HydraClient, QueryError, UtxoFilter};
use axum::{
    Json, Router,
    extract::{Query, State, rejection::QueryRejection},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::json;

pub fn router(client: HydraClient) -> Router {
    Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route("/v1/head", get(head))
        .route("/v1/utxos", get(utxos))
        .route("/v1/protocol-parameters", get(parameters))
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
            Self::InvalidQuery(_) => StatusCode::BAD_REQUEST,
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
