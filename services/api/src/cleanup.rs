//! Periodic cleanup of expired authentication rows.
//!
//! Sessions and device challenges carry an `expires_at` timestamp but are only
//! checked at use time; without a sweep revoked/abandoned rows accumulate.
//! Each tick deletes at most [`AUTH_CLEANUP_BATCH_LIMIT`] rows per table using
//! the existing expiry indexes so a backlog cannot hold long locks.

use std::time::Duration;

use sqlx_postgres::PgPool;
use tokio::sync::watch;

/// How often expired sessions and challenges are swept.
pub const AUTH_CLEANUP_INTERVAL_SECS: u64 = 60 * 60;

/// Maximum rows deleted per table per sweep.
pub const AUTH_CLEANUP_BATCH_LIMIT: i64 = 5_000;

/// Deletes up to `limit` expired device challenges and sessions. Returns
/// `(challenges_deleted, sessions_deleted)`. Deleting a session also cascades
/// to its challenges, so counts can include rows removed by the foreign key.
pub async fn cleanup_expired_auth(
    pool: &PgPool,
    limit: i64,
) -> Result<(u64, u64), sqlx_core::Error> {
    if limit <= 0 {
        return Ok((0, 0));
    }
    let mut transaction = pool.begin().await?;

    let challenges = sqlx_core::query::query(
        "WITH doomed AS ( \
             SELECT id FROM device_challenges \
             WHERE expires_at <= now() \
             ORDER BY expires_at \
             LIMIT $1 \
         ) \
         DELETE FROM device_challenges \
         WHERE id IN (SELECT id FROM doomed)",
    )
    .bind(limit)
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    let sessions = sqlx_core::query::query(
        "WITH doomed AS ( \
             SELECT id FROM sessions \
             WHERE expires_at <= now() \
             ORDER BY expires_at \
             LIMIT $1 \
         ) \
         DELETE FROM sessions \
         WHERE id IN (SELECT id FROM doomed)",
    )
    .bind(limit)
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    transaction.commit().await?;
    Ok((challenges, sessions))
}

/// Background sweep started by the service binary. The first pass runs at
/// startup, then once per [`AUTH_CLEANUP_INTERVAL_SECS`], and stops when the
/// shutdown signal fires.
pub async fn run(pool: PgPool, mut shutdown: watch::Receiver<bool>) {
    let mut ticker = tokio::time::interval(Duration::from_secs(AUTH_CLEANUP_INTERVAL_SECS));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        if *shutdown.borrow() {
            break;
        }
        tokio::select! {
            _ = ticker.tick() => {
                match cleanup_expired_auth(&pool, AUTH_CLEANUP_BATCH_LIMIT).await {
                    Ok((0, 0)) => {}
                    Ok((challenges, sessions)) => tracing::info!(
                        challenges,
                        sessions,
                        "deleted expired sessions and device challenges"
                    ),
                    Err(error) => tracing::warn!(%error, "expired-auth cleanup failed"),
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
