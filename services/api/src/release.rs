//! Allowance reserve-release job (`docs/architecture.md` §4.8).
//!
//! The backend reserves the full allowance cap at issuance. At
//! `expires_at + contest_window`, the unused part (`max_amount_minor -
//! consumed_minor`) returns to the wallet's available balance; the consumed
//! part stays reserved until settlement/chain reconciliation. Allowances under
//! review are skipped, and every release appends a reconciliation event.
//!
//! Candidates are listed without locks, then each allowance is released in its
//! own transaction that re-checks the predicate and claims the row with
//! `FOR UPDATE SKIP LOCKED`. A row is therefore never released twice, several
//! workers can run side by side, and one bad row does not roll back the rest of
//! the batch. A row that persistently fails validation is quarantined
//! (`release_failed_at`) and logged so it cannot starve later allowances.

use std::time::Duration;

use sqlx_core::row::Row;
use sqlx_postgres::PgPool;
use tokio::sync::watch;
use uuid::Uuid;

/// How often the background loop scans for expired allowances.
pub const RELEASE_INTERVAL: Duration = Duration::from_secs(30);

/// Maximum allowances released per batch.
pub const RELEASE_BATCH_LIMIT: i64 = 100;

/// Allowances in these states may have their unused reserve returned.
const RELEASABLE: &str = "('active', 'exhausted', 'expired')";

/// An open review freezes both allowances involved in the conflict, so the
/// unused reserve must stay reserved until an admin decision corrects
/// `consumed_minor`. The status column alone is not enough: reviews are keyed by
/// `tx_id`, not by allowance.
const NOT_UNDER_REVIEW: &str = "NOT EXISTS ( \
     SELECT 1 FROM reviews r \
     JOIN transactions t ON t.tx_id = r.first_tx_id \
     LEFT JOIN review_claims c ON c.review_id = r.review_id \
     WHERE r.state = 'open' \
       AND (t.allowance_id = offline_allowances.allowance_id \
            OR c.allowance_id = offline_allowances.allowance_id) \
 )";

