//! `GET /blockchain/transaction/{tx_id}` (`docs/API.md` §3.7).
//!
//! Read-only chain status for a transaction the caller participates in. The
//! notary only stores the hash, so this endpoint reports the outbox state and
//! the durable chain record; it never talks to Besu on the request path.

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx_core::row::Row;

use crate::auth::AuthenticatedUser;
use crate::envelope::ok;
use crate::error::{ApiError, ErrorCode};
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct ChainStatusResponse {
    pub tx_id: String,
    pub state: String,
    /// Outbox state: `held`, `submitted`, `confirming`, `confirmed`, `failed`
    /// or `review`. `null` only if the outbox row was removed.
    pub chain_status: Option<String>,
    pub blockchain_tx_hash: Option<String>,
    pub block_number: Option<i64>,
    pub confirmed_at: Option<DateTime<Utc>>,
}

pub async fn status(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Path(tx_id): Path<String>,
) -> Result<Response, ApiError> {
    let row = sqlx_core::query::query(
        "SELECT t.tx_id, t.state, o.status AS chain_status, \
                r.blockchain_tx_hash, r.block_number, r.confirmed_at \
         FROM transactions t \
         JOIN wallets w ON w.user_id = $2 \
                       AND (w.id = t.sender_wallet_id OR w.id = t.recipient_wallet_id) \
         LEFT JOIN blockchain_outbox o ON o.tx_id = t.tx_id \
         LEFT JOIN blockchain_records r ON r.tx_id = t.tx_id \
         WHERE t.tx_id = $1",
    )
    .bind(&tx_id)
    .bind(user.user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "select chain status"))?;

    let Some(row) = row else {
        return Err(ApiError::new(ErrorCode::NotFound, "no such transaction")
            .with_details(serde_json::json!({ "tx_id": tx_id })));
    };

    Ok(ok(ChainStatusResponse {
        tx_id: row
            .try_get("tx_id")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        state: row
            .try_get("state")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        chain_status: row
            .try_get("chain_status")
            .map_err(|_| ApiError::internal("could not read the chain status"))?,
        blockchain_tx_hash: row
            .try_get("blockchain_tx_hash")
            .map_err(|_| ApiError::internal("could not read the chain record"))?,
        block_number: row
            .try_get("block_number")
            .map_err(|_| ApiError::internal("could not read the chain record"))?,
        confirmed_at: row
            .try_get("confirmed_at")
            .map_err(|_| ApiError::internal("could not read the chain record"))?,
    }))
}
