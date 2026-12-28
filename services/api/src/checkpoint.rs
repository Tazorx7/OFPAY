//! Periodic on-chain audit checkpoints (`docs/architecture.md` §4.7).
//!
//! The DB↔chain audit ([`crate::audit`]) notices divergence while both sides
//! are still writable by the operator. A checkpoint closes that gap: the worker
//! commits the exact reconciled `tx_id` set to a root, hashes a canonical
//! [`Checkpoint`] payload and anchors that hash on the notary. A later rewrite
//! of the database (or of an old chain row) no longer reproduces the anchored
//! hash, and successive anchors form a hash chain through `previous_hash`.
//!
//! One checkpoint is in flight at a time. The worker resolves a submitted
//! anchor, retries an epoch whose transaction never got a hash, and only creates
//! a new epoch when the confirmed set's root changed. Epochs are taken strictly
//! above both the database and the chain, so a crash between the node accepting
//! an anchor and the row update is recovered from `checkpointAt`.

use payment_engine::{checkpoint_hash, checkpoint_root, Checkpoint, CHECKPOINT_VERSION};
use sqlx_core::row::Row;
use sqlx_postgres::{PgPool, PgRow};

use crate::chain::{AnchorOutcome, ChainClient, ChainError};

/// Arbitrary advisory-lock key; a single checkpoint worker runs at a time even
/// when several service replicas share one database. The lock is released when
/// the connection closes, including on a crash.
pub const CHECKPOINT_LOCK_KEY: i64 = 0x4f46_5041_595f_4348;

/// Column list shared by the worker and the audit.
pub const COLUMNS: &str = "epoch, chain_id, from_block, to_block, tx_count, root, \
     checkpoint_hash, previous_hash, registrations, status, anchor_tx_hash, \
     anchor_block_number";

/// One `chain_checkpoints` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointRow {
    pub epoch: i64,
    pub chain_id: i64,
    pub from_block: i64,
    pub to_block: i64,
    pub tx_count: i64,
    pub root: String,
    pub checkpoint_hash: String,
    pub previous_hash: Option<String>,
    pub registrations: Vec<String>,
    pub status: String,
    pub anchor_tx_hash: Option<String>,
    pub anchor_block_number: Option<i64>,
}

impl CheckpointRow {
    pub fn from_row(row: &PgRow) -> Result<Self, ChainError> {
        Ok(Self {
            epoch: row.try_get("epoch")?,
            chain_id: row.try_get("chain_id")?,
            from_block: row.try_get("from_block")?,
            to_block: row.try_get("to_block")?,
            tx_count: row.try_get("tx_count")?,
            root: row.try_get("root")?,
            checkpoint_hash: row.try_get("checkpoint_hash")?,
            previous_hash: row.try_get("previous_hash")?,
            registrations: row.try_get("registrations")?,
            status: row.try_get("status")?,
            anchor_tx_hash: row.try_get("anchor_tx_hash")?,
            anchor_block_number: row.try_get("anchor_block_number")?,
        })
    }

    /// Rebuilds the engine payload this row committed to. Every field that the
    /// hash covers comes from the row, so a tampered row cannot produce the
    /// stored hash.
    pub fn payload(&self) -> Result<Checkpoint, ChainError> {
        Ok(Checkpoint {
            schema_version: CHECKPOINT_VERSION,
            chain_id: to_u64(self.chain_id, self.epoch, "chain_id")?,
            epoch: to_u64(self.epoch, self.epoch, "epoch")?,
            from_block: to_u64(self.from_block, self.epoch, "from_block")?,
            to_block: to_u64(self.to_block, self.epoch, "to_block")?,
            tx_count: to_u64(self.tx_count, self.epoch, "tx_count")?,
            root: self.root.clone(),
            previous: self.previous_hash.clone(),
        })
    }

    /// Recomputes the root and hash a row claims. The audit compares both with
    /// the stored values; the worker uses the hash it just built.
    pub fn recompute(&self) -> Result<(String, String), ChainError> {
        let root = checkpoint_root(&self.registrations).map_err(|error| {
            ChainError::Config(format!(
                "checkpoint {} has invalid registrations: {error:?}",
                self.epoch
            ))
        })?;
        let hash = checkpoint_hash(&self.payload()?).map_err(|error| {
            ChainError::Config(format!(
                "checkpoint {} cannot be hashed: {error:?}",
                self.epoch
            ))
        })?;
        Ok((root, hash))
    }
}

