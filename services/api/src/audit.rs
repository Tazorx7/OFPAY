//! Database ↔ chain integrity audit (`docs/architecture.md` §4.7).
//!
//! Notarisation is only tamper-*evidence* if someone actually looks. The chain
//! stores `tx_id → true` and checkpoint anchors, so there are three facts to
//! check:
//!
//! - **DB → chain:** every `RECONCILED` transaction must have a `confirmed`
//!   `blockchain_records` row whose block and transaction hash agree with a
//!   `TransactionRegistered` log on the notary.
//! - **chain → DB:** every registration the notary emitted must belong to a
//!   transaction the backend knows and has not parked on a terminal state.
//!   A `BLOCKCHAIN_SUBMISSION` claim is in flight and expected, so it is not a
//!   finding.
//! - **checkpoints:** every anchored checkpoint must hash to its stored payload,
//!   be present on the notary, link to the previous anchor, and still contain
//!   only confirmed, reconciled transactions.
//!
//! The audit is read-only. [`crate::chain::run`] runs it on a timer and logs
//! findings; `GET /blockchain/audit` returns the same report to an app admin.
//! A pruned node only returns its retained log window, so run the audit against
//! a node that keeps the full history.

use std::collections::HashMap;

use serde::Serialize;
use sqlx_core::row::Row;
use sqlx_postgres::PgPool;

use crate::chain::{ChainClient, ChainError, Registration};
use crate::checkpoint::{CheckpointRow, COLUMNS};

/// A reconciled transaction has no `confirmed` durable chain record.
pub const RECONCILED_WITHOUT_CONFIRMED_RECORD: &str = "reconciled_without_confirmed_record";
/// A `confirmed` chain record belongs to a transaction that is not reconciled.
pub const CONFIRMED_RECORD_NOT_RECONCILED: &str = "confirmed_record_not_reconciled";
/// The database says confirmed but the notary has no registration for `tx_id`.
pub const CONFIRMED_NOT_ON_CHAIN: &str = "confirmed_not_on_chain";
/// The recorded block number differs from the on-chain registration block.
pub const BLOCK_MISMATCH: &str = "block_mismatch";
/// The recorded chain transaction hash differs from the on-chain registration.
pub const HASH_MISMATCH: &str = "hash_mismatch";
/// The notary registered a `tx_id` the backend does not know.
pub const CHAIN_REGISTRATION_UNKNOWN: &str = "chain_registration_unknown";
/// The notary registered a `tx_id` whose DB state is terminal but not settled.
pub const CHAIN_REGISTRATION_UNSETTLED: &str = "chain_registration_unsettled";
/// An anchored checkpoint no longer hashes (or roots) to its stored payload.
pub const CHECKPOINT_HASH_MISMATCH: &str = "checkpoint_hash_mismatch";
/// An anchored checkpoint is missing from the notary or holds a different hash.
pub const CHECKPOINT_NOT_ON_CHAIN: &str = "checkpoint_not_on_chain";
/// A `tx_id` committed by an anchored checkpoint is no longer confirmed.
pub const CHECKPOINT_ENTRY_UNSETTLED: &str = "checkpoint_entry_unsettled";
/// An anchored checkpoint does not link to the previous anchor.
pub const CHECKPOINT_CHAIN_BROKEN: &str = "checkpoint_chain_broken";

/// One discrepancy between the database and the notary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditFinding {
    /// Machine-readable kind; one of the `*_` constants in this module.
    pub kind: &'static str,
    /// Set for transaction-level findings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tx_id: Option<String>,
    /// Set for checkpoint-level findings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub epoch: Option<i64>,
    /// Transaction state from Postgres, when the row exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// `blockchain_records.status`, when the row exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub db_block_number: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain_block_number: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub db_tx_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain_tx_hash: Option<String>,
    /// Human-readable explanation for checkpoint findings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Summary of one audit pass. `ok` is true only when `findings` is empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditReport {
    pub ok: bool,
    pub chain_id: u64,
    pub checked_at_block: u64,
    pub transactions: u64,
    pub reconciled: u64,
    pub confirmed_records: u64,
    pub chain_registrations: u64,
    /// Number of anchored checkpoints that were verified.
    pub checkpoints: u64,
    /// Highest anchored epoch, or `0` when there is no anchor.
    pub last_checkpoint_epoch: i64,
    pub findings: Vec<AuditFinding>,
}

struct DbRow {
    state: String,
    chain_status: Option<String>,
    block_number: Option<i64>,
    tx_hash: Option<String>,
}

fn tx_finding(
    kind: &'static str,
    tx_id: &str,
    db: &DbRow,
    chain_block_number: Option<u64>,
    chain_tx_hash: Option<String>,
) -> AuditFinding {
    AuditFinding {
        kind,
        tx_id: Some(tx_id.to_owned()),
        epoch: None,
        state: Some(db.state.clone()),
        chain_status: db.chain_status.clone(),
        db_block_number: db.block_number,
        chain_block_number,
        db_tx_hash: db.tx_hash.clone(),
        chain_tx_hash,
        detail: None,
    }
}