#[derive(Debug, thiserror::Error)]
pub enum ReleaseError {
    #[error(transparent)]
    Db(#[from] sqlx_core::Error),
    #[error("wallet {wallet_id} reserved balance is below the {amount}-pesewa release")]
    ReservedUnderflow { wallet_id: Uuid, amount: i64 },
    #[error("allowance {allowance_id} has consumed more than its cap")]
    ConsumedOverCap { allowance_id: Uuid },
}

/// Releases up to `limit` expired allowances and returns how many were marked
/// `released`. Safe to call concurrently and safe to retry.
pub async fn release_expired_allowances(
    pool: &PgPool,
    contest_window_secs: i64,
    limit: i64,
) -> Result<u64, ReleaseError> {
    if limit <= 0 {
        return Ok(0);
    }

    let candidates = sqlx_core::query::query(&format!(
        "SELECT allowance_id FROM offline_allowances \
         WHERE status IN {RELEASABLE} \
           AND expires_at + $1 <= EXTRACT(EPOCH FROM now())::bigint \
           AND release_failed_at IS NULL \
           AND {NOT_UNDER_REVIEW} \
         ORDER BY expires_at \
         LIMIT $2"
    ))
    .bind(contest_window_secs)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let mut released = 0u64;
    for row in candidates {
        let allowance_id: Uuid = row.try_get("allowance_id")?;
        match release_one(pool, allowance_id, contest_window_secs).await {
            Ok(true) => released += 1,
            Ok(false) => {}
            // Invariant failures are specific to this row: isolate it so later
            // allowances are not starved. A database error is not row-specific
            // and bubbles up so the job retries instead of quarantining rows.
            Err(
                error @ (ReleaseError::ReservedUnderflow { .. }
                | ReleaseError::ConsumedOverCap { .. }),
            ) => {
                tracing::error!(
                    allowance_id = %allowance_id,
                    %error,
                    "allowance release failed; quarantining row"
                );
                quarantine_failed_row(pool, allowance_id, &error.to_string()).await;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(released)
}

/// Records a failed release row so the next scan does not select it again.
/// Best effort: if the database itself is unavailable the original error is
/// already logged and the row stays eligible for a later retry.
async fn quarantine_failed_row(pool: &PgPool, allowance_id: Uuid, message: &str) {
    let result = async {
        let mut transaction = pool.begin().await?;
        let row = sqlx_core::query::query(&format!(
            "UPDATE offline_allowances \
             SET release_failed_at = now(), release_error = $2 \
             WHERE allowance_id = $1 AND status IN {RELEASABLE} \
               AND release_failed_at IS NULL \
             RETURNING status, max_amount_minor, consumed_minor"
        ))
        .bind(allowance_id)
        .bind(message)
        .fetch_optional(&mut *transaction)
        .await?;

        if let Some(row) = row {
            let status: String = row.try_get("status")?;
            let max_amount_minor: i64 = row.try_get("max_amount_minor")?;
            let consumed_minor: i64 = row.try_get("consumed_minor")?;
            sqlx_core::query::query(
                "INSERT INTO reconciliation_events \
                 (id, tx_id, event_type, from_state, to_state, actor_user, detail) \
                 VALUES ($1, NULL, 'allowance_release_failed', $2, $2, NULL, $3)",
            )
            .bind(Uuid::new_v4())
            .bind(&status)
            .bind(serde_json::json!({
                "allowance_id": allowance_id,
                "max_amount_minor": max_amount_minor,
                "consumed_minor": consumed_minor,
                "error": message,
            }))
            .execute(&mut *transaction)
            .await?;
        }

        transaction.commit().await
    }
    .await;

    if let Err(error) = result {
        tracing::error!(
            allowance_id = %allowance_id,
            %error,
            "could not quarantine failed allowance release row"
        );
    }
}

/// Releases a single allowance inside its own transaction. Returns `false` when
/// another worker already released it or it is no longer due.
async fn release_one(
    pool: &PgPool,
    allowance_id: Uuid,
    contest_window_secs: i64,
) -> Result<bool, ReleaseError> {
    let mut transaction = pool.begin().await?;

    let row = sqlx_core::query::query(&format!(
        "SELECT wallet_id, max_amount_minor, consumed_minor, status \
         FROM offline_allowances \
         WHERE allowance_id = $1 AND status IN {RELEASABLE} \
           AND expires_at + $2 <= EXTRACT(EPOCH FROM now())::bigint \
           AND release_failed_at IS NULL \
           AND {NOT_UNDER_REVIEW} \
         FOR UPDATE SKIP LOCKED"
    ))
    .bind(allowance_id)
    .bind(contest_window_secs)
    .fetch_optional(&mut *transaction)
    .await?;

    let Some(row) = row else {
        transaction.rollback().await?;
        return Ok(false);
    };

    let wallet_id: Uuid = row.try_get("wallet_id")?;
    let max_amount_minor: i64 = row.try_get("max_amount_minor")?;
    let consumed_minor: i64 = row.try_get("consumed_minor")?;
    let prior_status: String = row.try_get("status")?;

    let unused = max_amount_minor
        .checked_sub(consumed_minor)
        .ok_or(ReleaseError::ConsumedOverCap { allowance_id })?;

    if unused > 0 {
        let updated = sqlx_core::query::query(
            "UPDATE wallets \
             SET available_minor = available_minor + $2, \
                 reserved_minor = reserved_minor - $2, \
                 version = version + 1 \
             WHERE id = $1 AND reserved_minor >= $2",
        )
        .bind(wallet_id)
        .bind(unused)
        .execute(&mut *transaction)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(ReleaseError::ReservedUnderflow {
                wallet_id,
                amount: unused,
            });
        }
    }

    sqlx_core::query::query(
        "UPDATE offline_allowances \
         SET status = 'released', released_at = now() \
         WHERE allowance_id = $1",
    )
    .bind(allowance_id)
    .execute(&mut *transaction)
    .await?;

    sqlx_core::query::query(
        "INSERT INTO reconciliation_events \
         (id, tx_id, event_type, from_state, to_state, actor_user, detail) \
         VALUES ($1, NULL, 'allowance_released', $2, 'released', NULL, $3)",
    )
    .bind(Uuid::new_v4())
    .bind(&prior_status)
    .bind(serde_json::json!({
        "allowance_id": allowance_id,
        "released_minor": unused,
        "consumed_minor": consumed_minor,
    }))
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(true)
}

/// Background loop used by the service binary. The first tick runs immediately
/// so a restart catches up without waiting for a full interval.
pub async fn run(pool: PgPool, contest_window_secs: i64, mut shutdown: watch::Receiver<bool>) {
    let mut ticker = tokio::time::interval(RELEASE_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        if *shutdown.borrow() {
            break;
        }
        tokio::select! {
            _ = ticker.tick() => {
                match release_expired_allowances(&pool, contest_window_secs, RELEASE_BATCH_LIMIT).await {
                    Ok(0) => {}
                    Ok(released) => tracing::info!(released, "released expired allowance reserves"),
                    Err(error) => tracing::error!(%error, "allowance release job failed"),
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }
}
