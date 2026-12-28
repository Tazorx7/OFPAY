//! Chain worker, settlement and chain-status integration tests.
//!
//! Requires `DATABASE_URL`. The worker is driven through a mock [`ChainClient`],
//! so no Besu node is needed. Tests share a database, so a global async mutex
//! serialises the tests that make outbox rows due.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt as _;
use ofpay_api::chain::{
    AnchorOutcome, BesuClient, ChainClient, ChainError, Receipt, Registration, SubmitOutcome,
};
use ofpay_api::config::{ChainConfig, SignerKeySource};
use ofpay_api::{app, AppState, Config};
use rand::RngCore;
use serde_json::{json, Value};
use sqlx_core::row::Row;
use sqlx_postgres::{PgPool, PgPoolOptions};
use tower::ServiceExt as _;
use uuid::Uuid;

/// Derives the mock's chain hash from the (random) `tx_id`, so records never
/// collide across tests or across runs against the shared test database.
fn hash_for(tx_id: &str) -> String {
    format!("0x{tx_id}")
}

async fn pool() -> PgPool {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("error"))
        .try_init();
    let url = std::env::var("DATABASE_URL")
        .expect("DATABASE_URL must be set to run the API integration tests");
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .expect("connect to Postgres");
    ofpay_api::db::migrate(&pool)
        .await
        .expect("apply migrations");
    // The worker scans the whole outbox, so every run must start without rows
    // left behind by an earlier run of this shared test database. Every test
    // holds `CHAIN_LOCK`, so this truncation is serialised and cannot race a
    // sibling test's seeded rows. Truncating `transactions` cascades to the
    // whole chain graph (outbox, records, reviews, events).
    sqlx_core::query::query("TRUNCATE TABLE transactions, chain_checkpoints CASCADE")
        .execute(&pool)
        .await
        .expect("reset chain tables");
    pool
}

fn test_config() -> Config {
    Config {
        bind: "127.0.0.1:0".to_owned(),
        database_url: "unused-in-tests".to_owned(),
        allowance_cap_minor: 10_000,
        wallet_seed_minor: 500_000,
        contest_window_secs: 300,
        session_ttl_secs: 86_400,
        challenge_ttl_secs: 300,
        allowance_ttl_secs: 1_800,
        issuer_seed: None,
        issuer_keys: Vec::new(),
        chain_context: "ofpay-devnet".to_owned(),
        max_sync_batch: 100,
        initial_admins: Vec::new(),
        chain: None,
    }
}

/// The worker scans the shared outbox; running these tests concurrently would
/// let one test submit another's rows.
static CHAIN_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();

async fn chain_guard() -> tokio::sync::MutexGuard<'static, ()> {
    CHAIN_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}

fn phone() -> String {
    let value = Uuid::new_v4().as_u128() % 1_000_000_000;
    format!("+233{value:09}")
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes
}

fn random_tx_id() -> String {
    hex::encode(random_bytes::<32>())
}

