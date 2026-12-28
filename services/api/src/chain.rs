//! Chain worker and wallet settlement (`docs/architecture.md` §4.7).
//!
//! The outbox is the queue. Ready rows are claimed by moving `locked_at`
//! forward in a short transaction, then processed without holding a database
//! lock across the JSON-RPC call. A crashed worker's lock is reclaimed after
//! [`LOCK_TIMEOUT_SECS`]; a live worker's row is protected by `locked_at`.
//! Rows attached to an open review are never *submitted*, but a row that is
//! already `submitted`/`confirming` keeps polling while a review is open so
//! chain settlement can finish. A held payment whose time bounds have passed
//! is expired instead of submitted.
//!
//! Submission signs a legacy EIP-155 Ethereum transaction that calls
//! `registerTransaction(bytes32)` on the notary. A successful receipt is
//! required before a transaction becomes `RECONCILED`; confirmation then moves
//! the spent pesewas from the sender's reserve to the recipient's available
//! balance in the same database transaction. The notary itself only stores the
//! `tx_id` and remains a notary, not a balance authority.
//!
//! Failures are retried with the documented backoff. After
//! [`MAX_ATTEMPTS`] the transaction becomes `REVIEW_REQUIRED` with
//! `CHAIN_RETRY_EXHAUSTED` and the outbox row is parked in `review`.

use std::time::Duration;

use bytes::Bytes;
use http_body_util::Full;
use hyper::Request;
use hyper::Uri;
use k256::ecdsa::SigningKey;
use serde_json::{json, Value};
use sha3::{Digest, Keccak256};
use sqlx_core::row::Row;
use sqlx_postgres::{PgConnection, PgPool};
use tokio::sync::watch;
use uuid::Uuid;

use crate::config::{ChainConfig, SignerKeySource};
use crate::vault;

/// How often the worker looks for due outbox rows.
pub const WORKER_INTERVAL: Duration = Duration::from_secs(5);
/// Maximum rows processed per tick.
pub const WORKER_BATCH_LIMIT: i64 = 20;
/// A claimed row whose worker died is reclaimed after this long.
pub const LOCK_TIMEOUT_SECS: i64 = 120;
/// Delay between receipt polls for a submitted transaction.
pub const RECEIPT_POLL_SECS: i64 = 5;
/// Documented retry backoff after a failed submission or receipt.
pub const BACKOFF_SECS: [i64; 5] = [10, 60, 300, 900, 3_600];
/// Attempts before a transaction is escalated to `REVIEW_REQUIRED`.
pub const MAX_ATTEMPTS: i32 = 5;
/// How often a failed client connection is retried by the service binary.
const CONNECT_RETRY: Duration = Duration::from_secs(30);
/// Deadline for one JSON-RPC request, including reading the response body.
const RPC_TIMEOUT: Duration = Duration::from_secs(30);
/// Upper bound on a JSON-RPC response (the audit's `eth_getLogs` is the largest
/// legitimate payload).
pub const MAX_RPC_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// What the notary accepted for one submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmitOutcome {
    /// The node accepted a transaction and returned its hash.
    Submitted { hash: String },
    /// The notary already has this `tx_id`; the original registration is final.
    AlreadyRegistered,
}

/// What the notary returned for one checkpoint anchor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnchorOutcome {
    /// The node accepted `anchorCheckpoint` and returned its hash.
    Submitted { hash: String },
    /// The epoch is already anchored on-chain with the same hash (a retry
    /// after a crash between submission and the database update).
    AlreadyAnchored,
}

/// A mined receipt, reduced to the fields the worker needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub success: bool,
    pub block_number: u64,
    pub transaction_hash: String,
}

/// One `TransactionRegistered` log the notary emitted.
///
/// The audit ([`crate::audit`]) compares these against the durable
/// `blockchain_records`/`transactions` rows; the worker itself never needs the
/// full log set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    /// Lower-case hex of the indexed `bytes32 txId` topic.
    pub tx_id: String,
    /// Block that included the registration.
    pub block_number: u64,
    /// Hash of the Ethereum transaction that emitted it, when the node reports it.
    pub transaction_hash: Option<String>,
}

/// Minimal chain interface. The worker is generic over it so the state machine
/// is tested with an in-process mock; the binary uses [`BesuClient`].
#[allow(async_fn_in_trait)]
pub trait ChainClient {
    fn chain_id(&self) -> u64;
    async fn submit(&self, tx_id: &str) -> Result<SubmitOutcome, ChainError>;
    async fn receipt(&self, hash: &str) -> Result<Option<Receipt>, ChainError>;
    async fn head(&self) -> Result<u64, ChainError>;
    async fn is_registered(&self, tx_id: &str) -> Result<bool, ChainError>;
    /// Every registration the node still holds logs for. Read-only; used by the
    /// DB↔chain audit, never on the submission path.
    async fn registrations(&self) -> Result<Vec<Registration>, ChainError>;
    /// Anchors a checkpoint hash for `epoch` on the notary.
    async fn anchor_checkpoint(
        &self,
        epoch: u64,
        checkpoint_hash: &str,
    ) -> Result<AnchorOutcome, ChainError>;
    /// Returns the anchored checkpoint hash for `epoch`, or `None` if the epoch
    /// has no anchor. Read-only; used by the audit.
    async fn checkpoint_at(&self, epoch: u64) -> Result<Option<String>, ChainError>;
    /// Highest epoch anchored on the notary; `0` when none. The checkpoint
    /// worker uses it to pick an epoch the chain has never seen.
    async fn last_anchored_epoch(&self) -> Result<u64, ChainError>;
}

