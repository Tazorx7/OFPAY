//! Database ↔ chain integrity audit (`docs/architecture.md` §4.7).
//!
//! Notarisation is only tamper-*evidence* if someone actually looks. The chain
//! stores `tx_id → true` and nothing else, so there is exactly one fact to
//! check in each direction:
//!
//! - **DB → chain:** every `RECONCILED` transaction must have a `confirmed`
//!   `blockchain_records` row whose block and transaction hash agree with a
//!   `TransactionRegistered` log on the notary.
//! - **chain → DB:** every registration the notary emitted must belong to a
//!   transaction the backend knows and has not parked on a terminal state.
//!   A `BLOCKCHAIN_SUBMISSION` claim is in flight and expected, so it is not a
//!   finding.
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

/// One discrepancy between the database and the notary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditFinding {
    /// Machine-readable kind; one of the `*_` constants in this module.
    pub kind: &'static str,
    pub tx_id: String,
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
    pub findings: Vec<AuditFinding>,
}

struct DbRow {
    state: String,
    chain_status: Option<String>,
    block_number: Option<i64>,
    tx_hash: Option<String>,
}

/// Diffs every durable transaction/record row against the notary's retained
/// `TransactionRegistered` logs. Read-only; safe to run on a timer.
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
            findings.push(AuditFinding {
                kind: RECONCILED_WITHOUT_CONFIRMED_RECORD,
                tx_id: tx_id.clone(),
                state: Some(db.state.clone()),
                chain_status: db.chain_status.clone(),
                db_block_number: db.block_number,
                chain_block_number: None,
                db_tx_hash: db.tx_hash.clone(),
                chain_tx_hash: None,
            });
        } else if db.chain_status.as_deref() == Some("confirmed") && db.state != "RECONCILED" {
            findings.push(AuditFinding {
                kind: CONFIRMED_RECORD_NOT_RECONCILED,
                tx_id: tx_id.clone(),
                state: Some(db.state.clone()),
                chain_status: db.chain_status.clone(),
                db_block_number: db.block_number,
                chain_block_number: None,
                db_tx_hash: db.tx_hash.clone(),
                chain_tx_hash: None,
            });
        } else if db.state == "RECONCILED" {
            match registrations.get(&tx_id) {
                None => findings.push(AuditFinding {
                    kind: CONFIRMED_NOT_ON_CHAIN,
                    tx_id: tx_id.clone(),
                    state: Some(db.state.clone()),
                    chain_status: db.chain_status.clone(),
                    db_block_number: db.block_number,
                    chain_block_number: None,
                    db_tx_hash: db.tx_hash.clone(),
                    chain_tx_hash: None,
                }),
                Some(registration) => {
                    let block_mismatch = db.block_number.is_some_and(|block_number| {
                        u64::try_from(block_number).ok() != Some(registration.block_number)
                    });
                    if block_mismatch {
                        findings.push(AuditFinding {
                            kind: BLOCK_MISMATCH,
                            tx_id: tx_id.clone(),
                            state: Some(db.state.clone()),
                            chain_status: db.chain_status.clone(),
                            db_block_number: db.block_number,
                            chain_block_number: Some(registration.block_number),
                            db_tx_hash: db.tx_hash.clone(),
                            chain_tx_hash: registration.transaction_hash.clone(),
                        });
                    }
                    let hash_mismatch = match (&db.tx_hash, &registration.transaction_hash) {
                        (Some(db_hash), Some(chain_hash)) => {
                            !db_hash.eq_ignore_ascii_case(chain_hash)
                        }
                        _ => false,
                    };
                    if hash_mismatch {
                        findings.push(AuditFinding {
                            kind: HASH_MISMATCH,
                            tx_id: tx_id.clone(),
                            state: Some(db.state.clone()),
                            chain_status: db.chain_status.clone(),
                            db_block_number: db.block_number,
                            chain_block_number: Some(registration.block_number),
                            db_tx_hash: db.tx_hash.clone(),
                            chain_tx_hash: registration.transaction_hash.clone(),
                        });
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
                tx_id: tx_id.clone(),
                state: None,
                chain_status: None,
                db_block_number: None,
                chain_block_number: Some(registration.block_number),
                db_tx_hash: None,
                chain_tx_hash: registration.transaction_hash.clone(),
            }),
            Some(db) if db.state == "RECONCILED" || db.state == "BLOCKCHAIN_SUBMISSION" => {}
            Some(db) => findings.push(AuditFinding {
                kind: CHAIN_REGISTRATION_UNSETTLED,
                tx_id: tx_id.clone(),
                state: Some(db.state.clone()),
                chain_status: db.chain_status.clone(),
                db_block_number: db.block_number,
                chain_block_number: Some(registration.block_number),
                db_tx_hash: db.tx_hash.clone(),
                chain_tx_hash: registration.transaction_hash.clone(),
            }),
        }
    }

    findings.sort_by(|left, right| {
        left.tx_id
            .cmp(&right.tx_id)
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
        findings,
    })
}
