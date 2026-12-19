//! Shared browser transport policy; independent of identity and signing rules.
use axum::{
    Json,
    body::Body,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;

pub(crate) async fn boundary(
    State(origin): State<String>,
    request: Request,
    next: Next,
) -> Response {
    let mut response = if request.uri().query().is_some() {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"query parameters are not supported"})),
        )
            .into_response()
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

pub(crate) fn file(content_type: &'static str, bytes: &'static [u8]) -> Response {
    ([(header::CONTENT_TYPE, content_type)], Body::from(bytes)).into_response()
}

/// Both routes check their own token before serving these shared files.
pub(crate) fn shared_asset(name: &str) -> Option<Response> {
    Some(match name {
        "api.js" => file("text/javascript", include_bytes!("../web/dist/api.js")),
        "signer.js" => file("text/javascript", include_bytes!("../web/dist/signer.js")),
        "worker.js" => file("text/javascript", include_bytes!("../web/dist/worker.js")),
        "csl.js" => file("text/javascript", include_bytes!("../web/dist/csl.js")),
        "csl.wasm" => file("application/wasm", include_bytes!("../web/dist/csl.wasm")),
        "style.css" => file("text/css", include_bytes!("../web/dist/style.css")),
        "license.txt" => file(
            "text/plain; charset=utf-8",
            include_bytes!("../web/dist/license.txt"),
        ),
        _ => return None,
    })
}