#[derive(Debug, thiserror::Error)]
pub enum ChainError {
    #[error("chain database error: {0}")]
    Db(#[from] sqlx_core::Error),
    #[error("chain RPC transport error: {0}")]
    Transport(String),
    #[error("chain RPC {method} failed ({code}): {message}")]
    Rpc {
        method: String,
        code: i64,
        message: String,
    },
    #[error("chain configuration error: {0}")]
    Config(String),
    #[error("could not sign the notary transaction: {0}")]
    Signing(String),
    #[error("transaction {tx_id} has no matching outbox or transaction row")]
    MissingData { tx_id: String },
    #[error("wallet {wallet_id} reserve is below the {amount}-pesewa settlement")]
    ReserveUnderflow { wallet_id: Uuid, amount: i64 },
}

#[derive(Debug)]
struct Claim {
    tx_id: String,
    status: String,
    attempts: i32,
}

/// Claims and processes up to `limit` due outbox rows. Safe to call from more
/// than one worker: rows are claimed with `FOR UPDATE SKIP LOCKED` and marked
/// with `locked_at` for [`LOCK_TIMEOUT_SECS`].
pub async fn run_once<C: ChainClient>(
    pool: &PgPool,
    client: &C,
    confirmations: u64,
    limit: i64,
) -> Result<u64, ChainError> {
    if limit <= 0 {
        return Ok(0);
    }

    let mut processed = 0u64;
    for _ in 0..limit {
        let Some(claim) = claim_next(pool).await? else {
            break;
        };
        // One bad row must not stall the batch: record the failure (which also
        // releases the claim and applies backoff/escalation) and move on.
        if let Err(error) = process(pool, client, confirmations, &claim).await {
            tracing::error!(
                tx_id = %claim.tx_id,
                %error,
                "chain worker failed to process an outbox row"
            );
            if let Err(record_error) = record_failure(pool, &claim, &error).await {
                tracing::error!(
                    tx_id = %claim.tx_id,
                    error = %record_error,
                    "could not record the chain row failure"
                );
                let _ = unlock_pool(pool, &claim.tx_id).await;
            }
        }
        processed += 1;
    }
    Ok(processed)
}

async fn claim_next(pool: &PgPool) -> Result<Option<Claim>, ChainError> {
    let sql = format!(
        "UPDATE blockchain_outbox o \
         SET locked_at = now(), updated_at = now() \
         WHERE o.tx_id = ( \
             SELECT c.tx_id FROM blockchain_outbox c \
             WHERE (c.locked_at IS NULL \
                    OR c.locked_at < now() - interval '{LOCK_TIMEOUT_SECS} seconds') \
               AND ( \
                     (c.status = 'held' \
                      AND c.held_until <= EXTRACT(EPOCH FROM now())::bigint \
                      AND (c.next_attempt_at IS NULL OR c.next_attempt_at <= now())) \
                  OR (c.status IN ('submitted', 'confirming') \
                      AND (c.next_attempt_at IS NULL OR c.next_attempt_at <= now())) \
                 ) \
               AND (c.status <> 'held' \
                    OR NOT EXISTS ( \
                          SELECT 1 FROM reviews r \
                          WHERE r.state = 'open' AND r.first_tx_id = c.tx_id \
                      )) \
             ORDER BY c.held_until, c.tx_id \
             FOR UPDATE SKIP LOCKED \
             LIMIT 1 \
         ) \
         RETURNING o.tx_id, o.status, o.attempts"
    );

    let row = sqlx_core::query::query(&sql).fetch_optional(pool).await?;
    Ok(row.map(|row| Claim {
        tx_id: row.get("tx_id"),
        status: row.get("status"),
        attempts: row.get("attempts"),
    }))
}

async fn process<C: ChainClient>(
    pool: &PgPool,
    client: &C,
    confirmations: u64,
    claim: &Claim,
) -> Result<(), ChainError> {
    let Some(tx_state) = live_transaction(pool, &claim.tx_id).await? else {
        unlock_pool(pool, &claim.tx_id).await?;
        return Ok(());
    };

    // A decision, expiry or earlier failure can close the transaction while it
    // waited in the outbox. Mirror the terminal state instead of submitting it.
    if tx_state != "BLOCKCHAIN_SUBMISSION" {
        let outbox_status = match tx_state.as_str() {
            "RECONCILED" => "confirmed",
            "REVIEW_REQUIRED" => "review",
            _ => "failed",
        };
        close_outbox(pool, &claim.tx_id, outbox_status).await?;
        return Ok(());
    }

    match claim.status.as_str() {
        "held" => {
            // Re-check the payment's time bounds at submission time: the
            // admission check ran when the claim entered the outbox, and the
            // contest window or retry backoff can outlive it.
            if let Some(reason) = stale_reason(pool, &claim.tx_id).await? {
                return expire_stale(pool, &claim.tx_id, reason).await;
            }
            submit_new(pool, client, claim).await
        }
        "submitted" | "confirming" => poll_submitted(pool, client, confirmations, claim).await,
        _ => {
            unlock_pool(pool, &claim.tx_id).await?;
            Ok(())
        }
    }
}

/// Time-bound violation for a held payment at submission time, or `None` while
/// it is still valid.
async fn stale_reason(pool: &PgPool, tx_id: &str) -> Result<Option<&'static str>, ChainError> {
    let row = sqlx_core::query::query(
        "SELECT t.payment_expires_at, a.expires_at, a.not_before, \
                EXTRACT(EPOCH FROM now())::bigint AS server_now \
         FROM transactions t \
         JOIN offline_allowances a ON a.allowance_id = t.allowance_id \
         WHERE t.tx_id = $1",
    )
    .bind(tx_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let payment_expires_at: i64 = row.try_get("payment_expires_at")?;
    let allowance_expires_at: i64 = row.try_get("expires_at")?;
    let not_before: i64 = row.try_get("not_before")?;
    let server_now: i64 = row.try_get("server_now")?;
    Ok(time_bound_error(
        server_now,
        payment_expires_at,
        allowance_expires_at,
        not_before,
    ))
}

fn time_bound_error(
    server_now: i64,
    payment_expires_at: i64,
    allowance_expires_at: i64,
    not_before: i64,
) -> Option<&'static str> {
    if server_now >= payment_expires_at || server_now >= allowance_expires_at {
        Some("EXPIRED")
    } else if server_now < not_before {
        Some("NOT_YET_VALID")
    } else {
        None
    }
}

/// Marks a held payment that is past its time bounds `EXPIRED` without touching
/// the chain, returning its allowance consumption so the reserve is not held
/// for a payment that can never settle.
async fn expire_stale(pool: &PgPool, tx_id: &str, reason: &str) -> Result<(), ChainError> {
    // Lock allowance → transaction → outbox, matching the sync and
    // review-decision paths (B4).
    let allowance_id: Option<Uuid> =
        sqlx_core::query::query("SELECT allowance_id FROM transactions WHERE tx_id = $1")
            .bind(tx_id)
            .fetch_optional(pool)
            .await?
            .and_then(|row| row.try_get("allowance_id").ok());

    let Some(allowance_id) = allowance_id else {
        unlock_pool(pool, tx_id).await?;
        return Ok(());
    };

    let mut transaction = pool.begin().await?;
    let allowance = sqlx_core::query::query(
        "SELECT status, consumed_minor, wallet_id, expires_at, not_before \
         FROM offline_allowances WHERE allowance_id = $1 FOR UPDATE",
    )
    .bind(allowance_id)
    .fetch_optional(&mut *transaction)
    .await?;
    let tx_state = lock_transaction(&mut transaction, tx_id).await?;
    let outbox_status = lock_outbox(&mut transaction, tx_id).await?;

    let Some(allowance) = allowance else {
        unlock(&mut transaction, tx_id).await?;
        transaction.commit().await?;
        return Ok(());
    };
    let allowance_status: String = allowance.try_get("status")?;
    let allowance_expires_at: i64 = allowance.try_get("expires_at")?;
    let not_before: i64 = allowance.try_get("not_before")?;
    let wallet_id: Uuid = allowance.try_get("wallet_id")?;

    let row = sqlx_core::query::query(
        "SELECT amount_minor, payment_expires_at, \
                EXTRACT(EPOCH FROM now())::bigint AS server_now \
         FROM transactions WHERE tx_id = $1",
    )
    .bind(tx_id)
    .fetch_one(&mut *transaction)
    .await?;
    let amount_minor: i64 = row.try_get("amount_minor")?;
    let payment_expires_at: i64 = row.try_get("payment_expires_at")?;
    let server_now: i64 = row.try_get("server_now")?;

    // Re-check the state and the clock under lock: a decision or another tick
    // may have closed the row.
    if tx_state != "BLOCKCHAIN_SUBMISSION"
        || outbox_status != "held"
        || time_bound_error(
            server_now,
            payment_expires_at,
            allowance_expires_at,
            not_before,
        )
        .is_none()
    {
        unlock(&mut transaction, tx_id).await?;
        transaction.commit().await?;
        return Ok(());
    }

    let reversed = sqlx_core::query::query(
        "UPDATE offline_allowances \
         SET consumed_minor = consumed_minor - $2, \
             status = CASE WHEN status = 'exhausted' \
                                AND consumed_minor - $2 < max_amount_minor \
                           THEN 'active' ELSE status END \
         WHERE allowance_id = $1 AND consumed_minor >= $2",
    )
    .bind(allowance_id)
    .bind(amount_minor)
    .execute(&mut *transaction)
    .await?;
    if reversed.rows_affected() != 1 {
        tracing::warn!(
            tx_id,
            allowance_id = %allowance_id,
            amount_minor,
            "expired payment could not return its allowance consumption"
        );
    }

    // The release job already returned the allowance's unused reserve but kept
    // the consumed part reserved for a settlement that will now never happen.
    if allowance_status == "released" {
        let refunded = sqlx_core::query::query(
            "UPDATE wallets \
             SET reserved_minor = reserved_minor - $2, \
                 available_minor = available_minor + $2, \
                 version = version + 1 \
             WHERE id = $1 AND reserved_minor >= $2",
        )
        .bind(wallet_id)
        .bind(amount_minor)
        .execute(&mut *transaction)
        .await?;
        if refunded.rows_affected() != 1 {
            tracing::warn!(
                tx_id,
                wallet_id = %wallet_id,
                amount_minor,
                "expired payment could not refund the released reserve"
            );
        }
    }

    sqlx_core::query::query(
        "UPDATE transactions SET state = 'EXPIRED', failure_code = $2 \
         WHERE tx_id = $1 AND state = 'BLOCKCHAIN_SUBMISSION'",
    )
    .bind(tx_id)
    .bind(reason)
    .execute(&mut *transaction)
    .await?;

    sqlx_core::query::query(
        "UPDATE blockchain_outbox \
         SET status = 'failed', locked_at = NULL, next_attempt_at = NULL, \
             updated_at = now() \
         WHERE tx_id = $1",
    )
    .bind(tx_id)
    .execute(&mut *transaction)
    .await?;

    append_event(
        &mut transaction,
        tx_id,
        "chain_submission_expired",
        Some("BLOCKCHAIN_SUBMISSION"),
        Some("EXPIRED"),
        json!({
            "reason": reason,
            "allowance_id": allowance_id,
            "amount_minor": amount_minor,
        }),
    )
    .await?;

    transaction.commit().await?;
    Ok(())
}