async fn seed_actor(pool: &PgPool, available_minor: i64, reserved_minor: i64) -> (Uuid, Uuid) {
    let user_id = Uuid::new_v4();
    let wallet_id = Uuid::new_v4();
    sqlx_core::query::query(
        "INSERT INTO users (id, phone_e164, password_hash) VALUES ($1, $2, 'test')",
    )
    .bind(user_id)
    .bind(phone())
    .execute(pool)
    .await
    .expect("insert user");
    sqlx_core::query::query(
        "INSERT INTO wallets (id, user_id, available_minor, reserved_minor) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(wallet_id)
    .bind(user_id)
    .bind(available_minor)
    .bind(reserved_minor)
    .execute(pool)
    .await
    .expect("insert wallet");
    (user_id, wallet_id)
}

/// Creates a due outbox row for an accepted 3,000-pesewa payment.
async fn seed_transaction(
    pool: &PgPool,
    sender_user: Uuid,
    sender_wallet: Uuid,
    recipient_wallet: Uuid,
    amount_minor: i64,
) -> String {
    let device_id = Uuid::new_v4();
    let key_id = random_bytes::<8>();
    let public_key = random_bytes::<32>();
    let allowance_id = Uuid::new_v4();
    let tx_id = random_tx_id();
    let tx_bytes = hex::decode(&tx_id).expect("tx id hex");
    let now = chrono::Utc::now().timestamp();

    sqlx_core::query::query("INSERT INTO devices (id, user_id) VALUES ($1, $2)")
        .bind(device_id)
        .bind(sender_user)
        .execute(pool)
        .await
        .expect("insert device");

    sqlx_core::query::query(
        "INSERT INTO device_public_keys (key_id, device_id, public_key) VALUES ($1, $2, $3)",
    )
    .bind(key_id.as_slice())
    .bind(device_id)
    .bind(public_key.as_slice())
    .execute(pool)
    .await
    .expect("insert key");

    sqlx_core::query::query(
        "INSERT INTO offline_allowances \
         (allowance_id, nonce, wallet_id, device_id, key_id, issuer_key_id, \
          max_amount_minor, consumed_minor, mode, not_before, expires_at, signature) \
         VALUES ($1, $2, $3, $4, $5, $6, 5000, $7, 'multi_spend', $8, $9, $10)",
    )
    .bind(allowance_id)
    .bind(random_bytes::<32>().as_slice())
    .bind(sender_wallet)
    .bind(device_id)
    .bind(key_id.as_slice())
    .bind(random_bytes::<8>().as_slice())
    .bind(amount_minor)
    .bind(now - 60)
    .bind(now + 1_800)
    .bind([0u8; 64].as_slice())
    .execute(pool)
    .await
    .expect("insert allowance");

    sqlx_core::query::query(
        "INSERT INTO transactions \
         (tx_id, payload_hash, batch_id, allowance_id, sender_wallet_id, \
          recipient_wallet_id, sender_device_id, sender_key_id, amount_minor, \
          counter, created_at_device, payment_expires_at, state) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 1, $10, $11, \
                 'BLOCKCHAIN_SUBMISSION')",
    )
    .bind(&tx_id)
    .bind(tx_bytes.as_slice())
    .bind(Uuid::new_v4())
    .bind(allowance_id)
    .bind(sender_wallet)
    .bind(recipient_wallet)
    .bind(device_id)
    .bind(key_id.as_slice())
    .bind(amount_minor)
    .bind(now)
    .bind(now + 1_800)
    .execute(pool)
    .await
    .expect("insert transaction");

    sqlx_core::query::query(
        "INSERT INTO blockchain_outbox (tx_id, status, held_until) VALUES ($1, 'held', $2)",
    )
    .bind(&tx_id)
    .bind(now - 1)
    .execute(pool)
    .await
    .expect("insert outbox");

    tx_id
}

async fn force_due(pool: &PgPool, tx_id: &str) {
    sqlx_core::query::query(
        "UPDATE blockchain_outbox \
         SET next_attempt_at = now() - interval '1 second', locked_at = NULL \
         WHERE tx_id = $1",
    )
    .bind(tx_id)
    .execute(pool)
    .await
    .expect("force outbox row due");
}

async fn wallet(pool: &PgPool, wallet_id: Uuid) -> (i64, i64) {
    let row = sqlx_core::query::query(
        "SELECT available_minor, reserved_minor FROM wallets WHERE id = $1",
    )
    .bind(wallet_id)
    .fetch_one(pool)
    .await
    .expect("wallet");
    (row.get("available_minor"), row.get("reserved_minor"))
}

async fn outbox(pool: &PgPool, tx_id: &str) -> (String, i32) {
    let row =
        sqlx_core::query::query("SELECT status, attempts FROM blockchain_outbox WHERE tx_id = $1")
            .bind(tx_id)
            .fetch_one(pool)
            .await
            .expect("outbox");
    (row.get("status"), row.get("attempts"))
}

async fn transaction_state(pool: &PgPool, tx_id: &str) -> (String, Option<String>) {
    let row =
        sqlx_core::query::query("SELECT state, failure_code FROM transactions WHERE tx_id = $1")
            .bind(tx_id)
            .fetch_one(pool)
            .await
            .expect("transaction");
    (row.get("state"), row.get("failure_code"))
}

async fn event_count(pool: &PgPool, tx_id: &str, event_type: &str) -> i64 {
    sqlx_core::query::query(
        "SELECT count(*) AS n FROM reconciliation_events \
         WHERE tx_id = $1 AND event_type = $2",
    )
    .bind(tx_id)
    .bind(event_type)
    .fetch_one(pool)
    .await
    .expect("events")
    .get("n")
}

#[derive(Debug)]
enum SubmitStep {
    Ok(String),
    Already,
    Err(String),
}

#[derive(Debug)]
enum AnchorStep {
    Ok(String),
    Already,
    Err(String),
}

#[derive(Default)]
struct MockChain {
    submits: Mutex<VecDeque<SubmitStep>>,
    receipts: Mutex<VecDeque<Option<Receipt>>>,
    heads: Mutex<VecDeque<u64>>,
    registered: Mutex<VecDeque<bool>>,
    registered_error: Mutex<Option<String>>,
    registrations: Mutex<VecDeque<Vec<Registration>>>,
    anchors: Mutex<VecDeque<AnchorStep>>,
    /// Anchored checkpoints by epoch; shared by `checkpoint_at`,
    /// `last_anchored_epoch` and the audit.
    checkpoints: Mutex<BTreeMap<u64, String>>,
}

impl MockChain {
    fn new(submits: Vec<SubmitStep>) -> Self {
        Self {
            submits: Mutex::new(submits.into()),
            ..Self::default()
        }
    }

    fn with_receipts(mut self, receipts: Vec<Option<Receipt>>) -> Self {
        self.receipts = Mutex::new(receipts.into());
        self
    }

    fn with_heads(mut self, heads: Vec<u64>) -> Self {
        self.heads = Mutex::new(heads.into());
        self
    }

    fn with_registered_error(mut self, message: &str) -> Self {
        self.registered_error = Mutex::new(Some(message.to_owned()));
        self
    }

    fn with_registrations(mut self, registrations: Vec<Vec<Registration>>) -> Self {
        self.registrations = Mutex::new(registrations.into());
        self
    }

    fn with_checkpoints(self, checkpoints: Vec<(u64, String)>) -> Self {
        *self.checkpoints.lock().expect("mock checkpoints") = checkpoints.into_iter().collect();
        self
    }

    fn push_receipt(&self, receipt: Option<Receipt>) {
        self.receipts
            .lock()
            .expect("mock receipts")
            .push_back(receipt);
    }

    fn checkpoint_hash(&self, epoch: u64) -> Option<String> {
        self.checkpoints
            .lock()
            .expect("mock checkpoints")
            .get(&epoch)
            .cloned()
    }
}

impl ChainClient for MockChain {
    fn chain_id(&self) -> u64 {
        1337
    }

    async fn submit(&self, tx_id: &str) -> Result<SubmitOutcome, ChainError> {
        match self
            .submits
            .lock()
            .expect("mock submits")
            .pop_front()
            .unwrap_or_else(|| SubmitStep::Ok(hash_for(tx_id)))
        {
            SubmitStep::Ok(hash) => Ok(SubmitOutcome::Submitted { hash }),
            SubmitStep::Already => Ok(SubmitOutcome::AlreadyRegistered),
            SubmitStep::Err(message) => Err(ChainError::Transport(message)),
        }
    }

    async fn receipt(&self, hash: &str) -> Result<Option<Receipt>, ChainError> {
        Ok(self
            .receipts
            .lock()
            .expect("mock receipts")
            .pop_front()
            .flatten()
            .map(|mut receipt| {
                receipt.transaction_hash = hash.to_owned();
                receipt
            }))
    }

    async fn head(&self) -> Result<u64, ChainError> {
        Ok(self
            .heads
            .lock()
            .expect("mock heads")
            .pop_front()
            .unwrap_or(100))
    }

    async fn is_registered(&self, _tx_id: &str) -> Result<bool, ChainError> {
        if let Some(message) = self
            .registered_error
            .lock()
            .expect("mock registered error")
            .take()
        {
            return Err(ChainError::Transport(message));
        }
        Ok(self
            .registered
            .lock()
            .expect("mock registered")
            .pop_front()
            .unwrap_or(false))
    }

    async fn registrations(&self) -> Result<Vec<Registration>, ChainError> {
        Ok(self
            .registrations
            .lock()
            .expect("mock registrations")
            .pop_front()
            .unwrap_or_default())
    }

    async fn anchor_checkpoint(
        &self,
        epoch: u64,
        checkpoint_hash: &str,
    ) -> Result<AnchorOutcome, ChainError> {
        match self
            .anchors
            .lock()
            .expect("mock anchors")
            .pop_front()
            .unwrap_or_else(|| {
                // Distinct per epoch, like a real transaction hash.
                AnchorStep::Ok(format!("0x{}", hex::encode([epoch as u8; 32])))
            }) {
            AnchorStep::Ok(hash) => {
                self.checkpoints
                    .lock()
                    .expect("mock checkpoints")
                    .insert(epoch, checkpoint_hash.to_owned());
                Ok(AnchorOutcome::Submitted { hash })
            }
            AnchorStep::Already => {
                // The epoch is already on-chain; record the hash the chain
                // would hold so `checkpoint_at`/audit see a consistent state.
                self.checkpoints
                    .lock()
                    .expect("mock checkpoints")
                    .insert(epoch, checkpoint_hash.to_owned());
                Ok(AnchorOutcome::AlreadyAnchored)
            }
            AnchorStep::Err(message) => Err(ChainError::Transport(message)),
        }
    }

    async fn checkpoint_at(&self, epoch: u64) -> Result<Option<String>, ChainError> {
        Ok(self.checkpoint_hash(epoch))
    }

    async fn last_anchored_epoch(&self) -> Result<u64, ChainError> {
        Ok(self
            .checkpoints
            .lock()
            .expect("mock checkpoints")
            .keys()
            .next_back()
            .copied()
            .unwrap_or(0))
    }
}

fn receipt(success: bool, block_number: u64) -> Receipt {
    Receipt {
        success,
        block_number,
        transaction_hash: String::new(),
    }
}

#[tokio::test]
async fn submits_then_settles_and_moves_reserve_to_recipient() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (sender_user, sender_wallet) = seed_actor(&pool, 495_000, 5_000).await;
    let (_, recipient_wallet) = seed_actor(&pool, 500_000, 0).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;

    let mock = MockChain::new(vec![SubmitStep::Ok(hash_for(&tx_id))])
        .with_receipts(vec![Some(receipt(true, 42))])
        .with_heads(vec![42]);

    assert_eq!(
        ofpay_api::chain::run_once(&pool, &mock, 1, 10)
            .await
            .expect("submit tick"),
        1
    );
    assert_eq!(outbox(&pool, &tx_id).await, ("submitted".to_owned(), 1));
    assert_eq!(wallet(&pool, sender_wallet).await, (495_000, 5_000));
    assert_eq!(event_count(&pool, &tx_id, "chain_submitted").await, 1);

    let record = sqlx_core::query::query(
        "SELECT status, blockchain_tx_hash FROM blockchain_records WHERE tx_id = $1",
    )
    .bind(&tx_id)
    .fetch_one(&pool)
    .await
    .expect("chain record");
    assert_eq!(record.get::<String, _>("status"), "submitted");
    assert_eq!(
        record.get::<String, _>("blockchain_tx_hash"),
        hash_for(&tx_id)
    );

    force_due(&pool, &tx_id).await;
    assert_eq!(
        ofpay_api::chain::run_once(&pool, &mock, 1, 10)
            .await
            .expect("receipt tick"),
        1
    );

    assert_eq!(outbox(&pool, &tx_id).await, ("confirmed".to_owned(), 1));
    assert_eq!(
        transaction_state(&pool, &tx_id).await,
        ("RECONCILED".to_owned(), None)
    );
    assert_eq!(wallet(&pool, sender_wallet).await, (495_000, 2_000));
    assert_eq!(wallet(&pool, recipient_wallet).await, (503_000, 0));
    assert_eq!(event_count(&pool, &tx_id, "chain_confirmed").await, 1);
    assert_eq!(event_count(&pool, &tx_id, "wallet_settled").await, 1);

    let record = sqlx_core::query::query(
        "SELECT status, block_number, confirmed_at IS NOT NULL AS confirmed \
         FROM blockchain_records WHERE tx_id = $1",
    )
    .bind(&tx_id)
    .fetch_one(&pool)
    .await
    .expect("chain record");
    assert_eq!(record.get::<String, _>("status"), "confirmed");
    assert_eq!(record.get::<i64, _>("block_number"), 42);
    assert!(record.get::<bool, _>("confirmed"));

    // A second tick cannot settle or move money twice.
    force_due(&pool, &tx_id).await;
    let _ = ofpay_api::chain::run_once(&pool, &mock, 1, 10)
        .await
        .expect("idempotent tick");
    assert_eq!(wallet(&pool, sender_wallet).await, (495_000, 2_000));
    assert_eq!(wallet(&pool, recipient_wallet).await, (503_000, 0));
}

