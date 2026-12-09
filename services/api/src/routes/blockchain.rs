//! `GET /blockchain/transaction/{tx_id}` and the admin chain retry
//! (`docs/API.md` §3.7).
//!
//! Read-only chain status for a transaction the caller participates in. The
//! notary only stores the hash, so this endpoint reports the outbox state and
//! the durable chain record; it never talks to Besu on the request path.
//!
//! `POST /blockchain/transaction/{tx_id}/retry` lets an app admin re-arm a
//! transaction the worker parked in `review` after `CHAIN_RETRY_EXHAUSTED`
//! (outbox `review` → `held`, transaction `REVIEW_REQUIRED` →
//! `BLOCKCHAIN_SUBMISSION`).

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx_core::row::Row;
use uuid::Uuid;

use crate::admin::AppAdmin;
use crate::audit as chain_audit;
use crate::auth::AuthenticatedUser;
use crate::chain::BesuClient;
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

#[derive(Debug, Serialize)]
pub struct RetryResponse {
    pub tx_id: String,
    pub state: String,
    pub chain_status: String,
}

/// `POST /blockchain/transaction/{tx_id}/retry` — re-arm a transaction the
/// worker parked in `review` after `CHAIN_RETRY_EXHAUSTED`. App-admin only.
///
/// The reserve is left untouched: only the outbox/transaction state changes, so
/// settlement still runs exactly once on confirmation. Any other state is
/// `CONFLICT`; an unknown `tx_id` is `NOT_FOUND`.
pub async fn retry(
    State(state): State<AppState>,
    admin: AppAdmin,
    Path(tx_id): Path<String>,
) -> Result<Response, ApiError> {
    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ApiError::from_db(error, "begin chain retry"))?;

    let outbox = sqlx_core::query::query(
        "SELECT status, attempts FROM blockchain_outbox WHERE tx_id = $1 FOR UPDATE",
    )
    .bind(&tx_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "select outbox for retry"))?;

    let Some(outbox) = outbox else {
        return Err(ApiError::new(ErrorCode::NotFound, "no such transaction")
            .with_details(serde_json::json!({ "tx_id": tx_id })));
    };
    let outbox_status: String = outbox
        .try_get("status")
        .map_err(|_| ApiError::internal("could not read the outbox row"))?;
    let attempts: i32 = outbox
        .try_get("attempts")
        .map_err(|_| ApiError::internal("could not read the outbox row"))?;

    let row = sqlx_core::query::query("SELECT state FROM transactions WHERE tx_id = $1 FOR UPDATE")
        .bind(&tx_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "select transaction for retry"))?;
    let Some(row) = row else {
        return Err(ApiError::new(ErrorCode::NotFound, "no such transaction")
            .with_details(serde_json::json!({ "tx_id": tx_id })));
    };
    let state_name: String = row
        .try_get("state")
        .map_err(|_| ApiError::internal("could not read the transaction"))?;

    if outbox_status != "review" || state_name != "REVIEW_REQUIRED" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "transaction is not awaiting an admin chain retry",
        )
        .with_details(serde_json::json!({
            "tx_id": tx_id,
            "state": state_name,
            "chain_status": outbox_status,
        })));
    }

    sqlx_core::query::query(
        "UPDATE blockchain_outbox \
         SET status = 'held', attempts = 0, next_attempt_at = now(), \
             locked_at = NULL, updated_at = now() \
         WHERE tx_id = $1",
    )
    .bind(&tx_id)
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "re-arm outbox row"))?;

    sqlx_core::query::query(
        "UPDATE transactions SET state = 'BLOCKCHAIN_SUBMISSION', failure_code = NULL \
         WHERE tx_id = $1 AND state = 'REVIEW_REQUIRED'",
    )
    .bind(&tx_id)
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "reset transaction state"))?;

    sqlx_core::query::query(
        "INSERT INTO reconciliation_events \
         (id, tx_id, event_type, from_state, to_state, actor_user, detail) \
         VALUES ($1, $2, 'chain_retry_requested', 'REVIEW_REQUIRED', \
                 'BLOCKCHAIN_SUBMISSION', $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(&tx_id)
    .bind(admin.user_id)
    .bind(serde_json::json!({ "previous_attempts": attempts }))
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "append retry event"))?;

    transaction
        .commit()
        .await
        .map_err(|error| ApiError::from_db(error, "commit chain retry"))?;

    Ok(ok(RetryResponse {
        tx_id,
        state: "BLOCKCHAIN_SUBMISSION".to_owned(),
        chain_status: "held".to_owned(),
    }))
}