async fn submit_new<C: ChainClient>(
    pool: &PgPool,
    client: &C,
    claim: &Claim,
) -> Result<(), ChainError> {
    match client.submit(&claim.tx_id).await {
        Ok(SubmitOutcome::Submitted { hash }) => {
            record_submission(pool, client, &claim.tx_id, &hash).await
        }
        Ok(SubmitOutcome::AlreadyRegistered) => {
            settle(
                pool,
                client.chain_id(),
                &claim.tx_id,
                None,
                None,
                Some("already_registered"),
            )
            .await
        }
        Err(error) => record_failure(pool, claim, &error).await,
    }
}

/// Persists an accepted submission, unless a review decision or terminal state
/// won the race while the RPC call was in flight. In that case the row is not
/// resurrected; the event records the orphaned submission for reconciliation.
async fn record_submission<C: ChainClient>(
    pool: &PgPool,
    client: &C,
    tx_id: &str,
    hash: &str,
) -> Result<(), ChainError> {
    let mut transaction = pool.begin().await?;
    let tx_state = lock_transaction(&mut transaction, tx_id).await?;
    let outbox_status = lock_outbox(&mut transaction, tx_id).await?;

    if tx_state != "BLOCKCHAIN_SUBMISSION" || outbox_status != "held" {
        append_event(
            &mut transaction,
            tx_id,
            "chain_submission_orphaned",
            Some(&tx_state),
            None,
            json!({ "blockchain_tx_hash": hash, "outbox_status": outbox_status }),
        )
        .await?;
        transaction.commit().await?;
        return Ok(());
    }

    sqlx_core::query::query(
        "INSERT INTO blockchain_records \
         (tx_id, chain_id, blockchain_tx_hash, block_number, status) \
         VALUES ($1, $2, $3, NULL, 'submitted') \
         ON CONFLICT (tx_id) DO UPDATE SET \
             chain_id = EXCLUDED.chain_id, \
             blockchain_tx_hash = EXCLUDED.blockchain_tx_hash, \
             block_number = NULL, \
             status = 'submitted', \
             confirmed_at = NULL, \
             updated_at = now()",
    )
    .bind(tx_id)
    .bind(client.chain_id() as i64)
    .bind(hash)
    .execute(&mut *transaction)
    .await?;

    sqlx_core::query::query(
        "UPDATE blockchain_outbox \
         SET status = 'submitted', attempts = attempts + 1, \
             next_attempt_at = now() + make_interval(secs => $2), \
             locked_at = NULL, updated_at = now() \
         WHERE tx_id = $1",
    )
    .bind(tx_id)
    .bind(RECEIPT_POLL_SECS as f64)
    .execute(&mut *transaction)
    .await?;

    append_event(
        &mut transaction,
        tx_id,
        "chain_submitted",
        Some("BLOCKCHAIN_SUBMISSION"),
        Some("BLOCKCHAIN_SUBMISSION"),
        json!({ "blockchain_tx_hash": hash, "chain_id": client.chain_id() }),
    )
    .await?;

    transaction.commit().await?;
    Ok(())
}

async fn poll_submitted<C: ChainClient>(
    pool: &PgPool,
    client: &C,
    confirmations: u64,
    claim: &Claim,
) -> Result<(), ChainError> {
    let hash: Option<String> = sqlx_core::query::query(
        "SELECT blockchain_tx_hash FROM blockchain_records WHERE tx_id = $1",
    )
    .bind(&claim.tx_id)
    .fetch_optional(pool)
    .await?
    .and_then(|row| row.try_get("blockchain_tx_hash").ok().flatten());

    let Some(hash) = hash else {
        // A previous submission response was lost before it could be stored;
        // resubmit it. The contract dedupes a duplicate `tx_id`.
        resubmit(pool, &claim.tx_id).await?;
        return Ok(());
    };

    let receipt = match client.receipt(&hash).await {
        Ok(receipt) => receipt,
        Err(error) => {
            tracing::warn!(tx_id = %claim.tx_id, %error, "receipt poll failed");
            reschedule_poll(pool, &claim.tx_id).await?;
            return Ok(());
        }
    };

    match receipt {
        None => {
            reschedule_poll(pool, &claim.tx_id).await?;
            Ok(())
        }
        Some(receipt) if !receipt.success => {
            // A revert can also mean the exact tx_id was already registered by
            // another transaction. If that lookup fails, retry later instead
            // of treating the malformed/failed answer as "not registered".
            match client.is_registered(&claim.tx_id).await {
                Ok(true) => {
                    settle(
                        pool,
                        client.chain_id(),
                        &claim.tx_id,
                        None,
                        None,
                        Some("duplicate_revert"),
                    )
                    .await
                }
                Ok(false) => {
                    record_failure(
                        pool,
                        claim,
                        &ChainError::Rpc {
                            method: "eth_getTransactionReceipt".to_owned(),
                            code: 0,
                            message: format!(
                                "transaction {} reverted in block {}",
                                receipt.transaction_hash, receipt.block_number
                            ),
                        },
                    )
                    .await
                }
                Err(error) => {
                    tracing::warn!(
                        tx_id = %claim.tx_id,
                        %error,
                        "isRegistered lookup after a reverted receipt failed"
                    );
                    reschedule_poll(pool, &claim.tx_id).await?;
                    Ok(())
                }
            }
        }
        Some(receipt) => {
            let head = match client.head().await {
                Ok(head) => head,
                Err(error) => {
                    tracing::warn!(tx_id = %claim.tx_id, %error, "chain head poll failed");
                    reschedule_poll(pool, &claim.tx_id).await?;
                    return Ok(());
                }
            };

            if head.saturating_add(1) < receipt.block_number.saturating_add(confirmations) {
                mark_confirming(pool, &claim.tx_id, receipt.block_number).await?;
                return Ok(());
            }

            settle(
                pool,
                client.chain_id(),
                &claim.tx_id,
                Some(&receipt.transaction_hash),
                Some(receipt.block_number),
                None,
            )
            .await
        }
    }
}