#[tokio::test]
async fn waits_for_the_configured_confirmation_depth() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (sender_user, sender_wallet) = seed_actor(&pool, 495_000, 5_000).await;
    let (_, recipient_wallet) = seed_actor(&pool, 500_000, 0).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;

    let mock = MockChain::new(vec![SubmitStep::Ok(hash_for(&tx_id))])
        .with_receipts(vec![Some(receipt(true, 42)), Some(receipt(true, 42))])
        .with_heads(vec![42, 44]);

    ofpay_api::chain::run_once(&pool, &mock, 3, 10)
        .await
        .expect("submit tick");
    force_due(&pool, &tx_id).await;
    ofpay_api::chain::run_once(&pool, &mock, 3, 10)
        .await
        .expect("short confirmation tick");

    assert_eq!(outbox(&pool, &tx_id).await.0, "confirming");
    assert_eq!(
        transaction_state(&pool, &tx_id).await.0,
        "BLOCKCHAIN_SUBMISSION"
    );
    assert_eq!(wallet(&pool, sender_wallet).await, (495_000, 5_000));

    force_due(&pool, &tx_id).await;
    ofpay_api::chain::run_once(&pool, &mock, 3, 10)
        .await
        .expect("confirmed tick");

    assert_eq!(outbox(&pool, &tx_id).await.0, "confirmed");
    assert_eq!(transaction_state(&pool, &tx_id).await.0, "RECONCILED");
    assert_eq!(wallet(&pool, sender_wallet).await, (495_000, 2_000));
    assert_eq!(wallet(&pool, recipient_wallet).await, (503_000, 0));
}

#[tokio::test]
async fn retries_with_backoff_and_escalates_after_five_attempts() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (sender_user, sender_wallet) = seed_actor(&pool, 495_000, 5_000).await;
    let (_, recipient_wallet) = seed_actor(&pool, 500_000, 0).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;

    let mock = MockChain::new(
        (0..5)
            .map(|_| SubmitStep::Err("node unavailable".to_owned()))
            .collect(),
    );

    for attempt in 1..=5 {
        force_due(&pool, &tx_id).await;
        ofpay_api::chain::run_once(&pool, &mock, 1, 10)
            .await
            .expect("failure tick");
        if attempt < 5 {
            assert_eq!(outbox(&pool, &tx_id).await, ("held".to_owned(), attempt));
            assert_eq!(
                transaction_state(&pool, &tx_id).await.0,
                "BLOCKCHAIN_SUBMISSION"
            );
        }
    }

    assert_eq!(outbox(&pool, &tx_id).await, ("review".to_owned(), 5));
    assert_eq!(
        transaction_state(&pool, &tx_id).await,
        (
            "REVIEW_REQUIRED".to_owned(),
            Some("CHAIN_RETRY_EXHAUSTED".to_owned())
        )
    );
    assert_eq!(event_count(&pool, &tx_id, "chain_submit_failed").await, 4);
    assert_eq!(event_count(&pool, &tx_id, "chain_retry_exhausted").await, 1);
    assert_eq!(wallet(&pool, sender_wallet).await, (495_000, 5_000));
}

#[tokio::test]
async fn already_registered_is_final_and_settles() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (sender_user, sender_wallet) = seed_actor(&pool, 495_000, 5_000).await;
    let (_, recipient_wallet) = seed_actor(&pool, 500_000, 0).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;

    let mock = MockChain::new(vec![SubmitStep::Already]);
    ofpay_api::chain::run_once(&pool, &mock, 1, 10)
        .await
        .expect("duplicate tick");

    assert_eq!(outbox(&pool, &tx_id).await.0, "confirmed");
    assert_eq!(transaction_state(&pool, &tx_id).await.0, "RECONCILED");
    assert_eq!(wallet(&pool, sender_wallet).await, (495_000, 2_000));
    assert_eq!(wallet(&pool, recipient_wallet).await, (503_000, 0));

    let record = sqlx_core::query::query(
        "SELECT status, blockchain_tx_hash FROM blockchain_records WHERE tx_id = $1",
    )
    .bind(&tx_id)
    .fetch_one(&pool)
    .await
    .expect("chain record");
    assert_eq!(record.get::<String, _>("status"), "confirmed");
    assert!(record
        .try_get::<Option<String>, _>("blockchain_tx_hash")
        .expect("hash")
        .is_none());
}

#[tokio::test]
async fn revert_lookup_error_reschedules_instead_of_recording_failure() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (sender_user, sender_wallet) = seed_actor(&pool, 495_000, 5_000).await;
    let (_, recipient_wallet) = seed_actor(&pool, 500_000, 0).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;

    let submit = MockChain::new(vec![SubmitStep::Ok(hash_for(&tx_id))]);
    ofpay_api::chain::run_once(&pool, &submit, 1, 10)
        .await
        .expect("submit tick");
    assert_eq!(outbox(&pool, &tx_id).await.0, "submitted");

    force_due(&pool, &tx_id).await;
    let reverting = MockChain::new(Vec::new())
        .with_receipts(vec![Some(receipt(false, 7))])
        .with_registered_error("eth_call returned a malformed bool");
    ofpay_api::chain::run_once(&pool, &reverting, 1, 10)
        .await
        .expect("revert with lookup error tick");

    // A failed/malformed isRegistered lookup is a transport problem, not proof
    // that the payment reverted: keep the row submitted for a later poll
    // without recording another failed submission attempt.
    assert_eq!(outbox(&pool, &tx_id).await, ("submitted".to_owned(), 1));
    assert_eq!(
        transaction_state(&pool, &tx_id).await,
        ("BLOCKCHAIN_SUBMISSION".to_owned(), None)
    );
    assert_eq!(event_count(&pool, &tx_id, "chain_submit_failed").await, 0);
}