fn to_u64(value: i64, epoch: i64, field: &str) -> Result<u64, ChainError> {
    u64::try_from(value).map_err(|_| {
        ChainError::Config(format!(
            "checkpoint {epoch} has a negative {field} ({value})"
        ))
    })
}

/// Anchors one checkpoint if needed and resolves any in-flight anchor.
/// Returns the number of state transitions (created/anchored/superseded) so the
/// caller can log when something happened.
pub async fn run_once<C: ChainClient>(pool: &PgPool, client: &C) -> Result<u64, ChainError> {
    // Hold a dedicated connection so the session advisory lock cannot be
    // released by a different pooled connection.
    let mut lock = pool.acquire().await?;
    let locked: bool = sqlx_core::query::query("SELECT pg_try_advisory_lock($1)")
        .bind(CHECKPOINT_LOCK_KEY)
        .fetch_one(&mut *lock)
        .await?
        .try_get(0)?;
    if !locked {
        return Ok(0);
    }

    let result = run_locked(pool, client).await;

    let _ = sqlx_core::query::query("SELECT pg_advisory_unlock($1)")
        .bind(CHECKPOINT_LOCK_KEY)
        .execute(&mut *lock)
        .await;
    result
}

async fn run_locked<C: ChainClient>(pool: &PgPool, client: &C) -> Result<u64, ChainError> {
    let mut changed = 0u64;

    // Finish anchors that were already sent before considering a new epoch.
    for row in unresolved(pool).await? {
        if resolve(pool, client, &row).await? {
            changed += 1;
        }
    }

    let latest = latest(pool).await?;

    // Compute the confirmed set and its root up front: it both decides whether a
    // new epoch is needed and becomes the new checkpoint's payload.
    let (registrations, to_block) = confirmed_set(pool).await?;
    let root = checkpoint_root(&registrations)
        .map_err(|error| ChainError::Config(format!("cannot root the confirmed set: {error:?}")))?;

    if let Some(row) = &latest {
        match row.status.as_str() {
            // One anchor is in flight at a time; wait for it to mine.
            "pending" | "submitted" => return Ok(changed),
            // A failed row without a hash was retried above. It either became
            // submitted (so the next pass waits) or failed again; retrying the
            // same snapshot is always preferable to skipping it.
            "failed" if row.anchor_tx_hash.is_none() => return Ok(changed),
            // A mined revert is terminal for this epoch. Keep the failed row for
            // the audit, but do not wedge the worker: fall through and open the
            // next epoch with the current confirmed set.
            "failed" => {
                tracing::warn!(
                    epoch = row.epoch,
                    anchor_tx_hash = row.anchor_tx_hash.as_deref(),
                    "checkpoint anchor failed terminally; opening a new epoch"
                );
            }
            // The committed set did not change, so there is nothing new to
            // anchor. A changed root, a superseded/old row, or no row all fall
            // through to creating the next epoch.
            "anchored" if row.root == root => return Ok(changed),
            _ => {}
        }
    }

    // A fresh epoch must be above anything the notary has already seen, even if
    // the database lost the row that submitted it.
    let on_chain_last = match client.last_anchored_epoch().await {
        Ok(epoch) => epoch,
        Err(error @ (ChainError::Config(_) | ChainError::Signing(_))) => return Err(error),
        Err(error) => {
            tracing::warn!(%error, "checkpoint worker could not read the on-chain epoch");
            return Ok(changed);
        }
    };
    let epoch = latest
        .as_ref()
        .map(|row| row.epoch)
        .unwrap_or(0)
        .max(i64::try_from(on_chain_last).unwrap_or(i64::MAX))
        .saturating_add(1);

    let previous = last_anchored_hash(pool).await?;
    let row = CheckpointRow {
        epoch,
        chain_id: i64::try_from(client.chain_id()).unwrap_or(i64::MAX),
        from_block: 0,
        to_block: i64::try_from(to_block).unwrap_or(i64::MAX),
        tx_count: i64::try_from(registrations.len()).unwrap_or(i64::MAX),
        root,
        checkpoint_hash: String::new(),
        previous_hash: previous,
        registrations,
        status: "pending".to_owned(),
        anchor_tx_hash: None,
        anchor_block_number: None,
    };
    let (_, hash) = row.recompute()?;
    let row = CheckpointRow {
        checkpoint_hash: hash,
        ..row
    };

    insert_pending(pool, &row).await?;
    changed += 1;
    // Count the new epoch once even though submitting it is a second
    // transition; callers log "checkpoints touched".
    let _ = resolve(pool, client, &row).await?;
    Ok(changed)
}

