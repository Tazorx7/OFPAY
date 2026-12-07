//! Liveness endpoint; also proves the pool can reach Postgres.

use axum::extract::State;
use axum::response::Response;
use serde::Serialize;

use crate::envelope::ok;
use crate::error::ApiError;
use crate::state::AppState;

#[derive(Serialize)]
pub struct Health {
    pub status: &'static str,
    pub service: &'static str,
    pub version: &'static str,
}

pub async fn healthz(State(state): State<AppState>) -> Result<Response, ApiError> {
    sqlx_core::query_scalar::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.pool)
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "health check failed");
            ApiError::internal("database is not reachable")
        })?;

    Ok(ok(Health {
        status: "ok",
        service: "ofpay-api",
        version: env!("CARGO_PKG_VERSION"),
    }))
}