#[tokio::test]
async fn open_review_blocks_submission_and_release_until_resolved() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (sender_user, sender_wallet) = seed_actor(&pool, 495_000, 5_000).await;
    let (_, recipient_wallet) = seed_actor(&pool, 500_000, 0).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;
    let allowance_id: Uuid =
        sqlx_core::query::query("SELECT allowance_id FROM transactions WHERE tx_id = $1")
            .bind(&tx_id)
            .fetch_one(&pool)
            .await
            .expect("allowance id")
            .get("allowance_id");

    let review_id = Uuid::new_v4();
    sqlx_core::query::query(
        "INSERT INTO reviews (review_id, reason, first_tx_id, other_tx_id) \
         VALUES ($1, 'COUNTER_REPLAY', $2, $3)",
    )
    .bind(review_id)
    .bind(&tx_id)
    .bind(random_tx_id())
    .execute(&pool)
    .await
    .expect("insert review");

    let now = chrono::Utc::now().timestamp();
    sqlx_core::query::query(
        "UPDATE offline_allowances SET not_before = $2, expires_at = $3 \
         WHERE allowance_id = $1",
    )
    .bind(allowance_id)
    .bind(now - 3_600)
    .bind(now - 600)
    .execute(&pool)
    .await
    .expect("expire allowance");

    let mock = MockChain::new(vec![SubmitStep::Ok(hash_for(&tx_id))]);

    let _ = ofpay_api::release::release_expired_allowances(&pool, 300, 10_000)
        .await
        .expect("release scan");
    assert_eq!(
        ofpay_api::chain::run_once(&pool, &mock, 1, 10)
            .await
            .expect("blocked tick"),
        0,
        "an open review must keep the first claim out of the chain"
    );
    assert_eq!(outbox(&pool, &tx_id).await.0, "held");
    assert_eq!(wallet(&pool, sender_wallet).await, (495_000, 5_000));

    let status: String =
        sqlx_core::query::query("SELECT status FROM offline_allowances WHERE allowance_id = $1")
            .bind(allowance_id)
            .fetch_one(&pool)
            .await
            .expect("allowance")
            .get("status");
    assert_eq!(status, "active", "an allowance under review stays reserved");

    sqlx_core::query::query(
        "UPDATE reviews SET state = 'resolved', decision = 'CONFIRM_FIRST', \
         resolved_at = now() WHERE review_id = $1",
    )
    .bind(review_id)
    .execute(&pool)
    .await
    .expect("resolve review");

    let _ = ofpay_api::release::release_expired_allowances(&pool, 300, 10_000)
        .await
        .expect("release scan");
    assert_eq!(
        wallet(&pool, sender_wallet).await,
        (497_000, 3_000),
        "unused 2,000 returns; the spent 3,000 stays reserved"
    );

    // This test is about review blocking; make the allowance valid again so the
    // submission path (and its own expiry check) is not what is being tested.
    sqlx_core::query::query(
        "UPDATE offline_allowances \
         SET expires_at = EXTRACT(EPOCH FROM now())::bigint + 600 \
         WHERE allowance_id = $1",
    )
    .bind(allowance_id)
    .execute(&pool)
    .await
    .expect("restore allowance validity");

    assert_eq!(
        ofpay_api::chain::run_once(&pool, &mock, 1, 10)
            .await
            .expect("submit after review"),
        1
    );
    assert_eq!(outbox(&pool, &tx_id).await.0, "submitted");

    let mock = MockChain::new(Vec::new())
        .with_receipts(vec![Some(receipt(true, 7))])
        .with_heads(vec![7]);
    force_due(&pool, &tx_id).await;
    ofpay_api::chain::run_once(&pool, &mock, 1, 10)
        .await
        .expect("settle tick");
    assert_eq!(transaction_state(&pool, &tx_id).await.0, "RECONCILED");
    assert_eq!(wallet(&pool, sender_wallet).await, (497_000, 0));
    assert_eq!(wallet(&pool, recipient_wallet).await, (503_000, 0));
}

#[tokio::test]
async fn an_expired_held_payment_is_not_submitted_and_unwinds() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (sender_user, sender_wallet) = seed_actor(&pool, 495_000, 5_000).await;
    let (_, recipient_wallet) = seed_actor(&pool, 500_000, 0).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;
    let allowance_id: Uuid =
        sqlx_core::query::query("SELECT allowance_id FROM transactions WHERE tx_id = $1")
            .bind(&tx_id)
            .fetch_one(&pool)
            .await
            .expect("allowance id")
            .get("allowance_id");

    sqlx_core::query::query(
        "UPDATE transactions SET payment_expires_at = EXTRACT(EPOCH FROM now())::bigint - 10 \
         WHERE tx_id = $1",
    )
    .bind(&tx_id)
    .execute(&pool)
    .await
    .expect("expire payment");

    let mock = MockChain::new(Vec::new());
    assert_eq!(
        ofpay_api::chain::run_once(&pool, &mock, 1, 10)
            .await
            .expect("expiry tick"),
        1
    );
    assert_eq!(
        transaction_state(&pool, &tx_id).await,
        ("EXPIRED".to_owned(), Some("EXPIRED".to_owned()))
    );
    assert_eq!(outbox(&pool, &tx_id).await, ("failed".to_owned(), 0));
    assert_eq!(
        event_count(&pool, &tx_id, "chain_submission_expired").await,
        1
    );

    let consumed: i64 = sqlx_core::query::query(
        "SELECT consumed_minor FROM offline_allowances WHERE allowance_id = $1",
    )
    .bind(allowance_id)
    .fetch_one(&pool)
    .await
    .expect("allowance")
    .get("consumed_minor");
    assert_eq!(consumed, 0, "the expired payment's consumption is returned");

    let records: i64 =
        sqlx_core::query::query("SELECT count(*) AS n FROM blockchain_records WHERE tx_id = $1")
            .bind(&tx_id)
            .fetch_one(&pool)
            .await
            .expect("records")
            .get("n");
    assert_eq!(records, 0, "nothing was submitted to the chain");
    assert_eq!(wallet(&pool, sender_wallet).await, (495_000, 5_000));
}

#[tokio::test]
async fn an_expired_payment_on_a_released_allowance_refunds_the_reserve() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (sender_user, sender_wallet) = seed_actor(&pool, 495_000, 5_000).await;
    let (_, recipient_wallet) = seed_actor(&pool, 500_000, 0).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;
    let allowance_id: Uuid =
        sqlx_core::query::query("SELECT allowance_id FROM transactions WHERE tx_id = $1")
            .bind(&tx_id)
            .fetch_one(&pool)
            .await
            .expect("allowance id")
            .get("allowance_id");

    let now = chrono::Utc::now().timestamp();
    sqlx_core::query::query(
        "UPDATE offline_allowances SET not_before = $2, expires_at = $3 \
         WHERE allowance_id = $1",
    )
    .bind(allowance_id)
    .bind(now - 3_600)
    .bind(now - 600)
    .execute(&pool)
    .await
    .expect("expire allowance");
    sqlx_core::query::query("UPDATE transactions SET payment_expires_at = $2 WHERE tx_id = $1")
        .bind(&tx_id)
        .bind(now - 10)
        .execute(&pool)
        .await
        .expect("expire payment");

    let released = ofpay_api::release::release_expired_allowances(&pool, 300, 10_000)
        .await
        .expect("release scan");
    assert_eq!(released, 1);
    assert_eq!(wallet(&pool, sender_wallet).await, (497_000, 3_000));

    let mock = MockChain::new(Vec::new());
    assert_eq!(
        ofpay_api::chain::run_once(&pool, &mock, 1, 10)
            .await
            .expect("expiry tick"),
        1
    );
    assert_eq!(transaction_state(&pool, &tx_id).await.0, "EXPIRED");
    assert_eq!(
        wallet(&pool, sender_wallet).await,
        (500_000, 0),
        "the reserved spend returns once the payment can never land"
    );
}

#[tokio::test]
async fn a_fresh_claim_lock_keeps_the_row_out_of_other_ticks() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (sender_user, sender_wallet) = seed_actor(&pool, 495_000, 5_000).await;
    let (_, recipient_wallet) = seed_actor(&pool, 500_000, 0).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;

    sqlx_core::query::query("UPDATE blockchain_outbox SET locked_at = now() WHERE tx_id = $1")
        .bind(&tx_id)
        .execute(&pool)
        .await
        .expect("hold claim");

    let mock = MockChain::new(Vec::new());
    assert_eq!(
        ofpay_api::chain::run_once(&pool, &mock, 1, 10)
            .await
            .expect("locked tick"),
        0,
        "a row claimed by a live worker must not be picked up again"
    );
    assert_eq!(outbox(&pool, &tx_id).await.0, "held");
    assert_eq!(
        transaction_state(&pool, &tx_id).await.0,
        "BLOCKCHAIN_SUBMISSION"
    );
}