/// Settles a confirmed transaction exactly once: sender reserve → recipient
/// available, `RECONCILED`, outbox `confirmed`, chain record `confirmed`.
async fn settle(
    pool: &PgPool,
    chain_id: u64,
    tx_id: &str,
    hash: Option<&str>,
    block_number: Option<u64>,
    note: Option<&str>,
) -> Result<(), ChainError> {
    let mut transaction = pool.begin().await?;
    let tx_state = lock_transaction(&mut transaction, tx_id).await?;
    let outbox_status = lock_outbox(&mut transaction, tx_id).await?;

    if tx_state != "BLOCKCHAIN_SUBMISSION"
        || !matches!(outbox_status.as_str(), "held" | "submitted" | "confirming")
    {
        // A review decision or a parallel worker already closed this row.
        unlock(&mut transaction, tx_id).await?;
        transaction.commit().await?;
        return Ok(());
    }

    let row = sqlx_core::query::query(
        "SELECT sender_wallet_id, recipient_wallet_id, amount_minor \
         FROM transactions WHERE tx_id = $1",
    )
    .bind(tx_id)
    .fetch_one(&mut *transaction)
    .await?;

    let sender_wallet_id: Uuid = row.get("sender_wallet_id");
    let recipient_wallet_id: Uuid = row.get("recipient_wallet_id");
    let amount_minor: i64 = row.get("amount_minor");
    if amount_minor <= 0 {
        return Err(ChainError::ReserveUnderflow {
            wallet_id: sender_wallet_id,
            amount: amount_minor,
        });
    }

    // Lock both wallets in id order so settlements in opposite directions
    // cannot deadlock with each other or with the allowance release job.
    let (first_wallet, second_wallet) = if sender_wallet_id < recipient_wallet_id {
        (sender_wallet_id, recipient_wallet_id)
    } else {
        (recipient_wallet_id, sender_wallet_id)
    };
    sqlx_core::query::query("SELECT id FROM wallets WHERE id IN ($1, $2) ORDER BY id FOR UPDATE")
        .bind(first_wallet)
        .bind(second_wallet)
        .fetch_all(&mut *transaction)
        .await?;

    let deducted = sqlx_core::query::query(
        "UPDATE wallets \
         SET reserved_minor = reserved_minor - $2, version = version + 1 \
         WHERE id = $1 AND reserved_minor >= $2",
    )
    .bind(sender_wallet_id)
    .bind(amount_minor)
    .execute(&mut *transaction)
    .await?;
    if deducted.rows_affected() != 1 {
        return Err(ChainError::ReserveUnderflow {
            wallet_id: sender_wallet_id,
            amount: amount_minor,
        });
    }

    let credited = sqlx_core::query::query(
        "UPDATE wallets \
         SET available_minor = available_minor + $2, version = version + 1 \
         WHERE id = $1",
    )
    .bind(recipient_wallet_id)
    .bind(amount_minor)
    .execute(&mut *transaction)
    .await?;
    if credited.rows_affected() != 1 {
        return Err(ChainError::MissingData {
            tx_id: tx_id.to_owned(),
        });
    }

    sqlx_core::query::query(
        "UPDATE transactions \
         SET state = 'RECONCILED', failure_code = NULL \
         WHERE tx_id = $1 AND state = 'BLOCKCHAIN_SUBMISSION'",
    )
    .bind(tx_id)
    .execute(&mut *transaction)
    .await?;

    sqlx_core::query::query(
        "UPDATE blockchain_outbox \
         SET status = 'confirmed', locked_at = NULL, next_attempt_at = NULL, \
             decision = NULL, updated_at = now() \
         WHERE tx_id = $1",
    )
    .bind(tx_id)
    .execute(&mut *transaction)
    .await?;

    sqlx_core::query::query(
        "INSERT INTO blockchain_records \
         (tx_id, chain_id, blockchain_tx_hash, block_number, status, confirmed_at) \
         VALUES ($1, $2, $3, $4, 'confirmed', now()) \
         ON CONFLICT (tx_id) DO UPDATE SET \
             chain_id = EXCLUDED.chain_id, \
             blockchain_tx_hash = COALESCE(EXCLUDED.blockchain_tx_hash, \
                                            blockchain_records.blockchain_tx_hash), \
             block_number = COALESCE(EXCLUDED.block_number, \
                                     blockchain_records.block_number), \
             status = 'confirmed', \
             confirmed_at = now(), \
             updated_at = now()",
    )
    .bind(tx_id)
    .bind(chain_id as i64)
    .bind(hash)
    .bind(block_number.map(|value| value as i64))
    .execute(&mut *transaction)
    .await?;

    append_event(
        &mut transaction,
        tx_id,
        "chain_confirmed",
        Some("BLOCKCHAIN_SUBMISSION"),
        Some("RECONCILED"),
        json!({
            "blockchain_tx_hash": hash,
            "block_number": block_number,
            "note": note,
        }),
    )
    .await?;

    append_event(
        &mut transaction,
        tx_id,
        "wallet_settled",
        Some("BLOCKCHAIN_SUBMISSION"),
        Some("RECONCILED"),
        json!({
            "amount_minor": amount_minor,
            "sender_wallet_id": sender_wallet_id,
            "recipient_wallet_id": recipient_wallet_id,
        }),
    )
    .await?;

    transaction.commit().await?;
    Ok(())
}

/// Stores the failure, schedules the documented backoff, and escalates to
/// `REVIEW_REQUIRED` once [`MAX_ATTEMPTS`] is reached.
async fn record_failure(
    pool: &PgPool,
    claim: &Claim,
    error: &ChainError,
) -> Result<(), ChainError> {
    let attempts = claim.attempts + 1;
    let message = error.to_string();

    let mut transaction = pool.begin().await?;
    let tx_state = lock_transaction(&mut transaction, &claim.tx_id).await?;
    let outbox_status = lock_outbox(&mut transaction, &claim.tx_id).await?;

    if tx_state != "BLOCKCHAIN_SUBMISSION" || outbox_status == "confirmed" {
        unlock(&mut transaction, &claim.tx_id).await?;
        transaction.commit().await?;
        return Ok(());
    }

    if attempts >= MAX_ATTEMPTS {
        sqlx_core::query::query(
            "UPDATE blockchain_outbox \
             SET status = 'review', attempts = $2, locked_at = NULL, \
                 next_attempt_at = NULL, updated_at = now() \
             WHERE tx_id = $1",
        )
        .bind(&claim.tx_id)
        .bind(attempts)
        .execute(&mut *transaction)
        .await?;

        sqlx_core::query::query(
            "UPDATE transactions \
             SET state = 'REVIEW_REQUIRED', failure_code = 'CHAIN_RETRY_EXHAUSTED' \
             WHERE tx_id = $1 AND state = 'BLOCKCHAIN_SUBMISSION'",
        )
        .bind(&claim.tx_id)
        .execute(&mut *transaction)
        .await?;

        append_event(
            &mut transaction,
            &claim.tx_id,
            "chain_retry_exhausted",
            Some("BLOCKCHAIN_SUBMISSION"),
            Some("REVIEW_REQUIRED"),
            json!({ "attempts": attempts, "error": message }),
        )
        .await?;
    } else {
        let backoff = BACKOFF_SECS[(attempts as usize - 1).min(BACKOFF_SECS.len() - 1)];
        sqlx_core::query::query(
            "UPDATE blockchain_outbox \
             SET status = 'held', attempts = $2, locked_at = NULL, \
                 next_attempt_at = now() + make_interval(secs => $3), \
                 updated_at = now() \
             WHERE tx_id = $1",
        )
        .bind(&claim.tx_id)
        .bind(attempts)
        .bind(backoff as f64)
        .execute(&mut *transaction)
        .await?;

        append_event(
            &mut transaction,
            &claim.tx_id,
            "chain_submit_failed",
            Some("BLOCKCHAIN_SUBMISSION"),
            Some("BLOCKCHAIN_SUBMISSION"),
            json!({ "attempts": attempts, "backoff_secs": backoff, "error": message }),
        )
        .await?;
    }

    transaction.commit().await?;
    Ok(())
}

async fn live_transaction(pool: &PgPool, tx_id: &str) -> Result<Option<String>, ChainError> {
    let row = sqlx_core::query::query(
        "SELECT t.state \
         FROM blockchain_outbox o JOIN transactions t ON t.tx_id = o.tx_id \
         WHERE o.tx_id = $1",
    )
    .bind(tx_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| row.get("state")))
}

async fn lock_transaction(conn: &mut PgConnection, tx_id: &str) -> Result<String, ChainError> {
    let row = sqlx_core::query::query("SELECT state FROM transactions WHERE tx_id = $1 FOR UPDATE")
        .bind(tx_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ChainError::MissingData {
            tx_id: tx_id.to_owned(),
        })?;
    Ok(row.get("state"))
}

async fn lock_outbox(conn: &mut PgConnection, tx_id: &str) -> Result<String, ChainError> {
    let row =
        sqlx_core::query::query("SELECT status FROM blockchain_outbox WHERE tx_id = $1 FOR UPDATE")
            .bind(tx_id)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or_else(|| ChainError::MissingData {
                tx_id: tx_id.to_owned(),
            })?;
    Ok(row.get("status"))
}