#[derive(Debug, Serialize)]
pub struct CheckpointSummary {
    pub epoch: i64,
    pub chain_id: i64,
    pub from_block: i64,
    pub to_block: i64,
    pub tx_count: i64,
    pub root: String,
    pub checkpoint_hash: String,
    pub previous_hash: Option<String>,
    pub status: String,
    pub anchor_tx_hash: Option<String>,
    pub anchor_block_number: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct CheckpointsResponse {
    pub checkpoints: Vec<CheckpointSummary>,
}

/// `GET /blockchain/checkpoints` — app-admin only. Lists the newest on-chain
/// audit checkpoints, newest first. Read-only database view; the integrity
/// proof itself is `GET /blockchain/audit`.
pub async fn checkpoints(
    State(state): State<AppState>,
    _admin: AppAdmin,
) -> Result<Response, ApiError> {
    let rows = sqlx_core::query::query(
        "SELECT epoch, chain_id, from_block, to_block, tx_count, root, \
                checkpoint_hash, previous_hash, status, anchor_tx_hash, \
                anchor_block_number, created_at, updated_at \
         FROM chain_checkpoints ORDER BY epoch DESC LIMIT 50",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "select chain checkpoints"))?;

    let mut checkpoints = Vec::with_capacity(rows.len());
    for row in &rows {
        let internal = || ApiError::internal("could not read a chain checkpoint");
        checkpoints.push(CheckpointSummary {
            epoch: row.try_get("epoch").map_err(|_| internal())?,
            chain_id: row.try_get("chain_id").map_err(|_| internal())?,
            from_block: row.try_get("from_block").map_err(|_| internal())?,
            to_block: row.try_get("to_block").map_err(|_| internal())?,
            tx_count: row.try_get("tx_count").map_err(|_| internal())?,
            root: row.try_get("root").map_err(|_| internal())?,
            checkpoint_hash: row.try_get("checkpoint_hash").map_err(|_| internal())?,
            previous_hash: row.try_get("previous_hash").map_err(|_| internal())?,
            status: row.try_get("status").map_err(|_| internal())?,
            anchor_tx_hash: row.try_get("anchor_tx_hash").map_err(|_| internal())?,
            anchor_block_number: row.try_get("anchor_block_number").map_err(|_| internal())?,
            created_at: row.try_get("created_at").map_err(|_| internal())?,
            updated_at: row.try_get("updated_at").map_err(|_| internal())?,
        });
    }

    Ok(ok(CheckpointsResponse { checkpoints }))
}

/// `GET /blockchain/audit` — app-admin only. Diffs the durable records against
/// the notary's retained `TransactionRegistered` logs and returns the findings.
///
/// This is the on-demand form of the timer that runs inside the chain worker;
/// it connects to Besu for the request, so it is admin-only and never used by
/// the payment path. Without a configured chain it is `BLOCKCHAIN_UNAVAILABLE`.
pub async fn audit(State(state): State<AppState>, _admin: AppAdmin) -> Result<Response, ApiError> {
    let chain = state.config.chain.clone().ok_or_else(|| {
        ApiError::new(
            ErrorCode::BlockchainUnavailable,
            "chain audit requires BESU_RPC_URL, OFPAY_NOTARY_ADDRESS and \
             BACKEND_SIGNER_PRIVATE_KEY",
        )
    })?;

    let client = BesuClient::connect(&chain).await.map_err(|error| {
        tracing::warn!(%error, "chain audit could not reach the notary");
        ApiError::new(
            ErrorCode::BlockchainUnavailable,
            "chain audit could not reach the notary",
        )
    })?;

    let report = chain_audit::audit(&state.pool, &client)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "chain audit failed");
            ApiError::new(ErrorCode::BlockchainUnavailable, "chain audit failed")
        })?;

    Ok(ok(report))
}
