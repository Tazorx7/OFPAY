//! `GET /wallets/me`, `GET /wallets/balance`.

use axum::extract::State;
use axum::response::Response;
use serde::Serialize;
use sqlx_core::row::Row;
use uuid::Uuid;

use crate::auth::AuthenticatedUser;
use crate::envelope::{meta_now, ok};
use crate::error::{ApiError, ErrorCode};
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct WalletResponse {
    pub wallet_id: Uuid,
    pub available_minor: i64,
    pub reserved_minor: i64,
    pub version: i64,
}

/// `GET /wallets/balance` — the same figures minus the wallet id, plus the
/// server time the snapshot was taken (`docs/API.md` §3).
#[derive(Debug, Serialize)]
pub struct BalanceResponse {
    pub available_minor: i64,
    pub reserved_minor: i64,
    pub as_of: String,
}

pub async fn me(
    State(state): State<AppState>,
    user: AuthenticatedUser,
) -> Result<Response, ApiError> {
    let wallet = sqlx_core::query::query(
        "SELECT id, available_minor, reserved_minor, version FROM wallets WHERE user_id = $1",
    )
    .bind(user.user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "select wallet"))?;

    let Some(wallet) = wallet else {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            "no wallet is linked to this account",
        ));
    };

    Ok(ok(WalletResponse {
        wallet_id: wallet
            .try_get("id")
            .map_err(|_| ApiError::internal("could not read the wallet"))?,
        available_minor: wallet
            .try_get("available_minor")
            .map_err(|_| ApiError::internal("could not read the wallet"))?,
        reserved_minor: wallet
            .try_get("reserved_minor")
            .map_err(|_| ApiError::internal("could not read the wallet"))?,
        version: wallet
            .try_get("version")
            .map_err(|_| ApiError::internal("could not read the wallet"))?,
    }))
}

pub async fn balance(
    State(state): State<AppState>,
    user: AuthenticatedUser,
) -> Result<Response, ApiError> {
    let wallet = sqlx_core::query::query(
        "SELECT available_minor, reserved_minor FROM wallets WHERE user_id = $1",
    )
    .bind(user.user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "select wallet balance"))?;

    let Some(wallet) = wallet else {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            "no wallet is linked to this account",
        ));
    };

    Ok(ok(BalanceResponse {
        available_minor: wallet
            .try_get("available_minor")
            .map_err(|_| ApiError::internal("could not read the wallet"))?,
        reserved_minor: wallet
            .try_get("reserved_minor")
            .map_err(|_| ApiError::internal("could not read the wallet"))?,
        as_of: meta_now().server_time,
    }))
}