async fn unlock(conn: &mut PgConnection, tx_id: &str) -> Result<(), ChainError> {
    sqlx_core::query::query(
        "UPDATE blockchain_outbox SET locked_at = NULL, updated_at = now() \
         WHERE tx_id = $1",
    )
    .bind(tx_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn unlock_pool(pool: &PgPool, tx_id: &str) -> Result<(), ChainError> {
    sqlx_core::query::query(
        "UPDATE blockchain_outbox SET locked_at = NULL, updated_at = now() \
         WHERE tx_id = $1",
    )
    .bind(tx_id)
    .execute(pool)
    .await?;
    Ok(())
}

async fn close_outbox(pool: &PgPool, tx_id: &str, status: &str) -> Result<(), ChainError> {
    sqlx_core::query::query(
        "UPDATE blockchain_outbox \
         SET status = $2, locked_at = NULL, next_attempt_at = NULL, updated_at = now() \
         WHERE tx_id = $1",
    )
    .bind(tx_id)
    .bind(status)
    .execute(pool)
    .await?;
    Ok(())
}

async fn reschedule_poll(pool: &PgPool, tx_id: &str) -> Result<(), ChainError> {
    sqlx_core::query::query(
        "UPDATE blockchain_outbox \
         SET next_attempt_at = now() + make_interval(secs => $2), \
             locked_at = NULL, updated_at = now() \
         WHERE tx_id = $1 AND status IN ('submitted', 'confirming')",
    )
    .bind(tx_id)
    .bind(RECEIPT_POLL_SECS as f64)
    .execute(pool)
    .await?;
    Ok(())
}

async fn resubmit(pool: &PgPool, tx_id: &str) -> Result<(), ChainError> {
    sqlx_core::query::query(
        "UPDATE blockchain_outbox \
         SET status = 'held', next_attempt_at = NULL, locked_at = NULL, \
             updated_at = now() \
         WHERE tx_id = $1 AND status IN ('submitted', 'confirming')",
    )
    .bind(tx_id)
    .execute(pool)
    .await?;
    Ok(())
}

async fn mark_confirming(pool: &PgPool, tx_id: &str, block_number: u64) -> Result<(), ChainError> {
    let mut transaction = pool.begin().await?;
    let outbox_status = lock_outbox(&mut transaction, tx_id).await?;
    if matches!(outbox_status.as_str(), "submitted" | "confirming") {
        sqlx_core::query::query(
            "UPDATE blockchain_outbox \
             SET status = 'confirming', \
                 next_attempt_at = now() + make_interval(secs => $2), \
                 locked_at = NULL, updated_at = now() \
             WHERE tx_id = $1",
        )
        .bind(tx_id)
        .bind(RECEIPT_POLL_SECS as f64)
        .execute(&mut *transaction)
        .await?;

        sqlx_core::query::query(
            "UPDATE blockchain_records \
             SET status = 'confirming', block_number = $2, updated_at = now() \
             WHERE tx_id = $1 AND status = 'submitted'",
        )
        .bind(tx_id)
        .bind(block_number as i64)
        .execute(&mut *transaction)
        .await?;
    }
    transaction.commit().await?;
    Ok(())
}

async fn append_event(
    conn: &mut PgConnection,
    tx_id: &str,
    event_type: &str,
    from_state: Option<&str>,
    to_state: Option<&str>,
    detail: Value,
) -> Result<(), ChainError> {
    sqlx_core::query::query(
        "INSERT INTO reconciliation_events \
         (id, tx_id, event_type, from_state, to_state, actor_user, detail) \
         VALUES ($1, $2, $3, $4, $5, NULL, $6)",
    )
    .bind(Uuid::new_v4())
    .bind(tx_id)
    .bind(event_type)
    .bind(from_state)
    .bind(to_state)
    .bind(detail)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Loads the backend signer key from its configured source.
///
/// `BACKEND_SIGNER_PRIVATE_KEY` is the local-development path; deployments read
/// the key from Vault (see [`crate::vault`]). When `BACKEND_SIGNER_ADDRESS` is
/// set, the derived address must match it so a wrong secret path or a rotated
/// key cannot silently submit from an account the notary rejects.
pub async fn resolve_signer(config: &ChainConfig) -> Result<SigningKey, ChainError> {
    let (key, source) = match &config.signer {
        SignerKeySource::Inline(key) => (key.clone(), "BACKEND_SIGNER_PRIVATE_KEY"),
        SignerKeySource::Vault(vault_config) => {
            let key = vault::load_signer(vault_config).await.map_err(|error| {
                if error.is_terminal() {
                    ChainError::Config(error.to_string())
                } else {
                    ChainError::Transport(error.to_string())
                }
            })?;
            (key, "vault")
        }
    };

    let signer = SigningKey::from_slice(key.as_ref())
        .map_err(|error| ChainError::Signing(error.to_string()))?;
    let address = address_of(&signer);
    if let Some(expected) = config.expected_signer {
        if expected != address {
            return Err(ChainError::Config(format!(
                "BACKEND_SIGNER_ADDRESS 0x{} does not match the key loaded from {source} \
                 (0x{})",
                hex::encode(expected),
                hex::encode(address),
            )));
        }
    }
    tracing::info!(
        signer = %format!("0x{}", hex::encode(address)),
        source,
        "backend signer ready"
    );
    Ok(signer)
}

/// Background loop started by the service binary. A transient RPC failure is
/// retried; an invalid configuration (unreadable Vault path, rejected token,
/// signer-address mismatch) is permanent, so the worker stops with an error
/// instead of looping forever.
pub async fn run(pool: PgPool, config: ChainConfig, mut shutdown: watch::Receiver<bool>) {
    let confirmations = config.confirmations;
    let audit_period =
        (config.audit_interval_secs > 0).then(|| Duration::from_secs(config.audit_interval_secs));
    let checkpoint_period = (config.checkpoint_interval_secs > 0)
        .then(|| Duration::from_secs(config.checkpoint_interval_secs));
    let client = loop {
        if *shutdown.borrow() {
            return;
        }
        match BesuClient::connect(&config).await {
            Ok(client) => break client,
            Err(error @ (ChainError::Config(_) | ChainError::Signing(_))) => {
                tracing::error!(%error, "chain worker stopped: fix the configuration and restart");
                return;
            }
            Err(error) => {
                tracing::warn!(%error, "chain worker cannot connect; retrying");
                tokio::select! {
                    _ = tokio::time::sleep(CONNECT_RETRY) => {}
                    changed = shutdown.changed() => {
                        if changed.is_err() || *shutdown.borrow() {
                            return;
                        }
                    }
                }
            }
        }
    };

    let mut ticker = tokio::time::interval(WORKER_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut next_audit = audit_period.map(|period| tokio::time::Instant::now() + period);
    // Anchor the first checkpoint as soon as the worker starts; later passes
    // run on the configured period (or never when it is `0`).
    let mut next_checkpoint = checkpoint_period.map(|_| tokio::time::Instant::now());
    loop {
        if *shutdown.borrow() {
            break;
        }
        let ticked = tokio::select! {
            _ = ticker.tick() => true,
            changed = shutdown.changed() => {
                !(changed.is_err() || *shutdown.borrow())
            }
        };
        if !ticked {
            break;
        }
        match run_once(&pool, &client, confirmations, WORKER_BATCH_LIMIT).await {
            Ok(0) => {}
            Ok(processed) => tracing::info!(processed, "processed chain outbox rows"),
            Err(error) => tracing::error!(%error, "chain worker tick failed"),
        }

        if next_audit.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
            match crate::audit::audit(&pool, &client).await {
                Ok(report) if report.ok => tracing::debug!(
                    checked_at_block = report.checked_at_block,
                    reconciled = report.reconciled,
                    chain_registrations = report.chain_registrations,
                    "chain audit found no discrepancies"
                ),
                Ok(report) => {
                    tracing::warn!(
                        findings = report.findings.len(),
                        checked_at_block = report.checked_at_block,
                        "chain audit found discrepancies between the database and the notary"
                    );
                    for finding in &report.findings {
                        tracing::warn!(
                            kind = finding.kind,
                            tx_id = ?finding.tx_id,
                            epoch = ?finding.epoch,
                            state = ?finding.state,
                            chain_status = ?finding.chain_status,
                            "chain audit finding"
                        );
                    }
                }
                Err(error) => tracing::warn!(%error, "chain audit failed"),
            }
            next_audit = audit_period.map(|period| tokio::time::Instant::now() + period);
        }

        if next_checkpoint.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
            match crate::checkpoint::run_once(&pool, &client).await {
                Ok(0) => {}
                Ok(count) => tracing::info!(count, "anchored audit checkpoint on-chain"),
                Err(ChainError::Config(message)) | Err(ChainError::Signing(message)) => {
                    tracing::error!(
                        %message,
                        "checkpoint worker stopped: fix the configuration and restart"
                    );
                    return;
                }
                Err(error) => tracing::warn!(%error, "checkpoint anchor failed"),
            }
            next_checkpoint = checkpoint_period.map(|period| tokio::time::Instant::now() + period);
        }
    }
}

/// JSON-RPC client for Besu. It sends legacy EIP-155 transactions from the
/// configured backend signer account (inline key for development, Vault KV for
/// deployments) to `registerTransaction(bytes32)`.
pub struct BesuClient {
    uri: Uri,
    http: crate::transport::HttpClient,
    signer: SigningKey,
    address: [u8; 20],
    notary: [u8; 20],
    chain_id: u64,
    gas_limit: u64,
    nonce: tokio::sync::Mutex<Option<u64>>,
}

impl BesuClient {
    pub async fn connect(config: &ChainConfig) -> Result<Self, ChainError> {
        let uri: Uri = config
            .rpc_url
            .parse()
            .map_err(|_| ChainError::Config("BESU_RPC_URL is not a URI".to_owned()))?;
        if uri.authority().is_none() || uri.host().is_none() {
            return Err(ChainError::Config(
                "BESU_RPC_URL must be an absolute http(s) URL".to_owned(),
            ));
        }
        match uri.scheme_str() {
            Some("https") => {}
            Some("http") if crate::transport::is_loopback(&uri) => {}
            Some("http") => {
                return Err(ChainError::Config(
                    "BESU_RPC_URL must use https:// or loopback http://; remote plaintext HTTP \
                     is refused"
                        .to_owned(),
                ))
            }
            _ => {
                return Err(ChainError::Config(
                    "BESU_RPC_URL must be an absolute http(s) URL".to_owned(),
                ))
            }
        }

        let signer = resolve_signer(config).await?;
        let address = address_of(&signer);
        let http =
            crate::transport::build_client(crate::transport::CONNECT_TIMEOUT).map_err(|error| {
                ChainError::Config(format!("could not initialise RPC HTTP client: {error}"))
            })?;

        let mut client = Self {
            uri,
            http,
            signer,
            address,
            notary: config.notary,
            chain_id: 0,
            gas_limit: config.gas_limit,
            nonce: tokio::sync::Mutex::new(None),
        };
        let chain_id = quantity(&client.rpc("eth_chainId", json!([])).await?, "eth_chainId")?;
        let chain_id = u64::try_from(chain_id)
            .map_err(|_| ChainError::Config("chain id does not fit u64".to_owned()))?;
        if chain_id == 0 {
            return Err(ChainError::Config("chain id must be positive".to_owned()));
        }
        client.chain_id = chain_id;
        Ok(client)
    }

    async fn rpc(&self, method: &str, params: Value) -> Result<Value, ChainError> {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });
        let request = Request::builder()
            .method("POST")
            .uri(self.uri.clone())
            .header("content-type", "application/json")
            .body(Full::new(Bytes::from(payload.to_string())))
            .map_err(|error| ChainError::Transport(error.to_string()))?;

        let (status, bytes) =
            crate::transport::send(&self.http, request, RPC_TIMEOUT, MAX_RPC_RESPONSE_BYTES)
                .await
                .map_err(|error| ChainError::Transport(format!("{method}: {error}")))?;
        if !status.is_success() {
            return Err(ChainError::Transport(format!(
                "HTTP {status}: {}",
                String::from_utf8_lossy(&bytes)
            )));
        }

        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|error| ChainError::Transport(error.to_string()))?;
        if let Some(error) = value.get("error") {
            return Err(ChainError::Rpc {
                method: method.to_owned(),
                code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
                message: error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown RPC error")
                    .to_owned(),
            });
        }
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn transaction_count(&self) -> Result<u64, ChainError> {
        let value = self
            .rpc(
                "eth_getTransactionCount",
                json!([format!("0x{}", hex::encode(self.address)), "pending"]),
            )
            .await?;
        let count = quantity(&value, "eth_getTransactionCount")?;
        u64::try_from(count)
            .map_err(|_| ChainError::Config("transaction count does not fit u64".to_owned()))
    }

    async fn gas_price(&self) -> Result<u128, ChainError> {
        let value = self.rpc("eth_gasPrice", json!([])).await?;
        quantity(&value, "eth_gasPrice")
    }

    /// Signs and sends one legacy call from the backend signer. The cached
    /// nonce is shared by registrations and checkpoint anchors, so two calls
    /// from the same worker can never reuse a nonce.
    async fn send_call(&self, data: &[u8]) -> Result<String, ChainError> {
        let mut nonce_guard = self.nonce.lock().await;
        let nonce = match *nonce_guard {
            Some(nonce) => nonce,
            None => self.transaction_count().await?,
        };
        let gas_price = self.gas_price().await?;

        let signed = sign_legacy(
            &self.signer,
            LegacyTx {
                nonce,
                gas_price,
                gas_limit: self.gas_limit,
                to: self.notary,
                value: 0,
                data,
                chain_id: self.chain_id,
            },
        )?;
        let local_hash = format!("0x{}", hex::encode(keccak(&signed)));
        let raw = format!("0x{}", hex::encode(&signed));

        match self.rpc("eth_sendRawTransaction", json!([raw])).await {
            Ok(value) => {
                *nonce_guard = Some(nonce.saturating_add(1));
                Ok(value.as_str().map(str::to_owned).unwrap_or(local_hash))
            }
            Err(ChainError::Rpc { message, .. }) if message.contains("already known") => {
                *nonce_guard = Some(nonce.saturating_add(1));
                Ok(local_hash)
            }
            Err(error) => {
                *nonce_guard = None;
                Err(error)
            }
        }
    }

    /// `eth_call` against the notary with `latest` as the block tag. Returns the
    /// raw hex result (usually a single 32-byte word).
    async fn call_view(&self, data: Vec<u8>) -> Result<String, ChainError> {
        let value = self
            .rpc(
                "eth_call",
                json!([
                    {
                        "to": format!("0x{}", hex::encode(self.notary)),
                        "data": format!("0x{}", hex::encode(data)),
                    },
                    "latest"
                ]),
            )
            .await?;
        value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| ChainError::Transport("eth_call returned no data".to_owned()))
    }

    async fn checkpoint_at_inner(&self, epoch: u64) -> Result<Option<String>, ChainError> {
        let mut data = selector(b"checkpointAt(uint64)").to_vec();
        data.extend_from_slice(&abi_uint(epoch as u128));

        let raw = self.call_view(data).await?;
        let raw = raw.strip_prefix("0x").unwrap_or(&raw);
        if raw.is_empty() || raw.bytes().all(|byte| byte == b'0') {
            return Ok(None);
        }
        if raw.len() != 64 || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ChainError::Transport(
                "checkpointAt returned a non-bytes32 value".to_owned(),
            ));
        }
        Ok(Some(raw.to_ascii_lowercase()))
    }

    async fn last_anchored_epoch_inner(&self) -> Result<u64, ChainError> {
        let raw = self
            .call_view(selector(b"lastAnchoredEpoch()").to_vec())
            .await?;
        let raw = raw.strip_prefix("0x").unwrap_or(&raw);
        if raw.len() != 64 || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ChainError::Transport(
                "lastAnchoredEpoch returned a non-uint64 value".to_owned(),
            ));
        }
        let word = hex::decode(raw)
            .map_err(|_| ChainError::Transport("lastAnchoredEpoch is not hex".to_owned()))?;
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&word[24..32]);
        Ok(u64::from_be_bytes(bytes))
    }

    async fn is_registered_inner(&self, tx_id: &str) -> Result<bool, ChainError> {
        let tx_bytes = tx_id_bytes(tx_id)?;
        let mut data = selector(b"isRegistered(bytes32)").to_vec();
        data.extend_from_slice(&tx_bytes);

        let value = self
            .rpc(
                "eth_call",
                json!([
                    {
                        "to": format!("0x{}", hex::encode(self.notary)),
                        "data": format!("0x{}", hex::encode(data)),
                    },
                    "latest"
                ]),
            )
            .await?;
        let raw = value
            .as_str()
            .ok_or_else(|| ChainError::Transport("eth_call returned no data".to_owned()))?;
        parse_bool_word(raw)
    }

    /// Reads every retained `TransactionRegistered` log for the notary.
    ///
    /// The notary emits one event per registration and stores no payload, so
    /// the indexed `txId` topic is the whole record. A node that prunes logs
    /// only returns the retained window; point the audit at a full node for a
    /// complete history.
    async fn registrations_inner(&self) -> Result<Vec<Registration>, ChainError> {
        let value = self
            .rpc(
                "eth_getLogs",
                json!([{
                    "address": format!("0x{}", hex::encode(self.notary)),
                    "fromBlock": "0x0",
                    "toBlock": "latest",
                    "topics": [transaction_registered_topic()],
                }]),
            )
            .await?;
        let logs = value
            .as_array()
            .ok_or_else(|| ChainError::Transport("eth_getLogs returned no array".to_owned()))?;

        let mut registrations = Vec::with_capacity(logs.len());
        for log in logs {
            let raw_tx_id = log
                .get("topics")
                .and_then(Value::as_array)
                .and_then(|topics| topics.get(1))
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ChainError::Transport("registration log has no txId topic".to_owned())
                })?;
            let tx_id = raw_tx_id
                .strip_prefix("0x")
                .unwrap_or(raw_tx_id)
                .to_ascii_lowercase();
            if tx_id.len() != 64 || !tx_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(ChainError::Transport(format!(
                    "registration log txId `{raw_tx_id}` is not 32-byte hex"
                )));
            }

            let block_number = quantity(
                log.get("blockNumber")
                    .ok_or_else(|| ChainError::Transport("log has no block number".to_owned()))?,
                "log.blockNumber",
            )?;
            let block_number = u64::try_from(block_number).map_err(|_| {
                ChainError::Transport("log block number does not fit u64".to_owned())
            })?;
            let transaction_hash = log
                .get("transactionHash")
                .and_then(Value::as_str)
                .map(|hash| hash.to_ascii_lowercase());

            registrations.push(Registration {
                tx_id,
                block_number,
                transaction_hash,
            });
        }
        Ok(registrations)
    }
}