/// Most recent checkpoint row, whatever its status.
async fn latest(pool: &PgPool) -> Result<Option<CheckpointRow>, ChainError> {
    let sql = format!("SELECT {COLUMNS} FROM chain_checkpoints ORDER BY epoch DESC LIMIT 1");
    let row = sqlx_core::query::query(&sql).fetch_optional(pool).await?;
    row.as_ref().map(CheckpointRow::from_row).transpose()
}

async fn unresolved(pool: &PgPool) -> Result<Vec<CheckpointRow>, ChainError> {
    let sql = format!(
        "SELECT {COLUMNS} FROM chain_checkpoints \
         WHERE status IN ('pending', 'submitted') \
            OR (status = 'failed' AND anchor_tx_hash IS NULL) \
         ORDER BY epoch"
    );
    sqlx_core::query::query(&sql)
        .fetch_all(pool)
        .await?
        .iter()
        .map(CheckpointRow::from_row)
        .collect()
}

async fn last_anchored_hash(pool: &PgPool) -> Result<Option<String>, ChainError> {
    let row = sqlx_core::query::query(
        "SELECT checkpoint_hash FROM chain_checkpoints \
         WHERE status = 'anchored' ORDER BY epoch DESC LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| row.get("checkpoint_hash")))
}

/// Every transaction that is settled on both sides. This is the set the
/// checkpoint commits to; it is deliberately the same definition the DB→chain
/// audit uses for `reconciled`.
async fn confirmed_set(pool: &PgPool) -> Result<(Vec<String>, u64), ChainError> {
    let rows = sqlx_core::query::query(
        "SELECT t.tx_id, r.block_number \
         FROM transactions t \
         JOIN blockchain_records r ON r.tx_id = t.tx_id \
         WHERE t.state = 'RECONCILED' AND r.status = 'confirmed' \
         ORDER BY t.tx_id",
    )
    .fetch_all(pool)
    .await?;

    let mut registrations = Vec::with_capacity(rows.len());
    let mut to_block = 0u64;
    for row in &rows {
        registrations.push(row.try_get::<String, _>("tx_id")?);
        if let Some(block) = row.try_get::<Option<i64>, _>("block_number")? {
            if block >= 0 {
                to_block = to_block.max(block as u64);
            }
        }
    }
    Ok((registrations, to_block))
}

async fn insert_pending(pool: &PgPool, row: &CheckpointRow) -> Result<(), ChainError> {
    sqlx_core::query::query(
        "INSERT INTO chain_checkpoints \
         (epoch, chain_id, from_block, to_block, tx_count, root, checkpoint_hash, \
          previous_hash, registrations, status) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'pending')",
    )
    .bind(row.epoch)
    .bind(row.chain_id)
    .bind(row.from_block)
    .bind(row.to_block)
    .bind(row.tx_count)
    .bind(&row.root)
    .bind(&row.checkpoint_hash)
    .bind(&row.previous_hash)
    .bind(&row.registrations)
    .execute(pool)
    .await?;
    Ok(())
}

async fn resolve<C: ChainClient>(
    pool: &PgPool,
    client: &C,
    row: &CheckpointRow,
) -> Result<bool, ChainError> {
    match row.status.as_str() {
        "submitted" => resolve_submitted(pool, client, row).await,
        "pending" | "failed" => resolve_unsubmitted(pool, client, row).await,
        _ => Ok(false),
    }
}

/// Confirms a submitted anchor from its receipt and the on-chain checkpoint.
async fn resolve_submitted<C: ChainClient>(
    pool: &PgPool,
    client: &C,
    row: &CheckpointRow,
) -> Result<bool, ChainError> {
    let Some(hash) = row.anchor_tx_hash.as_deref() else {
        return resolve_unsubmitted(pool, client, row).await;
    };
    let receipt = match client.receipt(hash).await {
        Ok(receipt) => receipt,
        Err(error) => {
            tracing::warn!(epoch = row.epoch, %error, "checkpoint receipt poll failed");
            return Ok(false);
        }
    };
    let Some(receipt) = receipt else {
        return Ok(false);
    };

    let epoch = row.epoch as u64;
    let on_chain = match client.checkpoint_at(epoch).await {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(epoch = row.epoch, %error, "checkpoint readback failed");
            return Ok(false);
        }
    };
    match on_chain {
        Some(value) if value.eq_ignore_ascii_case(&row.checkpoint_hash) => {
            mark_anchored(pool, row, Some(receipt.block_number)).await?;
            Ok(true)
        }
        Some(value) => {
            mark_failed(
                pool,
                row,
                &format!(
                    "chain anchored epoch {epoch} to {value}, expected {}",
                    row.checkpoint_hash
                ),
            )
            .await?;
            Ok(true)
        }
        None if receipt.success => {
            tracing::warn!(
                epoch = row.epoch,
                "anchor transaction succeeded but the notary has no checkpoint yet"
            );
            Ok(false)
        }
        None => {
            mark_failed(
                pool,
                row,
                &format!(
                    "anchor transaction {} reverted in block {}",
                    receipt.transaction_hash, receipt.block_number
                ),
            )
            .await?;
            Ok(true)
        }
    }
}

