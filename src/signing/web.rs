use super::{
    SigningSession,
    model::SigningError,
    response::{SigningRequest, SigningStatus},
};
use crate::{
    HydraClient,
    browser_http::{boundary, file},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::json;

#[derive(Clone)]
struct WebState {
    session: SigningSession,
    client: HydraClient,
}

pub(super) fn router(session: SigningSession, client: HydraClient) -> Router {
    let origin = session.endpoint.origin().to_owned();
    Router::new()
        .route("/signing/{token}/", get(page))
        .route("/signing/{token}/request", get(request).post(accept))
        .route("/signing/{token}/cancel", post(cancel))
        .route("/signing/{token}/{asset}", get(asset))
        .layer(DefaultBodyLimit::max(
            crate::cardano::transaction::MAX_TX_BYTES * 2 + 1024,
        ))
        .route_layer(middleware::from_fn_with_state(origin, boundary))
        .with_state(WebState { session, client })
}

async fn page(
    State(state): State<WebState>,
    Path(token): Path<String>,
) -> Result<Response, SigningError> {
    state.session.view(&token)?;
    Ok(file(
        "text/html; charset=utf-8",
        include_bytes!("../../web/dist/index.html"),
    ))
}

async fn asset(
    State(state): State<WebState>,
    Path((token, asset)): Path<(String, String)>,
) -> Result<Response, SigningError> {
    state.session.view(&token)?;
    match asset.as_str() {
        "license.txt" => Ok(file(
            "text/plain; charset=utf-8",
            include_bytes!("../../web/dist/license.txt"),
        )),
        "app.js" => Ok(file(
            "text/javascript",
            include_bytes!("../../web/dist/app.js"),
        )),
        "api.js" => Ok(file(
            "text/javascript",
            include_bytes!("../../web/dist/api.js"),
        )),
        "signer.js" => Ok(file(
            "text/javascript",
            include_bytes!("../../web/dist/signer.js"),
        )),
        "worker.js" => Ok(file(
            "text/javascript",
            include_bytes!("../../web/dist/worker.js"),
        )),
        "csl.js" => Ok(file(
            "text/javascript",
            include_bytes!("../../web/dist/csl.js"),
        )),
        "csl.wasm" => Ok(file(
            "application/wasm",
            include_bytes!("../../web/dist/csl.wasm"),
        )),
        "style.css" => Ok(file("text/css", include_bytes!("../../web/dist/style.css"))),
        _ => Err(SigningError::Missing),
    }
}

async fn request(
    State(state): State<WebState>,
    Path(token): Path<String>,
) -> Result<Json<SigningRequest>, SigningError> {
    state.session.view(&token).map(Json)
}

async fn cancel(
    State(state): State<WebState>,
    Path(token): Path<String>,
) -> Result<Json<SigningStatus>, SigningError> {
    state.session.cancel(&token).map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Signed {
    cbor_hex: String,
}

async fn accept(
    State(state): State<WebState>,
    Path(token): Path<String>,
    Json(signed): Json<Signed>,
) -> Result<impl IntoResponse, SigningError> {
    state
        .session
        .accept_and_submit(&token, &signed.cbor_hex, state.client)
        .await?;
    Ok((StatusCode::ACCEPTED, Json(json!({"accepted":true}))))
}

impl IntoResponse for SigningError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::Missing => (
                StatusCode::NOT_FOUND,
                "signing request not found".to_owned(),
            ),
            Self::Gone => (
                StatusCode::GONE,
                "signing request is no longer active".to_owned(),
            ),
            Self::Invalid(message) => (StatusCode::BAD_REQUEST, message),
        };
        (status, Json(json!({"error":message}))).into_response()
    }
}