impl ChainClient for BesuClient {
    fn chain_id(&self) -> u64 {
        self.chain_id
    }

    async fn submit(&self, tx_id: &str) -> Result<SubmitOutcome, ChainError> {
        let tx_bytes = tx_id_bytes(tx_id)?;
        let mut data = selector(b"registerTransaction(bytes32)").to_vec();
        data.extend_from_slice(&tx_bytes);

        match self.send_call(&data).await {
            Ok(hash) => Ok(SubmitOutcome::Submitted { hash }),
            Err(ChainError::Rpc { message, .. })
                if message.contains("AlreadyRegistered")
                    || message.contains("already registered") =>
            {
                if self.is_registered_inner(tx_id).await? {
                    Ok(SubmitOutcome::AlreadyRegistered)
                } else {
                    Err(ChainError::Rpc {
                        method: "eth_sendRawTransaction".to_owned(),
                        code: 0,
                        message,
                    })
                }
            }
            Err(error) => Err(error),
        }
    }

    async fn anchor_checkpoint(
        &self,
        epoch: u64,
        checkpoint_hash: &str,
    ) -> Result<AnchorOutcome, ChainError> {
        let hash = checkpoint_hash_bytes(checkpoint_hash)?;
        let mut data = selector(b"anchorCheckpoint(uint64,bytes32)").to_vec();
        data.extend_from_slice(&abi_uint(epoch as u128));
        data.extend_from_slice(&hash);

        match self.send_call(&data).await {
            Ok(tx_hash) => Ok(AnchorOutcome::Submitted { hash: tx_hash }),
            Err(ChainError::Rpc { message, .. })
                if message.contains("CheckpointAlreadyAnchored")
                    || message.contains("already anchored") =>
            {
                match self.checkpoint_at_inner(epoch).await? {
                    Some(on_chain) if on_chain.eq_ignore_ascii_case(checkpoint_hash) => {
                        Ok(AnchorOutcome::AlreadyAnchored)
                    }
                    Some(on_chain) => Err(ChainError::Rpc {
                        method: "eth_sendRawTransaction".to_owned(),
                        code: 0,
                        message: format!(
                            "epoch {epoch} is anchored to {on_chain}, not the expected checkpoint"
                        ),
                    }),
                    None => Err(ChainError::Rpc {
                        method: "eth_sendRawTransaction".to_owned(),
                        code: 0,
                        message: format!("epoch {epoch} is not anchored despite the revert"),
                    }),
                }
            }
            Err(error) => Err(error),
        }
    }