/// Recovers an epoch that may or may not have reached the chain, then submits it.
async fn resolve_unsubmitted<C: ChainClient>(
    pool: &PgPool,
    client: &C,
    row: &CheckpointRow,
) -> Result<bool, ChainError> {
    let epoch = row.epoch as u64;

    // A crash between the node accepting the anchor and the row update leaves
    // the row pending; the chain already has it.
    match client.checkpoint_at(epoch).await {
        Ok(Some(value)) if value.eq_ignore_ascii_case(&row.checkpoint_hash) => {
            mark_anchored(pool, row, None).await?;
            return Ok(true);
        }
        Ok(Some(value)) => {
            // Another snapshot already owns this epoch, so ours can never be
            // anchored. Keep the row for the audit instead of deleting evidence.
            mark_superseded(
                pool,
                row,
                &format!(
                    "epoch {epoch} already holds {value}, not {}",
                    row.checkpoint_hash
                ),
            )
            .await?;
            return Ok(true);
        }
        Ok(None) => {}
        Err(error @ (ChainError::Config(_) | ChainError::Signing(_))) => return Err(error),
        Err(error) => {
            tracing::warn!(epoch = row.epoch, %error, "checkpoint readback failed");
            return Ok(false);
        }
    }

    match client.anchor_checkpoint(epoch, &row.checkpoint_hash).await {
        Ok(AnchorOutcome::Submitted { hash }) => {
            mark_submitted(pool, row, &hash).await?;
            Ok(true)
        }
        Ok(AnchorOutcome::AlreadyAnchored) => {
            mark_anchored(pool, row, None).await?;
            Ok(true)
        }
        Err(error @ (ChainError::Config(_) | ChainError::Signing(_))) => Err(error),
        Err(error) => {
            // Transport/RPC failures are retried on the next tick; the row keeps
            // no transaction hash so `unresolved` picks it up again.
            mark_failed(pool, row, &error.to_string()).await?;
            Ok(true)
        }
    }
}

async fn mark_submitted(pool: &PgPool, row: &CheckpointRow, hash: &str) -> Result<(), ChainError> {
    sqlx_core::query::query(
        "UPDATE chain_checkpoints \
         SET status = 'submitted', anchor_tx_hash = $2, last_error = NULL, \
             updated_at = now() \
         WHERE epoch = $1",
    )
    .bind(row.epoch)
    .bind(hash)
    .execute(pool)
    .await?;
    Ok(())
}

async fn mark_anchored(
    pool: &PgPool,
    row: &CheckpointRow,
    block_number: Option<u64>,
) -> Result<(), ChainError> {
    sqlx_core::query::query(
        "UPDATE chain_checkpoints \
         SET status = 'anchored', anchor_block_number = $2, last_error = NULL, \
             updated_at = now() \
         WHERE epoch = $1",
    )
    .bind(row.epoch)
    .bind(block_number.and_then(|block| i64::try_from(block).ok()))
    .execute(pool)
    .await?;
    Ok(())
}

async fn mark_failed(pool: &PgPool, row: &CheckpointRow, error: &str) -> Result<(), ChainError> {
    sqlx_core::query::query(
        "UPDATE chain_checkpoints \
         SET status = 'failed', last_error = $2, updated_at = now() \
         WHERE epoch = $1",
    )
    .bind(row.epoch)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(())
}

async fn mark_superseded(
    pool: &PgPool,
    row: &CheckpointRow,
    error: &str,
) -> Result<(), ChainError> {
    sqlx_core::query::query(
        "UPDATE chain_checkpoints \
         SET status = 'superseded', last_error = $2, updated_at = now() \
         WHERE epoch = $1",
    )
    .bind(row.epoch)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(())
}
