use super::{IdentityError, IdentitySessions, presentation};
use crate::cardano::proof::OwnershipProof;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

impl IdentitySessions {
    pub(crate) fn router(&self) -> Router {
        Router::new()
            .route("/identity/{token}/", get(page))
            .route("/identity/{token}/request", get(request))
            .route("/identity/{token}/challenge", post(challenge))
            .route("/identity/{token}/proof", post(verify))
            .route("/identity/{token}/cancel", post(cancel))
            .route("/identity/{token}/{asset}", get(asset))
            .layer(DefaultBodyLimit::max(32 * 1024))
            .route_layer(middleware::from_fn_with_state(
                self.origin.clone(),
                crate::browser_http::boundary,
            ))
            .with_state(self.clone())
    }
}

async fn page(
    State(sessions): State<IdentitySessions>,
    Path(token): Path<String>,
) -> Result<Response, IdentityError> {
    sessions.view(&token)?;
    Ok(crate::browser_http::file(
        "text/html; charset=utf-8",
        include_bytes!("../../web/dist/identity.html"),
    ))
}

async fn asset(
    State(sessions): State<IdentitySessions>,
    Path((token, name)): Path<(String, String)>,
) -> Result<Response, IdentityError> {
    sessions.view(&token)?;
    use crate::browser_http::file;
    Ok(match name.as_str() {
        "api.js" => file("text/javascript", include_bytes!("../../web/dist/api.js")),
        "identity.js" => file(
            "text/javascript",
            include_bytes!("../../web/dist/identity.js"),
        ),
        "signer.js" => file(
            "text/javascript",
            include_bytes!("../../web/dist/signer.js"),
        ),
        "worker.js" => file(
            "text/javascript",
            include_bytes!("../../web/dist/worker.js"),
        ),
        "csl.js" => file("text/javascript", include_bytes!("../../web/dist/csl.js")),
        "csl.wasm" => file(
            "application/wasm",
            include_bytes!("../../web/dist/csl.wasm"),
        ),
        "style.css" => file("text/css", include_bytes!("../../web/dist/style.css")),
        "license.txt" => file(
            "text/plain; charset=utf-8",
            include_bytes!("../../web/dist/license.txt"),
        ),
        _ => return Err(IdentityError::Missing),
    })
}

async fn request(
    State(sessions): State<IdentitySessions>,
    Path(token): Path<String>,
) -> Result<Json<Value>, IdentityError> {
    sessions
        .view(&token)
        .map(presentation::verification)
        .map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddressRequest {
    address: String,
}

async fn challenge(
    State(sessions): State<IdentitySessions>,
    Path(token): Path<String>,
    Json(request): Json<AddressRequest>,
) -> Result<Json<Value>, IdentityError> {
    sessions
        .prepare_challenge(&token, &request.address)
        .map(presentation::challenge)
        .map(Json)
}

async fn verify(
    State(sessions): State<IdentitySessions>,
    Path(token): Path<String>,
    Json(proof): Json<OwnershipProof>,
) -> Result<Json<Value>, IdentityError> {
    sessions
        .verify(&token, &proof)
        .map(|()| Json(json!({"status": "verified"})))
}

async fn cancel(
    State(sessions): State<IdentitySessions>,
    Path(token): Path<String>,
) -> Result<Json<Value>, IdentityError> {
    sessions
        .cancel(&token)
        .map(|()| Json(json!({"status": "cancelled"})))
}

impl IntoResponse for IdentityError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::Invalid(message) => (StatusCode::BAD_REQUEST, message),
            Self::Missing => (
                StatusCode::NOT_FOUND,
                "Verification request not found".into(),
            ),
            Self::Gone => (StatusCode::GONE, "Verification request has ended".into()),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Verification is unavailable".into(),
            ),
            Self::Capacity => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Too many active sessions; try again later".into(),
            ),
        };
        (status, Json(json!({"error":message}))).into_response()
    }
}
