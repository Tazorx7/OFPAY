//! Response envelope and request-id propagation (`docs/API.md` §1).
//!
//! Every response is `{data|error, meta}` with `meta.request_id` and a fresh
//! `meta.server_time`. The request id is scoped to the request task so error
//! paths built by extractors can still render the envelope.

use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{SecondsFormat, Utc};
use serde::Serialize;
use uuid::Uuid;

pub const REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");

tokio::task_local! {
    static REQUEST_ID: String;
}

#[derive(Debug, Clone, Serialize)]
pub struct Meta {
    pub request_id: String,
    pub server_time: String,
}

/// Request id for the current task, or a fresh one outside a request (tests).
pub fn current_request_id() -> String {
    REQUEST_ID
        .try_with(Clone::clone)
        .unwrap_or_else(|_| Uuid::new_v4().to_string())
}

/// `meta` with the caller's request id and the server's current UTC time.
pub fn meta_now() -> Meta {
    Meta {
        request_id: current_request_id(),
        server_time: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
    }
}

#[derive(Debug, Serialize)]
pub struct Envelope<T> {
    pub data: T,
    pub meta: Meta,
}

#[derive(Debug, Serialize)]
pub struct ErrorEnvelope {
    pub error: ErrorBody,
    pub meta: Meta,
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

/// Wraps `data` in the success envelope with an explicit status.
pub fn with_status<T: Serialize>(status: StatusCode, data: T) -> Response {
    (
        status,
        Json(Envelope {
            data,
            meta: meta_now(),
        }),
    )
        .into_response()
}

pub fn ok<T: Serialize>(data: T) -> Response {
    with_status(StatusCode::OK, data)
}

pub fn created<T: Serialize>(data: T) -> Response {
    with_status(StatusCode::CREATED, data)
}

/// Installs a per-request id and mirrors it on the `x-request-id` header.
pub async fn with_request_id(mut request: Request, next: Next) -> Response {
    let request_id = request
        .headers()
        .get(&REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 128
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let header_value = HeaderValue::from_str(&request_id).expect("validated request id");
    request
        .headers_mut()
        .insert(REQUEST_ID_HEADER, header_value.clone());

    let mut response = REQUEST_ID.scope(request_id, next.run(request)).await;

    if !response.headers().contains_key(&REQUEST_ID_HEADER) {
        response
            .headers_mut()
            .insert(REQUEST_ID_HEADER, header_value);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_outside_a_request_still_has_both_fields() {
        let meta = meta_now();
        assert!(!meta.request_id.is_empty());
        assert!(meta.server_time.ends_with('Z'), "{}", meta.server_time);
    }
}