/// Diffs every durable transaction/record row against the notary's retained
/// logs, then verifies the anchored checkpoints. Read-only; safe to run on a
/// timer.
pub async fn audit<C: ChainClient>(pool: &PgPool, client: &C) -> Result<AuditReport, ChainError> {
    let head = client.head().await?;
    let mut registrations: HashMap<String, Registration> = HashMap::new();
    for registration in client.registrations().await? {
        registrations.insert(registration.tx_id.clone(), registration);
    }

    let rows = sqlx_core::query::query(
        "SELECT t.tx_id, t.state, r.status AS chain_status, \
                r.block_number, r.blockchain_tx_hash \
         FROM transactions t \
         LEFT JOIN blockchain_records r ON r.tx_id = t.tx_id",
    )
    .fetch_all(pool)
    .await?;

    let mut by_id: HashMap<String, DbRow> = HashMap::with_capacity(rows.len());
    let mut findings = Vec::new();
    let mut reconciled = 0u64;
    let mut confirmed_records = 0u64;

    for row in &rows {
        let tx_id: String = row.try_get("tx_id")?;
        let db = DbRow {
            state: row.try_get("state")?,
            chain_status: row.try_get("chain_status")?,
            block_number: row.try_get("block_number")?,
            tx_hash: row.try_get("blockchain_tx_hash")?,
        };

        if db.state == "RECONCILED" {
            reconciled += 1;
        }
        if db.chain_status.as_deref() == Some("confirmed") {
            confirmed_records += 1;
        }

        // A confirmed record and a RECONCILED transaction are written in the
        // same DB transaction, so a half-state is a tamper/integrity signal.
        if db.state == "RECONCILED" && db.chain_status.as_deref() != Some("confirmed") {
            findings.push(tx_finding(
                RECONCILED_WITHOUT_CONFIRMED_RECORD,
                &tx_id,
                &db,
                None,
                None,
            ));
        } else if db.chain_status.as_deref() == Some("confirmed") && db.state != "RECONCILED" {
            findings.push(tx_finding(
                CONFIRMED_RECORD_NOT_RECONCILED,
                &tx_id,
                &db,
                None,
                None,
            ));
        } else if db.state == "RECONCILED" {
            match registrations.get(&tx_id) {
                None => findings.push(tx_finding(CONFIRMED_NOT_ON_CHAIN, &tx_id, &db, None, None)),
                Some(registration) => {
                    let block_mismatch = db.block_number.is_some_and(|block_number| {
                        u64::try_from(block_number).ok() != Some(registration.block_number)
                    });
                    if block_mismatch {
                        findings.push(tx_finding(
                            BLOCK_MISMATCH,
                            &tx_id,
                            &db,
                            Some(registration.block_number),
                            registration.transaction_hash.clone(),
                        ));
                    }
                    let hash_mismatch = match (&db.tx_hash, &registration.transaction_hash) {
                        (Some(db_hash), Some(chain_hash)) => {
                            !db_hash.eq_ignore_ascii_case(chain_hash)
                        }
                        _ => false,
                    };
                    if hash_mismatch {
                        findings.push(tx_finding(
                            HASH_MISMATCH,
                            &tx_id,
                            &db,
                            Some(registration.block_number),
                            registration.transaction_hash.clone(),
                        ));
                    }
                }
            }
        }

        by_id.insert(tx_id, db);
    }

    // Chain → DB: every retained registration must be known and not parked on
    // a terminal state. In-flight submissions settle on a later tick.
    for (tx_id, registration) in &registrations {
        match by_id.get(tx_id) {
            None => findings.push(AuditFinding {
                kind: CHAIN_REGISTRATION_UNKNOWN,
                tx_id: Some(tx_id.clone()),
                epoch: None,
                state: None,
                chain_status: None,
                db_block_number: None,
                chain_block_number: Some(registration.block_number),
                db_tx_hash: None,
                chain_tx_hash: registration.transaction_hash.clone(),
                detail: None,
            }),
            Some(db) if db.state == "RECONCILED" || db.state == "BLOCKCHAIN_SUBMISSION" => {}
            Some(db) => findings.push(tx_finding(
                CHAIN_REGISTRATION_UNSETTLED,
                tx_id,
                db,
                Some(registration.block_number),
                registration.transaction_hash.clone(),
            )),
        }
    }

    // Checkpoint anchors: re-derive the payload, read the notary and confirm
    // that every committed transaction is still settled.
    let checkpoint_sql = format!(
        "SELECT {COLUMNS} FROM chain_checkpoints \
         WHERE status = 'anchored' ORDER BY epoch"
    );
    let checkpoint_rows = sqlx_core::query::query(&checkpoint_sql)
        .fetch_all(pool)
        .await?;

    let mut checkpoints = 0u64;
    let mut last_checkpoint_epoch = 0i64;
    let mut expected_previous: Option<String> = None;
    for row in &checkpoint_rows {
        let row = CheckpointRow::from_row(row)?;
        checkpoints += 1;
        last_checkpoint_epoch = last_checkpoint_epoch.max(row.epoch);

        match row.recompute() {
            Ok((root, hash)) => {
                if root != row.root || hash != row.checkpoint_hash {
                    findings.push(AuditFinding {
                        kind: CHECKPOINT_HASH_MISMATCH,
                        tx_id: None,
                        epoch: Some(row.epoch),
                        state: None,
                        chain_status: None,
                        db_block_number: None,
                        chain_block_number: None,
                        db_tx_hash: Some(row.checkpoint_hash.clone()),
                        chain_tx_hash: Some(hash.clone()),
                        detail: Some(format!(
                            "stored root {} (computed {root}); stored hash {} (computed {hash})",
                            row.root, row.checkpoint_hash
                        )),
                    });
                }
            }
            Err(error) => findings.push(AuditFinding {
                kind: CHECKPOINT_HASH_MISMATCH,
                tx_id: None,
                epoch: Some(row.epoch),
                state: None,
                chain_status: None,
                db_block_number: None,
                chain_block_number: None,
                db_tx_hash: Some(row.checkpoint_hash.clone()),
                chain_tx_hash: None,
                detail: Some(error.to_string()),
            }),
        }

        match client.checkpoint_at(row.epoch as u64).await? {
            Some(on_chain) if on_chain.eq_ignore_ascii_case(&row.checkpoint_hash) => {}
            Some(on_chain) => findings.push(AuditFinding {
                kind: CHECKPOINT_NOT_ON_CHAIN,
                tx_id: None,
                epoch: Some(row.epoch),
                state: None,
                chain_status: None,
                db_block_number: None,
                chain_block_number: None,
                db_tx_hash: Some(row.checkpoint_hash.clone()),
                chain_tx_hash: Some(on_chain),
                detail: Some("the notary holds a different checkpoint for this epoch".to_owned()),
            }),
            None => findings.push(AuditFinding {
                kind: CHECKPOINT_NOT_ON_CHAIN,
                tx_id: None,
                epoch: Some(row.epoch),
                state: None,
                chain_status: None,
                db_block_number: None,
                chain_block_number: None,
                db_tx_hash: Some(row.checkpoint_hash.clone()),
                chain_tx_hash: None,
                detail: Some("the notary has no checkpoint for this epoch".to_owned()),
            }),
        }

        if row.previous_hash != expected_previous {
            findings.push(AuditFinding {
                kind: CHECKPOINT_CHAIN_BROKEN,
                tx_id: None,
                epoch: Some(row.epoch),
                state: None,
                chain_status: None,
                db_block_number: None,
                chain_block_number: None,
                db_tx_hash: row.previous_hash.clone(),
                chain_tx_hash: expected_previous.clone(),
                detail: Some(
                    "previous_hash does not match the preceding anchored checkpoint".to_owned(),
                ),
            });
        }
        expected_previous = Some(row.checkpoint_hash.clone());

        for tx_id in &row.registrations {
            let settled = by_id.get(tx_id).is_some_and(|db| {
                db.state == "RECONCILED" && db.chain_status.as_deref() == Some("confirmed")
            });
            if !settled {
                let db = by_id.get(tx_id);
                findings.push(AuditFinding {
                    kind: CHECKPOINT_ENTRY_UNSETTLED,
                    tx_id: Some(tx_id.clone()),
                    epoch: Some(row.epoch),
                    state: db.map(|db| db.state.clone()),
                    chain_status: db.and_then(|db| db.chain_status.clone()),
                    db_block_number: db.and_then(|db| db.block_number),
                    chain_block_number: None,
                    db_tx_hash: db.and_then(|db| db.tx_hash.clone()),
                    chain_tx_hash: None,
                    detail: Some(
                        "the checkpoint committed this tx_id but it is no longer confirmed"
                            .to_owned(),
                    ),
                });
            }
        }
    }

    findings.sort_by(|left, right| {
        left.epoch
            .cmp(&right.epoch)
            .then_with(|| left.tx_id.cmp(&right.tx_id))
            .then_with(|| left.kind.cmp(right.kind))
    });

    Ok(AuditReport {
        ok: findings.is_empty(),
        chain_id: client.chain_id(),
        checked_at_block: head,
        transactions: rows.len() as u64,
        reconciled,
        confirmed_records,
        chain_registrations: registrations.len() as u64,
        checkpoints,
        last_checkpoint_epoch,
        findings,
    })
}