#[tokio::test]
async fn an_open_review_does_not_block_polling_a_submitted_row() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (sender_user, sender_wallet) = seed_actor(&pool, 495_000, 5_000).await;
    let (_, recipient_wallet) = seed_actor(&pool, 500_000, 0).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;

    // The worker already submitted it, then a review opened against it.
    sqlx_core::query::query(
        "UPDATE blockchain_outbox \
         SET status = 'submitted', next_attempt_at = now() - interval '1 second' \
         WHERE tx_id = $1",
    )
    .bind(&tx_id)
    .execute(&pool)
    .await
    .expect("mark submitted");
    sqlx_core::query::query(
        "INSERT INTO blockchain_records (tx_id, chain_id, blockchain_tx_hash, status) \
         VALUES ($1, 1337, $2, 'submitted')",
    )
    .bind(&tx_id)
    .bind(hash_for(&tx_id))
    .execute(&pool)
    .await
    .expect("record");
    sqlx_core::query::query(
        "INSERT INTO reviews (review_id, reason, first_tx_id, other_tx_id) \
         VALUES ($1, 'COUNTER_REPLAY', $2, $3)",
    )
    .bind(Uuid::new_v4())
    .bind(&tx_id)
    .bind(random_tx_id())
    .execute(&pool)
    .await
    .expect("review");

    let mock = MockChain::new(Vec::new())
        .with_receipts(vec![Some(receipt(true, 7))])
        .with_heads(vec![7]);
    assert_eq!(
        ofpay_api::chain::run_once(&pool, &mock, 1, 10)
            .await
            .expect("settle tick"),
        1,
        "a submitted row keeps polling while a review is open"
    );
    assert_eq!(transaction_state(&pool, &tx_id).await.0, "RECONCILED");
    assert_eq!(outbox(&pool, &tx_id).await.0, "confirmed");
    assert_eq!(wallet(&pool, sender_wallet).await, (495_000, 2_000));
    assert_eq!(wallet(&pool, recipient_wallet).await, (503_000, 0));
}

#[tokio::test]
async fn a_bad_row_does_not_stall_later_rows() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    // The first row's sender reserve is below its amount, so settlement fails.
    let (bad_user, bad_wallet) = seed_actor(&pool, 495_000, 100).await;
    let (_, recipient_wallet) = seed_actor(&pool, 500_000, 0).await;
    let bad_tx = seed_transaction(&pool, bad_user, bad_wallet, recipient_wallet, 3_000).await;

    let (good_user, good_wallet) = seed_actor(&pool, 495_000, 5_000).await;
    let (_, good_recipient) = seed_actor(&pool, 500_000, 0).await;
    let good_tx = seed_transaction(&pool, good_user, good_wallet, good_recipient, 3_000).await;

    let now = chrono::Utc::now().timestamp();
    sqlx_core::query::query(
        "UPDATE blockchain_outbox \
         SET status = 'submitted', held_until = $2, \
             next_attempt_at = now() - interval '1 second' \
         WHERE tx_id = $1",
    )
    .bind(&bad_tx)
    .bind(now - 10)
    .execute(&pool)
    .await
    .expect("force bad row first");
    sqlx_core::query::query("UPDATE blockchain_outbox SET held_until = $2 WHERE tx_id = $1")
        .bind(&good_tx)
        .bind(now - 5)
        .execute(&pool)
        .await
        .expect("order good row second");
    sqlx_core::query::query(
        "INSERT INTO blockchain_records (tx_id, chain_id, blockchain_tx_hash, status) \
         VALUES ($1, 1337, $2, 'submitted')",
    )
    .bind(&bad_tx)
    .bind(hash_for(&bad_tx))
    .execute(&pool)
    .await
    .expect("bad record");

    let mock = MockChain::new(Vec::new())
        .with_receipts(vec![Some(receipt(true, 7))])
        .with_heads(vec![7]);
    assert_eq!(
        ofpay_api::chain::run_once(&pool, &mock, 1, 10)
            .await
            .expect("mixed tick"),
        2,
        "the failing row must not abort the batch"
    );
    assert_eq!(outbox(&pool, &bad_tx).await, ("held".to_owned(), 1));
    assert_eq!(
        transaction_state(&pool, &bad_tx).await.0,
        "BLOCKCHAIN_SUBMISSION"
    );
    assert_eq!(outbox(&pool, &good_tx).await.0, "submitted");
}

async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let body = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(builder.body(body).expect("request"))
        .await
        .expect("router response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, json)
}