    async fn checkpoint_at(&self, epoch: u64) -> Result<Option<String>, ChainError> {
        self.checkpoint_at_inner(epoch).await
    }

    async fn last_anchored_epoch(&self) -> Result<u64, ChainError> {
        self.last_anchored_epoch_inner().await
    }

    async fn receipt(&self, hash: &str) -> Result<Option<Receipt>, ChainError> {
        let value = self.rpc("eth_getTransactionReceipt", json!([hash])).await?;
        if value.is_null() {
            return Ok(None);
        }

        let status = quantity(
            value
                .get("status")
                .ok_or_else(|| ChainError::Transport("receipt has no status".to_owned()))?,
            "receipt.status",
        )?;
        let block_number = quantity(
            value
                .get("blockNumber")
                .ok_or_else(|| ChainError::Transport("receipt has no block number".to_owned()))?,
            "receipt.blockNumber",
        )?;
        let transaction_hash = value
            .get("transactionHash")
            .and_then(Value::as_str)
            .unwrap_or(hash)
            .to_owned();

        Ok(Some(Receipt {
            success: status != 0,
            block_number: u64::try_from(block_number).map_err(|_| {
                ChainError::Transport("receipt block number does not fit u64".to_owned())
            })?,
            transaction_hash,
        }))
    }

    async fn head(&self) -> Result<u64, ChainError> {
        let value = self.rpc("eth_blockNumber", json!([])).await?;
        let head = quantity(&value, "eth_blockNumber")?;
        u64::try_from(head)
            .map_err(|_| ChainError::Transport("block number does not fit u64".to_owned()))
    }

    async fn is_registered(&self, tx_id: &str) -> Result<bool, ChainError> {
        self.is_registered_inner(tx_id).await
    }

    async fn registrations(&self) -> Result<Vec<Registration>, ChainError> {
        self.registrations_inner().await
    }
}

/// Keccak topic of `TransactionRegistered(bytes32 indexed,address indexed,uint256)`.
fn transaction_registered_topic() -> String {
    format!(
        "0x{}",
        hex::encode(keccak(b"TransactionRegistered(bytes32,address,uint256)"))
    )
}

fn tx_id_bytes(tx_id: &str) -> Result<[u8; 32], ChainError> {
    if tx_id.len() != 64 || !tx_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ChainError::Config(format!(
            "tx_id `{tx_id}` is not 32-byte lower-case hex"
        )));
    }
    let mut bytes = [0u8; 32];
    hex::decode_to_slice(tx_id, &mut bytes)
        .map_err(|_| ChainError::Config(format!("tx_id `{tx_id}` is not hex")))?;
    Ok(bytes)
}

fn checkpoint_hash_bytes(checkpoint_hash: &str) -> Result<[u8; 32], ChainError> {
    let raw = checkpoint_hash
        .strip_prefix("0x")
        .unwrap_or(checkpoint_hash);
    if raw.len() != 64 || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ChainError::Config(format!(
            "checkpoint hash `{checkpoint_hash}` is not 32-byte hex"
        )));
    }
    let mut bytes = [0u8; 32];
    hex::decode_to_slice(raw, &mut bytes).map_err(|_| {
        ChainError::Config(format!("checkpoint hash `{checkpoint_hash}` is not hex"))
    })?;
    Ok(bytes)
}

/// Parses the single ABI-encoded `bool` word returned by `eth_call`.
///
/// A valid response is exactly `0x` followed by 64 hex digits; anything else
/// is a transport/decoding failure, never silently treated as `false`.
fn parse_bool_word(raw: &str) -> Result<bool, ChainError> {
    let hex = raw.strip_prefix("0x").ok_or_else(|| {
        ChainError::Transport("eth_call result is missing the 0x prefix".to_owned())
    })?;
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ChainError::Transport(
            "eth_call result is not a 32-byte hex word".to_owned(),
        ));
    }
    let bytes = hex::decode(hex)
        .map_err(|_| ChainError::Transport("eth_call result is not hex".to_owned()))?;
    Ok(bytes.iter().any(|byte| *byte != 0))
}

/// ABI-encodes an unsigned integer as one 32-byte word (left padded).
fn abi_uint(value: u128) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[16..].copy_from_slice(&value.to_be_bytes());
    out
}

fn quantity(value: &Value, label: &str) -> Result<u128, ChainError> {
    let raw = value
        .as_str()
        .ok_or_else(|| ChainError::Transport(format!("{label} is not a hex string")))?;
    let raw = raw.strip_prefix("0x").unwrap_or(raw);
    if raw.is_empty() {
        return Ok(0);
    }
    u128::from_str_radix(raw, 16)
        .map_err(|_| ChainError::Transport(format!("{label} is not a hex quantity")))
}

/// Keccak-256, used only for Ethereum wire encoding (EIP-155 and selectors).
/// OFPAY's own hashing stays in `payment-engine`.
fn keccak(bytes: &[u8]) -> [u8; 32] {
    let digest = Keccak256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn selector(signature: &[u8]) -> [u8; 4] {
    let hash = keccak(signature);
    [hash[0], hash[1], hash[2], hash[3]]
}

fn address_of(signer: &SigningKey) -> [u8; 20] {
    let point = signer.verifying_key().to_sec1_point(false);
    let hash = keccak(&point.as_bytes()[1..]);
    let mut address = [0u8; 20];
    address.copy_from_slice(&hash[12..]);
    address
}

/// Inputs of a legacy (type-0) Ethereum transaction. The notary call uses zero
/// value and carries the `bytes32` argument in `data`.
pub struct LegacyTx<'a> {
    pub nonce: u64,
    pub gas_price: u128,
    pub gas_limit: u64,
    pub to: [u8; 20],
    pub value: u128,
    pub data: &'a [u8],
    pub chain_id: u64,
}

