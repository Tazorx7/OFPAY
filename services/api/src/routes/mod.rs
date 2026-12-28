//! Route table. Every handler returns the `docs/API.md` envelope.

mod admins;
mod allowances;
mod auth;
mod blockchain;
mod devices;
mod health;
mod keys;
mod reviews;
mod transactions;
mod wallets;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::Query;
use axum::middleware;
use axum::routing::{get, post};
use axum::Json;
use axum::Router;

use crate::envelope::with_request_id;
use crate::error::{ApiError, ErrorCode};
use crate::state::AppState;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(health::healthz))
        .route("/auth/register", post(auth::register))
        .route("/auth/login", post(auth::login))
        .route("/devices/challenge", get(devices::challenge))
        .route("/devices", post(devices::enrol))
        .route("/devices/{device_id}/revoke", post(devices::revoke))
        .route("/devices/{device_id}/keys", post(devices::rotate_key))
        .route("/devices/keys/{key_id}", get(devices::device_key))
        .route("/allowances", post(allowances::issue))
        .route("/allowances/active", get(allowances::active))
        .route("/wallets/me", get(wallets::me))
        .route("/wallets/balance", get(wallets::balance))
        .route("/config/keys", get(keys::issuer_keys))
        .route("/transactions/sync", post(transactions::sync))
        .route("/transactions/verify", post(transactions::verify))
        .route("/transactions", get(transactions::history))
        .route("/transactions/{tx_id}", get(transactions::detail))
        .route(
            "/transactions/{tx_id}/reconciliation",
            get(transactions::reconciliation),
        )
        .route("/blockchain/transaction/{tx_id}", get(blockchain::status))
        .route(
            "/blockchain/transaction/{tx_id}/retry",
            post(blockchain::retry),
        )
        .route("/blockchain/audit", get(blockchain::audit))
        .route("/blockchain/checkpoints", get(blockchain::checkpoints))
        .route("/reviews", get(reviews::list))
        .route("/reviews/{review_id}", get(reviews::detail))
        .route("/reviews/{review_id}/decisions", post(reviews::decide))
        .route("/admins", get(admins::list).post(admins::add))
        .route("/admins/{user_id}", axum::routing::delete(admins::remove))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(middleware::from_fn(with_request_id))
        .with_state(state)
}

async fn not_found() -> ApiError {
    ApiError::new(ErrorCode::NotFound, "no such endpoint")
}

async fn method_not_allowed() -> ApiError {
    ApiError::new(
        ErrorCode::MethodNotAllowed,
        "method not allowed for this endpoint",
    )
}

/// Turns an extractor rejection into the documented `PAYLOAD_MALFORMED` error.
pub(crate) fn json_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<Json<T>, ApiError> {
    body.map_err(ApiError::from)
}

/// Sanitises query-string rejections: parser detail is logged server-side and
/// never echoed to the client.
pub(crate) fn query_params<T>(
    query: Result<Query<T>, QueryRejection>,
) -> Result<Query<T>, ApiError> {
    query.map_err(|rejection| {
        let status = rejection.status();
        let detail = rejection.body_text();
        tracing::warn!(%status, detail = %detail, "rejected query string");
        ApiError::new(ErrorCode::PayloadMalformed, "query parameters are invalid")
    })
}