async fn register(app: &Router) -> (Uuid, Uuid, String) {
    let (status, _, body) = call(
        app,
        "POST",
        "/auth/register",
        None,
        Some(json!({
            "phone_e164": phone(),
            "password": "correct horse battery",
            "display_name": "Ama"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (
        body["data"]["user_id"]
            .as_str()
            .expect("user")
            .parse()
            .expect("uuid"),
        body["data"]["wallet_id"]
            .as_str()
            .expect("wallet")
            .parse()
            .expect("uuid"),
        body["data"]["token"].as_str().expect("token").to_owned(),
    )
}

#[tokio::test]
async fn chain_status_endpoint_is_participant_scoped() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));

    let (sender_user, sender_wallet, sender_token) = register(&app).await;
    let (_, recipient_wallet, recipient_token) = register(&app).await;
    let (_, _, stranger_token) = register(&app).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;

    sqlx_core::query::query("UPDATE blockchain_outbox SET status = 'confirmed' WHERE tx_id = $1")
        .bind(&tx_id)
        .execute(&pool)
        .await
        .expect("confirm outbox");
    sqlx_core::query::query(
        "INSERT INTO blockchain_records \
         (tx_id, chain_id, blockchain_tx_hash, block_number, status, confirmed_at) \
         VALUES ($1, 1337, $2, 42, 'confirmed', now())",
    )
    .bind(&tx_id)
    .bind(hash_for(&tx_id))
    .execute(&pool)
    .await
    .expect("insert chain record");

    let uri = format!("/blockchain/transaction/{tx_id}");
    let (status, _, body) = call(&app, "GET", &uri, Some(&sender_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["tx_id"], tx_id);
    assert_eq!(body["data"]["state"], "BLOCKCHAIN_SUBMISSION");
    assert_eq!(body["data"]["chain_status"], "confirmed");
    assert_eq!(body["data"]["blockchain_tx_hash"], hash_for(&tx_id));
    assert_eq!(body["data"]["block_number"], 42);
    assert!(!body["data"]
        .as_object()
        .expect("data")
        .contains_key("attempts"));

    let (status, _, body) = call(&app, "GET", &uri, Some(&recipient_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, _, body) = call(&app, "GET", &uri, Some(&stranger_token), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, _, _) = call(&app, "GET", &uri, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _, _) = call(
        &app,
        "GET",
        &format!("/blockchain/transaction/{}", random_tx_id()),
        Some(&sender_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Grants an existing user the app-admin role (the guard reads `admins`).
async fn grant_admin(pool: &PgPool, user_id: Uuid) {
    sqlx_core::query::query("INSERT INTO admins (user_id) VALUES ($1)")
        .bind(user_id)
        .execute(pool)
        .await
        .expect("insert admin");
}

#[tokio::test]
async fn admin_retry_rearms_an_exhausted_transaction_and_rejects_other_states() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));

    let (sender_user, sender_wallet, sender_token) = register(&app).await;
    let (_, recipient_wallet, _) = register(&app).await;
    let (admin_user, _, admin_token) = register(&app).await;
    grant_admin(&pool, admin_user).await;

    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;
    sqlx_core::query::query(
        "UPDATE blockchain_outbox SET status = 'review', attempts = 5, \
         next_attempt_at = NULL, locked_at = NULL WHERE tx_id = $1",
    )
    .bind(&tx_id)
    .execute(&pool)
    .await
    .expect("park outbox");
    sqlx_core::query::query(
        "UPDATE transactions SET state = 'REVIEW_REQUIRED', \
         failure_code = 'CHAIN_RETRY_EXHAUSTED' WHERE tx_id = $1",
    )
    .bind(&tx_id)
    .execute(&pool)
    .await
    .expect("mark transaction review required");

    let uri = format!("/blockchain/transaction/{tx_id}/retry");

    // A participant who is not an app admin cannot retry.
    let (status, _, body) = call(&app, "POST", &uri, Some(&sender_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "FORBIDDEN");

    let (status, _, body) = call(&app, "POST", &uri, Some(&admin_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["tx_id"], tx_id);
    assert_eq!(body["data"]["state"], "BLOCKCHAIN_SUBMISSION");
    assert_eq!(body["data"]["chain_status"], "held");

    assert_eq!(outbox(&pool, &tx_id).await, ("held".to_owned(), 0));
    let (state, failure) = transaction_state(&pool, &tx_id).await;
    assert_eq!(state, "BLOCKCHAIN_SUBMISSION");
    assert_eq!(failure, None);
    assert_eq!(event_count(&pool, &tx_id, "chain_retry_requested").await, 1);

    // Once re-armed, another retry is a conflict rather than a second reset.
    let (status, _, body) = call(&app, "POST", &uri, Some(&admin_token), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "CONFLICT");

    // An unknown transaction is not found.
    let (status, _, _) = call(
        &app,
        "POST",
        &format!("/blockchain/transaction/{}/retry", random_tx_id()),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn reconciliation_history_is_participant_scoped_and_ordered() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));

    let (sender_user, sender_wallet, sender_token) = register(&app).await;
    let (_, recipient_wallet, recipient_token) = register(&app).await;
    let (_, _, stranger_token) = register(&app).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;

    for (event_type, to_state) in [
        ("sync_accepted", "BLOCKCHAIN_SUBMISSION"),
        ("chain_submitted", "BLOCKCHAIN_SUBMISSION"),
    ] {
        sqlx_core::query::query(
            "INSERT INTO reconciliation_events \
             (id, tx_id, event_type, from_state, to_state, actor_user, detail) \
             VALUES ($1, $2, $3, NULL, $4, NULL, '{}'::jsonb)",
        )
        .bind(Uuid::new_v4())
        .bind(&tx_id)
        .bind(event_type)
        .bind(to_state)
        .execute(&pool)
        .await
        .expect("insert reconciliation event");
    }

    let uri = format!("/transactions/{tx_id}/reconciliation");
    let (status, _, body) = call(&app, "GET", &uri, Some(&sender_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["tx_id"], tx_id);
    let events = body["data"]["events"].as_array().expect("events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["event_type"], "sync_accepted");
    assert_eq!(events[1]["event_type"], "chain_submitted");

    let (status, _, body) = call(&app, "GET", &uri, Some(&recipient_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, _, _) = call(&app, "GET", &uri, Some(&stranger_token), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _, _) = call(&app, "GET", &uri, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _, _) = call(
        &app,
        "GET",
        &format!("/transactions/{}/reconciliation", random_tx_id()),
        Some(&sender_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// DB↔chain integrity audit
// ---------------------------------------------------------------------------

/// Settles one 3,000-pesewa payment through the mock worker and returns
/// `(tx_id, chain_hash, block_number)`.
async fn settle_one(pool: &PgPool) -> (String, String, i64) {
    let (sender_user, sender_wallet) = seed_actor(pool, 497_000, 3_000).await;
    let (_, recipient_wallet) = seed_actor(pool, 500_000, 0).await;
    let tx_id = seed_transaction(pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;

    let mock = MockChain::new(vec![SubmitStep::Ok(hash_for(&tx_id))])
        .with_receipts(vec![Some(receipt(true, 42))])
        .with_heads(vec![42]);
    ofpay_api::chain::run_once(pool, &mock, 1, 10)
        .await
        .expect("submit tick");
    force_due(pool, &tx_id).await;
    ofpay_api::chain::run_once(pool, &mock, 1, 10)
        .await
        .expect("settle tick");

    let row = sqlx_core::query::query(
        "SELECT blockchain_tx_hash, block_number, status \
         FROM blockchain_records WHERE tx_id = $1",
    )
    .bind(&tx_id)
    .fetch_one(pool)
    .await
    .expect("chain record");
    assert_eq!(row.get::<String, _>("status"), "confirmed");
    (
        tx_id,
        row.get::<String, _>("blockchain_tx_hash"),
        row.get::<i64, _>("block_number"),
    )
}

#[tokio::test]
async fn audit_matches_settled_records_against_the_notary() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (tx_id, hash, block_number) = settle_one(&pool).await;

    // A full node returns the registration the mock worker recorded.
    let chain = MockChain::new(Vec::new()).with_registrations(vec![vec![Registration {
        tx_id: tx_id.clone(),
        block_number: block_number as u64,
        transaction_hash: Some(hash),
    }]]);

    let report = ofpay_api::audit::audit(&pool, &chain).await.expect("audit");
    assert!(report.ok, "unexpected findings: {:?}", report.findings);
    assert_eq!(report.transactions, 1);
    assert_eq!(report.reconciled, 1);
    assert_eq!(report.confirmed_records, 1);
    assert_eq!(report.chain_registrations, 1);
    assert!(report.findings.is_empty());
}

#[tokio::test]
async fn audit_flags_a_missing_registration_and_an_unknown_one() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (tx_id, _hash, _block_number) = settle_one(&pool).await;
    let unknown = random_tx_id();

    // The notary is missing the settled tx and holds a registration the DB
    // never saw: either one is a tamper/integrity signal.
    let chain = MockChain::new(Vec::new()).with_registrations(vec![vec![Registration {
        tx_id: unknown.clone(),
        block_number: 9,
        transaction_hash: Some(format!("0x{}", "ab".repeat(32))),
    }]]);

    let report = ofpay_api::audit::audit(&pool, &chain).await.expect("audit");
    assert!(!report.ok);
    assert_eq!(report.findings.len(), 2, "{:?}", report.findings);

    let missing = report
        .findings
        .iter()
        .find(|finding| finding.tx_id.as_deref() == Some(tx_id.as_str()))
        .expect("settled tx finding");
    assert_eq!(missing.kind, ofpay_api::audit::CONFIRMED_NOT_ON_CHAIN);
    assert_eq!(missing.state.as_deref(), Some("RECONCILED"));
    assert_eq!(missing.chain_status.as_deref(), Some("confirmed"));

    let orphan = report
        .findings
        .iter()
        .find(|finding| finding.tx_id.as_deref() == Some(unknown.as_str()))
        .expect("unknown tx finding");
    assert_eq!(orphan.kind, ofpay_api::audit::CHAIN_REGISTRATION_UNKNOWN);
    assert_eq!(orphan.chain_block_number, Some(9));
}

#[tokio::test]
async fn audit_endpoint_is_admin_only_and_needs_a_configured_chain() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let (_, _, token) = register(&app).await;
    let (admin_user, _, admin_token) = register(&app).await;
    grant_admin(&pool, admin_user).await;

    let (status, _, body) = call(&app, "GET", "/blockchain/audit", Some(&token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "FORBIDDEN");

    // `test_config` has no chain, so the audit cannot connect to a notary.
    let (status, _, body) = call(&app, "GET", "/blockchain/audit", Some(&admin_token), None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"]["code"], "BLOCKCHAIN_UNAVAILABLE");
}

// ---------------------------------------------------------------------------
// On-chain audit checkpoints
// ---------------------------------------------------------------------------

async fn latest_checkpoint(pool: &PgPool) -> sqlx_postgres::PgRow {
    sqlx_core::query::query("SELECT * FROM chain_checkpoints ORDER BY epoch DESC LIMIT 1")
        .fetch_one(pool)
        .await
        .expect("checkpoint row")
}

async fn checkpoint_count(pool: &PgPool) -> i64 {
    sqlx_core::query::query("SELECT count(*) AS n FROM chain_checkpoints")
        .fetch_one(pool)
        .await
        .expect("checkpoint count")
        .get("n")
}

#[tokio::test]
async fn checkpoint_worker_anchors_the_confirmed_set_and_only_on_change() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (tx_id, _hash, block_number) = settle_one(&pool).await;

    let mock = MockChain::new(Vec::new());
    assert_eq!(
        ofpay_api::checkpoint::run_once(&pool, &mock)
            .await
            .expect("first anchor"),
        1
    );
    let row = latest_checkpoint(&pool).await;
    assert_eq!(row.get::<i64, _>("epoch"), 1);
    assert_eq!(row.get::<String, _>("status"), "submitted");
    assert_eq!(row.get::<i64, _>("to_block"), block_number);
    assert_eq!(row.get::<i64, _>("tx_count"), 1);
    assert_eq!(row.get::<Option<String>, _>("previous_hash"), None);
    let registrations: Vec<String> = row.get("registrations");
    assert_eq!(registrations, vec![tx_id.clone()]);

    // Mine the anchor; the receipt and `checkpointAt` confirm it.
    mock.push_receipt(Some(receipt(true, 50)));
    assert_eq!(
        ofpay_api::checkpoint::run_once(&pool, &mock)
            .await
            .expect("confirm anchor"),
        1
    );
    let row = latest_checkpoint(&pool).await;
    assert_eq!(row.get::<String, _>("status"), "anchored");
    assert_eq!(row.get::<Option<i64>, _>("anchor_block_number"), Some(50));
    let anchored_hash: String = row.get("checkpoint_hash");

    // The committed set did not change, so no second anchor is created.
    assert_eq!(
        ofpay_api::checkpoint::run_once(&pool, &mock)
            .await
            .expect("steady state"),
        0
    );
    assert_eq!(checkpoint_count(&pool).await, 1);

    // A new settled transaction changes the root and gets a new epoch that
    // links back to the previous anchor.
    let (second_tx, _second_hash, _second_block) = settle_one(&pool).await;
    assert_eq!(
        ofpay_api::checkpoint::run_once(&pool, &mock)
            .await
            .expect("second anchor"),
        1
    );
    let row = latest_checkpoint(&pool).await;
    assert_eq!(row.get::<i64, _>("epoch"), 2);
    assert_eq!(
        row.get::<Option<String>, _>("previous_hash"),
        Some(anchored_hash)
    );
    assert_eq!(row.get::<i64, _>("tx_count"), 2);
    let registrations: Vec<String> = row.get("registrations");
    assert!(registrations.contains(&tx_id));
    assert!(registrations.contains(&second_tx));
}

#[tokio::test]
async fn checkpoint_audit_verifies_anchors_and_detects_tampering() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (tx_id, hash, block_number) = settle_one(&pool).await;

    let worker = MockChain::new(Vec::new());
    ofpay_api::checkpoint::run_once(&pool, &worker)
        .await
        .expect("anchor");
    let row = latest_checkpoint(&pool).await;
    let epoch = row.get::<i64, _>("epoch");
    let checkpoint_hash: String = row.get("checkpoint_hash");
    worker.push_receipt(Some(receipt(true, 50)));
    ofpay_api::checkpoint::run_once(&pool, &worker)
        .await
        .expect("confirm anchor");
    assert_eq!(
        latest_checkpoint(&pool).await.get::<String, _>("status"),
        "anchored"
    );

    let audit_chain = MockChain::new(Vec::new())
        .with_registrations(vec![vec![Registration {
            tx_id: tx_id.clone(),
            block_number: block_number as u64,
            transaction_hash: Some(hash),
        }]])
        .with_checkpoints(vec![(epoch as u64, checkpoint_hash)]);

    let report = ofpay_api::audit::audit(&pool, &audit_chain)
        .await
        .expect("audit");
    assert!(report.ok, "unexpected findings: {:?}", report.findings);
    assert_eq!(report.checkpoints, 1);
    assert_eq!(report.last_checkpoint_epoch, epoch);

    // Rewriting the stored root no longer reproduces the on-chain anchor.
    sqlx_core::query::query("UPDATE chain_checkpoints SET root = $2 WHERE epoch = $1")
        .bind(epoch)
        .bind("f".repeat(64))
        .execute(&pool)
        .await
        .expect("tamper checkpoint root");

    let report = ofpay_api::audit::audit(&pool, &audit_chain)
        .await
        .expect("audit");
    assert!(!report.ok);
    assert!(
        report.findings.iter().any(|finding| {
            finding.kind == ofpay_api::audit::CHECKPOINT_HASH_MISMATCH
                && finding.epoch == Some(epoch)
        }),
        "missing tamper finding: {:?}",
        report.findings
    );
}

#[tokio::test]
async fn checkpoint_audit_flags_an_entry_that_is_no_longer_settled() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let (tx_id, hash, block_number) = settle_one(&pool).await;

    let worker = MockChain::new(Vec::new());
    ofpay_api::checkpoint::run_once(&pool, &worker)
        .await
        .expect("anchor");
    let row = latest_checkpoint(&pool).await;
    let epoch = row.get::<i64, _>("epoch");
    let checkpoint_hash: String = row.get("checkpoint_hash");
    worker.push_receipt(Some(receipt(true, 50)));
    ofpay_api::checkpoint::run_once(&pool, &worker)
        .await
        .expect("confirm anchor");

    // Break the settlement after the checkpoint committed it (a confirmed
    // record cannot be un-confirmed by a constraint, so move the transaction).
    sqlx_core::query::query("UPDATE transactions SET state = 'REVIEW_REQUIRED' WHERE tx_id = $1")
        .bind(&tx_id)
        .execute(&pool)
        .await
        .expect("unsettle transaction");

    let audit_chain = MockChain::new(Vec::new())
        .with_registrations(vec![vec![Registration {
            tx_id: tx_id.clone(),
            block_number: block_number as u64,
            transaction_hash: Some(hash),
        }]])
        .with_checkpoints(vec![(epoch as u64, checkpoint_hash)]);

    let report = ofpay_api::audit::audit(&pool, &audit_chain)
        .await
        .expect("audit");
    assert!(
        report.findings.iter().any(|finding| {
            finding.kind == ofpay_api::audit::CHECKPOINT_ENTRY_UNSETTLED
                && finding.epoch == Some(epoch)
                && finding.tx_id.as_deref() == Some(tx_id.as_str())
        }),
        "missing unsettled-entry finding: {:?}",
        report.findings
    );
}

#[tokio::test]
async fn checkpoints_endpoint_is_admin_only() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let (_, _, token) = register(&app).await;
    let (admin_user, _, admin_token) = register(&app).await;
    grant_admin(&pool, admin_user).await;

    let (status, _, body) = call(&app, "GET", "/blockchain/checkpoints", Some(&token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "FORBIDDEN");

    sqlx_core::query::query(
        "INSERT INTO chain_checkpoints \
         (epoch, chain_id, from_block, to_block, tx_count, root, checkpoint_hash, \
          registrations, status) \
         VALUES (1, 1337, 0, 42, 0, $1, $2, ARRAY[]::text[], 'anchored')",
    )
    .bind("a".repeat(64))
    .bind("b".repeat(64))
    .execute(&pool)
    .await
    .expect("insert checkpoint");

    let (status, _, body) = call(
        &app,
        "GET",
        "/blockchain/checkpoints",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let checkpoints = body["data"]["checkpoints"]
        .as_array()
        .expect("checkpoints array");
    assert_eq!(checkpoints.len(), 1);
    assert_eq!(checkpoints[0]["epoch"], 1);
    assert_eq!(checkpoints[0]["status"], "anchored");
}

#[tokio::test]
async fn checkpoint_worker_retries_a_failed_epoch_in_place() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let _ = settle_one(&pool).await;

    // A transport failure leaves the row failed without a transaction hash, so
    // the same epoch is retried instead of skipping to a new snapshot.
    let flaky = MockChain::new(Vec::new());
    *flaky.anchors.lock().expect("mock anchors") =
        vec![AnchorStep::Err("rpc down".to_owned())].into();
    assert_eq!(
        ofpay_api::checkpoint::run_once(&pool, &flaky)
            .await
            .expect("failed anchor"),
        1
    );
    let row = latest_checkpoint(&pool).await;
    assert_eq!(row.get::<String, _>("status"), "failed");
    assert_eq!(row.get::<Option<String>, _>("anchor_tx_hash"), None);

    assert_eq!(
        ofpay_api::checkpoint::run_once(&pool, &flaky)
            .await
            .expect("retry"),
        1
    );
    let row = latest_checkpoint(&pool).await;
    assert_eq!(row.get::<String, _>("status"), "submitted");
    assert_eq!(checkpoint_count(&pool).await, 1);
}

#[tokio::test]
async fn checkpoint_worker_recovers_from_a_terminal_failed_epoch() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let _ = settle_one(&pool).await;

    let mock = MockChain::new(Vec::new());
    assert_eq!(
        ofpay_api::checkpoint::run_once(&pool, &mock)
            .await
            .expect("first anchor"),
        1
    );
    let first = latest_checkpoint(&pool).await;
    let failed_epoch = first.get::<i64, _>("epoch");
    let failed_root: String = first.get("root");

    // Simulate a mined anchor transaction that reverted: the row records the
    // transaction hash and becomes terminal, and the epoch is not on chain.
    sqlx_core::query::query(
        "UPDATE chain_checkpoints \
         SET status = 'failed', anchor_tx_hash = $2, last_error = 'anchor reverted' \
         WHERE epoch = $1",
    )
    .bind(failed_epoch)
    .bind(format!("0x{}", "ab".repeat(32)))
    .execute(&pool)
    .await
    .expect("mark epoch failed");
    mock.checkpoints
        .lock()
        .expect("mock checkpoints")
        .remove(&(failed_epoch as u64));

    // The worker must not wedge: it keeps the failed row and opens the next
    // epoch for the same confirmed set.
    assert_eq!(
        ofpay_api::checkpoint::run_once(&pool, &mock)
            .await
            .expect("recover after terminal failure"),
        1
    );
    let second = latest_checkpoint(&pool).await;
    assert_eq!(second.get::<i64, _>("epoch"), failed_epoch + 1);
    assert_eq!(second.get::<String, _>("status"), "submitted");
    assert_eq!(second.get::<String, _>("root"), failed_root);
    assert_eq!(second.get::<Option<String>, _>("previous_hash"), None);
    assert_eq!(checkpoint_count(&pool).await, 2);

    // The next epoch is in flight, so a further tick does not pile up epochs.
    assert_eq!(
        ofpay_api::checkpoint::run_once(&pool, &mock)
            .await
            .expect("in flight"),
        0
    );
    assert_eq!(checkpoint_count(&pool).await, 2);
}

#[tokio::test]
async fn checkpoint_worker_accepts_an_epoch_the_chain_already_has() {
    let _guard = chain_guard().await;
    let pool = pool().await;
    let _ = settle_one(&pool).await;

    let mock = MockChain::new(Vec::new());
    *mock.anchors.lock().expect("mock anchors") = vec![AnchorStep::Already].into();
    assert_eq!(
        ofpay_api::checkpoint::run_once(&pool, &mock)
            .await
            .expect("already anchored"),
        1
    );
    let row = latest_checkpoint(&pool).await;
    assert_eq!(row.get::<String, _>("status"), "anchored");
    // `checkpointAt` has no block, so the informational block stays NULL.
    assert_eq!(row.get::<Option<i64>, _>("anchor_block_number"), None);
}

// ---------------------------------------------------------------------------
// Live Besu/QBFT test (ignored by default; needs a real node + deployed notary).
// ---------------------------------------------------------------------------

fn parse_hex_array<const N: usize>(value: &str) -> [u8; N] {
    let trimmed = value.trim().trim_start_matches("0x");
    let bytes = hex::decode(trimmed).expect("hex value");
    assert_eq!(bytes.len(), N, "expected {N} bytes, got {}", bytes.len());
    let mut out = [0u8; N];
    out.copy_from_slice(&bytes);
    out
}

/// Drives the real `BesuClient` (not the mock) end-to-end against a running
/// Besu/QBFT node: submits `registerTransaction(bytes32)`, polls the receipt and
/// settles the payment. Run with:
///
/// ```text
/// BESU_RPC_URL=… OFPAY_NOTARY_ADDRESS=… BACKEND_SIGNER_PRIVATE_KEY=… \
///   DATABASE_URL=… cargo test -p ofpay-api --test chain_flow -- --ignored live_
/// ```
#[tokio::test]
#[ignore = "requires a live Besu node and a deployed notary"]
async fn live_besu_submits_and_settles_a_payment() {
    let pool = pool().await;
    let rpc_url = std::env::var("BESU_RPC_URL").expect("BESU_RPC_URL");
    let notary = parse_hex_array::<20>(
        &std::env::var("OFPAY_NOTARY_ADDRESS").expect("OFPAY_NOTARY_ADDRESS"),
    );
    let signer_key = parse_hex_array::<32>(
        &std::env::var("BACKEND_SIGNER_PRIVATE_KEY").expect("BACKEND_SIGNER_PRIVATE_KEY"),
    );

    let config = ChainConfig {
        rpc_url,
        notary,
        signer: SignerKeySource::Inline(zeroize::Zeroizing::new(signer_key)),
        expected_signer: None,
        confirmations: 1,
        gas_limit: 100_000,
        audit_interval_secs: 300,
        checkpoint_interval_secs: 900,
    };
    let client = BesuClient::connect(&config)
        .await
        .expect("connect to the live Besu node");

    let (sender_user, sender_wallet) = seed_actor(&pool, 0, 3_000).await;
    let (_recipient_user, recipient_wallet) = seed_actor(&pool, 0, 0).await;
    let tx_id = seed_transaction(&pool, sender_user, sender_wallet, recipient_wallet, 3_000).await;

    let _guard = chain_guard().await;

    // First tick: claim the due row and submit registerTransaction to the chain.
    let processed = ofpay_api::chain::run_once(&pool, &client, 1, 10)
        .await
        .expect("submit to the live node");
    assert!(processed >= 1, "the worker should claim the due row");
    let (status, _attempts) = outbox(&pool, &tx_id).await;
    assert!(
        status == "submitted" || status == "confirming",
        "outbox should be submitted after a real submit, got {status}"
    );

    // Poll the receipt until the payment settles on chain.
    let mut reconciled = false;
    for _ in 0..20 {
        force_due(&pool, &tx_id).await;
        ofpay_api::chain::run_once(&pool, &client, 1, 10)
            .await
            .expect("poll the live receipt");
        let (state, _failure) = transaction_state(&pool, &tx_id).await;
        if state == "RECONCILED" {
            reconciled = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    assert!(reconciled, "the payment should reconcile on the live chain");

    // Settlement moved the sender reserve to the recipient available balance.
    let (sender_available, sender_reserved) = wallet(&pool, sender_wallet).await;
    let (recipient_available, _recipient_reserved) = wallet(&pool, recipient_wallet).await;
    assert_eq!(sender_reserved, 0, "settlement releases the sender reserve");
    assert_eq!(sender_available, 0);
    assert_eq!(recipient_available, 3_000, "recipient is credited");

    let (status, _attempts) = outbox(&pool, &tx_id).await;
    assert_eq!(status, "confirmed");

    // A real chain hash was recorded and the tx is registered on the contract.
    let row = sqlx_core::query::query(
        "SELECT blockchain_tx_hash, status FROM blockchain_records WHERE tx_id = $1",
    )
    .bind(&tx_id)
    .fetch_one(&pool)
    .await
    .expect("chain record");
    let record_status: String = row.get("status");
    assert_eq!(record_status, "confirmed");
    let hash: Option<String> = row.get("blockchain_tx_hash");
    let hash = hash.expect("a real submission records its transaction hash");
    assert!(
        hash.starts_with("0x") && hash.len() == 66,
        "expected a 32-byte chain hash, got {hash}"
    );

    assert!(
        client.is_registered(&tx_id).await.expect("isRegistered"),
        "the tx_id must be registered on the live notary"
    );

    // The DB↔chain audit re-reads the notary's logs with `eth_getLogs`. The
    // devnet may hold registrations from earlier runs that this fresh database
    // does not know, so only this run's transaction must audit clean.
    let report = ofpay_api::audit::audit(&pool, &client)
        .await
        .expect("live audit");
    assert!(
        report.chain_registrations >= 1,
        "the notary log must be read"
    );
    assert_eq!(report.reconciled, 1);
    assert_eq!(report.confirmed_records, 1);
    let ours: Vec<_> = report
        .findings
        .iter()
        .filter(|finding| finding.tx_id.as_deref() == Some(tx_id.as_str()))
        .collect();
    assert!(
        ours.is_empty(),
        "the settled transaction should audit clean, got {ours:?}"
    );
}