/// RLP-encodes and EIP-155-signs one legacy transaction. Returns the raw
/// transaction bytes (without a `0x` prefix).
pub fn sign_legacy(signer: &SigningKey, tx: LegacyTx<'_>) -> Result<Vec<u8>, ChainError> {
    let unsigned = rlp_list(&[
        rlp_uint(tx.nonce as u128),
        rlp_uint(tx.gas_price),
        rlp_uint(tx.gas_limit as u128),
        rlp_bytes(&tx.to),
        rlp_uint(tx.value),
        rlp_bytes(tx.data),
        rlp_uint(tx.chain_id as u128),
        rlp_uint(0),
        rlp_uint(0),
    ]);

    let (signature, recovery_id) = signer.sign_prehash_recoverable(&keccak(&unsigned));
    let signature_bytes = signature.to_bytes();

    let recovery = u128::from(recovery_id.to_byte());
    let v = recovery
        .checked_add(35)
        .and_then(|value| value.checked_add(u128::from(tx.chain_id) * 2))
        .ok_or_else(|| ChainError::Signing("chain id overflow".to_owned()))?;

    Ok(rlp_list(&[
        rlp_uint(tx.nonce as u128),
        rlp_uint(tx.gas_price),
        rlp_uint(tx.gas_limit as u128),
        rlp_bytes(&tx.to),
        rlp_uint(tx.value),
        rlp_bytes(tx.data),
        rlp_uint(v),
        rlp_big(&signature_bytes[..32]),
        rlp_big(&signature_bytes[32..]),
    ]))
}

/// RLP bytes for a big-endian integer of arbitrary width, with leading zeros
/// stripped. `r` and `s` can exceed `u128`, so they cannot go through
/// [`rlp_uint`].
fn rlp_big(bytes: &[u8]) -> Vec<u8> {
    let first = bytes
        .iter()
        .position(|byte| *byte != 0)
        .unwrap_or(bytes.len());
    rlp_bytes(&bytes[first..])
}

fn rlp_uint(value: u128) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let first = bytes
        .iter()
        .position(|byte| *byte != 0)
        .unwrap_or(bytes.len());
    rlp_bytes(&bytes[first..])
}

fn rlp_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 4);
    if bytes.len() == 1 && bytes[0] < 0x80 {
        out.push(bytes[0]);
    } else if bytes.len() <= 55 {
        out.push(0x80 + bytes.len() as u8);
        out.extend_from_slice(bytes);
    } else {
        let len = bytes.len();
        let encoded = len.to_be_bytes();
        let first = encoded
            .iter()
            .position(|byte| *byte != 0)
            .expect("a non-zero length");
        out.push(0xb7 + (encoded.len() - first) as u8);
        out.extend_from_slice(&encoded[first..]);
        out.extend_from_slice(bytes);
    }
    out
}

fn rlp_list(items: &[Vec<u8>]) -> Vec<u8> {
    let payload_len: usize = items.iter().map(Vec::len).sum();
    let mut out = Vec::with_capacity(payload_len + 4);
    if payload_len <= 55 {
        out.push(0xc0 + payload_len as u8);
    } else {
        let encoded = payload_len.to_be_bytes();
        let first = encoded
            .iter()
            .position(|byte| *byte != 0)
            .expect("a non-zero length");
        out.push(0xf7 + (encoded.len() - first) as u8);
        out.extend_from_slice(&encoded[first..]);
    }
    for item in items {
        out.extend_from_slice(item);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signer(hex_key: &str) -> SigningKey {
        let key: [u8; 32] = hex::decode(hex_key)
            .expect("hex key")
            .try_into()
            .expect("32 bytes");
        SigningKey::from_slice(&key).expect("secp256k1 key")
    }

    #[test]
    fn selector_matches_the_well_known_transfer_selector() {
        assert_eq!(
            selector(b"transfer(address,uint256)"),
            [0xa9, 0x05, 0x9c, 0xbb]
        );
    }

    #[test]
    fn address_matches_a_known_private_key() {
        let signer = signer("4c0883a69102937d6231471b5dbb6204fe5129617082792ae468d01a3f362318");
        assert_eq!(
            hex::encode(address_of(&signer)),
            "2c7536e3605d9c16a7a3d7b1898e529396a65c23"
        );
    }

    // EIP-155's reference vector, including the signed transaction bytes.
    #[test]
    fn signs_the_eip155_reference_transaction() {
        let signer = signer("4646464646464646464646464646464646464646464646464646464646464646");
        let mut to = [0u8; 20];
        to.fill(0x35);

        let raw = sign_legacy(
            &signer,
            LegacyTx {
                nonce: 9,
                gas_price: 20_000_000_000,
                gas_limit: 21_000,
                to,
                value: 1_000_000_000_000_000_000,
                data: &[],
                chain_id: 1,
            },
        )
        .expect("signed");

        assert_eq!(
            hex::encode(raw),
            "f86c098504a817c800825208943535353535353535353535353535353535353535880de0b6b3a76400008025a028ef61340bd939bc2195fe537567866003e1a15d3c71ff63e1590620aa636276a067cbe9d8997f761aecb703304b3800ccf555c9f3dc64214b297fb1966a3b6d83"
        );
    }

    #[test]
    fn bool_words_require_an_exact_32_byte_hex_result() {
        let zero = format!("0x{}", "0".repeat(64));
        let one = format!("0x{}01", "0".repeat(62));
        assert!(!parse_bool_word(&zero).expect("zero bool"));
        assert!(parse_bool_word(&one).expect("one bool"));

        for malformed in [
            "0".repeat(64),
            format!("0x{}", "0".repeat(63)),
            format!("0x{}", "0".repeat(64) + "00"),
            format!("0x{}", "g".repeat(64)),
            String::new(),
        ] {
            let error = parse_bool_word(&malformed).expect_err("malformed bool word");
            assert!(matches!(error, ChainError::Transport(_)), "{error}");
        }
    }

    #[test]
    fn rlp_encodes_small_and_long_byte_strings() {
        assert_eq!(rlp_bytes(b""), vec![0x80]);
        assert_eq!(rlp_bytes(&[0x01]), vec![0x01]);
        assert_eq!(rlp_bytes(&[0x80]), vec![0x81, 0x80]);
        assert_eq!(rlp_bytes(&[0u8; 56])[..2], [0xb8, 0x38]);
    }

    fn inline_config(key: &SigningKey, expected_signer: Option<[u8; 20]>) -> ChainConfig {
        let bytes = key.to_bytes();
        ChainConfig {
            rpc_url: "http://127.0.0.1:8545".to_owned(),
            notary: [1u8; 20],
            signer: SignerKeySource::Inline(zeroize::Zeroizing::new(
                bytes.as_slice().try_into().expect("32-byte key"),
            )),
            expected_signer,
            confirmations: 1,
            gas_limit: 100_000,
            audit_interval_secs: 300,
            checkpoint_interval_secs: 900,
        }
    }

    #[tokio::test]
    async fn connect_refuses_remote_plaintext_and_unsupported_rpc_schemes() {
        let key = signer("59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d");

        let mut config = inline_config(&key, None);
        config.rpc_url = "http://rpc.example:8545".to_owned();
        let error = match BesuClient::connect(&config).await {
            Ok(_) => panic!("remote plaintext rpc should be refused"),
            Err(error) => error,
        };
        assert!(matches!(error, ChainError::Config(_)), "{error}");
        assert!(error.to_string().contains("https://"), "{error}");

        config.rpc_url = "ws://127.0.0.1:8545".to_owned();
        let error = match BesuClient::connect(&config).await {
            Ok(_) => panic!("unsupported scheme should be refused"),
            Err(error) => error,
        };
        assert!(matches!(error, ChainError::Config(_)), "{error}");
    }

    #[tokio::test]
    async fn resolves_the_inline_signer_and_enforces_the_expected_address() {
        let key = signer("59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d");
        let address = address_of(&key);

        let loaded = resolve_signer(&inline_config(&key, Some(address)))
            .await
            .expect("matching signer");
        assert_eq!(address_of(&loaded), address);

        let error = resolve_signer(&inline_config(&key, Some([9u8; 20])))
            .await
            .expect_err("mismatched signer");
        assert!(matches!(error, ChainError::Config(_)), "{error}");
        assert!(error.to_string().contains("BACKEND_SIGNER_ADDRESS"));
    }
}
