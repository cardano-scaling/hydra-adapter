use super::{SigningSession, WebError};
use crate::HydraClient;
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone)]
struct WebState {
    session: SigningSession,
    client: HydraClient,
}

pub(super) fn router(session: SigningSession, client: HydraClient) -> Router {
    let origin = session
        .0
        .lock()
        .expect("signing session lock")
        .origin
        .clone();
    Router::new()
        .route("/signing/{token}/", get(page))
        .route("/signing/{token}/request", get(request).post(accept))
        .route("/signing/{token}/cancel", post(cancel))
        .route("/signing/{token}/{asset}", get(asset))
        .layer(DefaultBodyLimit::max(
            super::transaction::MAX_TX_BYTES * 2 + 1024,
        ))
        .route_layer(middleware::from_fn_with_state(origin, boundary))
        .with_state(WebState { session, client })
}

pub(crate) async fn boundary(
    State(origin): State<String>,
    request: Request,
    next: Next,
) -> Response {
    let mut response = if request.uri().query().is_some() {
        WebError::Invalid("query parameters are not supported".into()).into_response()
    } else if request.method() == Method::POST
        && request
            .headers()
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
            != Some(origin.as_str())
    {
        (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"origin does not match service"})),
        )
            .into_response()
    } else {
        next.run(request).await
    };
    for (key, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; worker-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
    ] {
        response
            .headers_mut()
            .insert(key, HeaderValue::from_static(value));
    }
    response
}

async fn page(
    State(state): State<WebState>,
    Path(token): Path<String>,
) -> Result<Response, WebError> {
    state.session.view(&token)?;
    Ok(file(
        "text/html; charset=utf-8",
        include_bytes!("../../web/dist/index.html"),
    ))
}

async fn asset(
    State(state): State<WebState>,
    Path((token, asset)): Path<(String, String)>,
) -> Result<Response, WebError> {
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
        _ => Err(WebError::Missing),
    }
}

pub(crate) fn file(content_type: &'static str, bytes: &'static [u8]) -> Response {
    ([(header::CONTENT_TYPE, content_type)], Body::from(bytes)).into_response()
}

async fn request(
    State(state): State<WebState>,
    Path(token): Path<String>,
) -> Result<Json<Value>, WebError> {
    state.session.view(&token).map(Json)
}

async fn cancel(
    State(state): State<WebState>,
    Path(token): Path<String>,
) -> Result<Json<Value>, WebError> {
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
) -> Result<impl IntoResponse, WebError> {
    if let Some((cbor, target)) = state.session.accept(&token, &signed.cbor_hex)? {
        // Submission outlives the browser connection. A retry cannot start it twice.
        tokio::spawn(state.session.submit(state.client, cbor, target));
    }
    Ok((StatusCode::ACCEPTED, Json(json!({"accepted":true}))))
}

impl IntoResponse for WebError {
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
