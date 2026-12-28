//! Review persistence and decision integration tests (`docs/API.md` §3.5).
//!
//! Requires `DATABASE_URL`. A fixture registers a sender, a recipient, two app
//! admins and an accepted claim, then submits a conflicting claim with the same
//! counter so a review is opened.

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use http_body_util::BodyExt as _;
use ofpay_api::config::IssuerSeed;
use ofpay_api::{app, AppState, Config};
use payment_engine::{Allowance, AllowanceMode, Payment};
use rand::RngCore;
use serde_json::{json, Value};
use sqlx_core::row::Row;
use sqlx_postgres::{PgPool, PgPoolOptions};
use tower::ServiceExt as _;
use uuid::Uuid;

const ISSUER_SEED: [u8; 32] = [9u8; 32];
const CHAIN_CONTEXT: &str = "ofpay-devnet";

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
        issuer_seed: Some(IssuerSeed::from_seed(ISSUER_SEED)),
        issuer_keys: Vec::new(),
        chain_context: CHAIN_CONTEXT.to_owned(),
        max_sync_batch: 100,
        initial_admins: Vec::new(),
        chain: None,
    }
}

fn phone() -> String {
    let value = Uuid::new_v4().as_u128() % 1_000_000_000;
    format!("+233{value:09}")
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

async fn register(app: &Router, phone_e164: &str) -> (Uuid, Uuid, String) {
    let (status, _, body) = call(
        app,
        "POST",
        "/auth/register",
        None,
        Some(json!({
            "phone_e164": phone_e164,
            "password": "correct horse battery",
            "display_name": "Ama"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let user_id = body["data"]["user_id"]
        .as_str()
        .expect("user id")
        .parse()
        .expect("uuid");
    let wallet_id = body["data"]["wallet_id"]
        .as_str()
        .expect("wallet id")
        .parse()
        .expect("uuid");
    let token = body["data"]["token"].as_str().expect("token").to_owned();
    (user_id, wallet_id, token)
}

async fn make_admin(pool: &PgPool, user_id: Uuid) {
    sqlx_core::query::query("INSERT INTO admins (user_id, status) VALUES ($1, 'active')")
        .bind(user_id)
        .execute(pool)
        .await
        .expect("insert admin");
}

fn random_seed() -> [u8; 32] {
    let mut seed = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut seed);
    seed
}

async fn enrol_device(app: &Router, user_id: Uuid, token: &str) -> (Uuid, [u8; 32]) {
    let seed = random_seed();
    let public_key = payment_engine::public_key_from_seed(&seed);
    let key_id = hex::encode(payment_engine::key_id(&public_key));
    let device_id = Uuid::new_v4();
    let (status, _, body) = call(app, "GET", "/devices/challenge", Some(token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let nonce = STANDARD
        .decode(body["data"]["challenge"].as_str().expect("challenge"))
        .expect("base64 nonce");
    let challenge = payment_engine::Challenge {
        schema_version: payment_engine::SCHEMA_VERSION,
        user_id: user_id.as_bytes().to_vec(),
        device_id: device_id.as_bytes().to_vec(),
        public_key: public_key.to_vec(),
        challenge: nonce,
    };
    let proof = payment_engine::sign_with_seed(&seed, &challenge).expect("sign challenge");
    let (status, _, body) = call(
        app,
        "POST",
        "/devices",
        Some(token),
        Some(json!({
            "device_id": device_id,
            "key_id": key_id,
            "algorithm": "Ed25519",
            "public_key_b64": STANDARD.encode(public_key),
            "proof_b64": STANDARD.encode(proof),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (device_id, seed)
}

async fn issue_allowance(
    app: &Router,
    token: &str,
    device_id: Uuid,
    wallet_id: Uuid,
    device_seed: [u8; 32],
    amount_minor: u64,
) -> Allowance {
    let public_key = payment_engine::public_key_from_seed(&device_seed);
    let (status, _, body) = call(
        app,
        "POST",
        "/allowances",
        Some(token),
        Some(json!({ "device_id": device_id, "amount_minor": amount_minor })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let data = &body["data"];
    Allowance {
        schema_version: payment_engine::SCHEMA_VERSION,
        issuer_key_id: hex::decode(data["issuer_key_id"].as_str().expect("issuer key id"))
            .expect("issuer key id hex"),
        allowance_id: data["allowance_id"]
            .as_str()
            .expect("allowance id")
            .parse::<Uuid>()
            .expect("uuid")
            .as_bytes()
            .to_vec(),
        nonce: STANDARD
            .decode(data["nonce"].as_str().expect("nonce"))
            .expect("nonce base64"),
        wallet_id: wallet_id.as_bytes().to_vec(),
        device_id: device_id.as_bytes().to_vec(),
        key_id: payment_engine::key_id(&public_key).to_vec(),
        max_amount_minor: data["max_amount_minor"].as_u64().expect("max amount"),
        currency: payment_engine::CURRENCY.to_owned(),
        not_before: data["not_before"].as_i64().expect("not before"),
        expires_at: data["expires_at"].as_i64().expect("expires at"),
        mode: AllowanceMode::MultiSpend,
    }
}

fn payment_for(
    allowance: &Allowance,
    recipient_wallet_id: Uuid,
    amount_minor: u64,
    counter: u64,
) -> Payment {
    Payment {
        schema_version: payment_engine::SCHEMA_VERSION,
        allowance_id: allowance.allowance_id.clone(),
        allowance_nonce: allowance.nonce.clone(),
        allowance_hash: payment_engine::allowance_hash(allowance)
            .expect("allowance hash")
            .to_vec(),
        sender_wallet_id: allowance.wallet_id.clone(),
        sender_device_id: allowance.device_id.clone(),
        sender_key_id: allowance.key_id.clone(),
        recipient_wallet_id: recipient_wallet_id.as_bytes().to_vec(),
        amount_minor,
        currency: payment_engine::CURRENCY.to_owned(),
        counter,
        created_at_device: chrono::Utc::now().timestamp(),
        expires_at: allowance.expires_at - 1,
        chain_context: CHAIN_CONTEXT.to_owned(),
    }
}

fn signed_qr(allowance: &Allowance, device_seed: [u8; 32], payment: &Payment) -> (String, String) {
    let allowance_signature =
        payment_engine::sign_with_seed(&ISSUER_SEED, allowance).expect("sign allowance");
    let payment_signature =
        payment_engine::sign_with_seed(&device_seed, payment).expect("sign payment");
    let qr =
        payment_engine::encode_qr(payment, &payment_signature, allowance, &allowance_signature)
            .expect("encode qr");
    (
        payment_engine::tx_id(payment).expect("tx id"),
        STANDARD.encode(qr),
    )
}

async fn sync(app: &Router, token: &str, items: Vec<Value>) -> (StatusCode, Value) {
    let (status, _, body) = call(
        app,
        "POST",
        "/transactions/sync",
        Some(token),
        Some(json!({ "batch_id": Uuid::new_v4(), "items": items })),
    )
    .await;
    (status, body)
}

fn item(tx_id: &str, qr_b64: &str) -> Value {
    json!({ "tx_id": tx_id, "qr_b64": qr_b64 })
}

fn item_status<'a>(body: &'a Value, tx_id: &str) -> &'a Value {
    body["data"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["tx_id"] == tx_id)
        .expect("item result")
}

async fn decide(app: &Router, token: &str, review_id: Uuid, decision: &str) -> (StatusCode, Value) {
    let (status, _, body) = call(
        app,
        "POST",
        &format!("/reviews/{review_id}/decisions"),
        Some(token),
        Some(json!({ "decision": decision })),
    )
    .await;
    (status, body)
}

struct Fixture {
    sender_token: String,
    recipient_user: Uuid,
    recipient_wallet: Uuid,
    recipient_token: String,
    allowance: Allowance,
    allowance_id: Uuid,
    device_seed: [u8; 32],
    first_tx: String,
    other_tx: String,
    other_qr: String,
    review_id: Uuid,
}

impl Fixture {
    fn review_uri(&self) -> String {
        format!("/reviews/{}", self.review_id)
    }
}

/// Sets up an accepted claim plus a same-counter conflicting claim, which opens
/// a review. `other_amount` and `first_amount` are in pesewas.
async fn fixture(app: &Router, _pool: &PgPool, first_amount: u64, other_amount: u64) -> Fixture {
    let (sender_user, sender_wallet, sender_token) = register(app, &phone()).await;
    let (recipient_user, recipient_wallet, recipient_token) = register(app, &phone()).await;
    let (device_id, device_seed) = enrol_device(app, sender_user, &sender_token).await;
    let allowance = issue_allowance(
        app,
        &sender_token,
        device_id,
        sender_wallet,
        device_seed,
        5_000,
    )
    .await;
    let allowance_id = Uuid::from_slice(&allowance.allowance_id).expect("allowance uuid");

    let first = payment_for(&allowance, recipient_wallet, first_amount, 1);
    let (first_tx, first_qr) = signed_qr(&allowance, device_seed, &first);
    let (status, body) = sync(app, &sender_token, vec![item(&first_tx, &first_qr)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        item_status(&body, &first_tx)["status"],
        "BLOCKCHAIN_SUBMISSION"
    );

    let other = payment_for(&allowance, recipient_wallet, other_amount, 1);
    let (other_tx, other_qr) = signed_qr(&allowance, device_seed, &other);
    let (status, body) = sync(app, &sender_token, vec![item(&other_tx, &other_qr)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = item_status(&body, &other_tx);
    assert_eq!(result["status"], "REVIEW_REQUIRED", "{body}");
    assert_eq!(result["code"], "COUNTER_REPLAY", "{body}");
    let review_id: Uuid = result["review_id"]
        .as_str()
        .expect("review id")
        .parse()
        .expect("uuid");

    Fixture {
        sender_token,
        recipient_user,
        recipient_wallet,
        recipient_token,
        allowance,
        allowance_id,
        device_seed,
        first_tx,
        other_tx,
        other_qr,
        review_id,
    }
}

async fn admin_tokens(app: &Router, pool: &PgPool, count: usize) -> Vec<(Uuid, String)> {
    let mut admins = Vec::with_capacity(count);
    for _ in 0..count {
        let (user_id, _, token) = register(app, &phone()).await;
        make_admin(pool, user_id).await;
        admins.push((user_id, token));
    }
    admins
}

#[tokio::test]
async fn conflict_opens_a_review_and_replays_it() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let fx = fixture(&app, &pool, 1_000, 2_000).await;

    let row = sqlx_core::query::query(
        "SELECT r.state, r.decision, r.reason, r.first_tx_id, r.other_tx_id, \
                c.state AS claim_state, c.amount_minor \
         FROM reviews r JOIN review_claims c ON c.review_id = r.review_id \
         WHERE r.review_id = $1",
    )
    .bind(fx.review_id)
    .fetch_one(&pool)
    .await
    .expect("review row");
    assert_eq!(row.get::<String, _>("state"), "open");
    assert!(row.get::<Option<String>, _>("decision").is_none());
    assert_eq!(row.get::<String, _>("reason"), "COUNTER_REPLAY");
    assert_eq!(row.get::<String, _>("first_tx_id"), fx.first_tx);
    assert_eq!(row.get::<String, _>("other_tx_id"), fx.other_tx);
    assert_eq!(row.get::<String, _>("claim_state"), "frozen");
    assert_eq!(row.get::<i64, _>("amount_minor"), 2_000);

    // The conflicting claim is not inserted as a transaction.
    let count: i64 =
        sqlx_core::query::query("SELECT count(*) AS n FROM transactions WHERE tx_id = $1")
            .bind(&fx.other_tx)
            .fetch_one(&pool)
            .await
            .expect("count")
            .get("n");
    assert_eq!(count, 0);

    // Replaying the same conflicting item returns the same review.
    let (status, body) = sync(
        &app,
        &fx.sender_token,
        vec![item(&fx.other_tx, &fx.other_qr)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        item_status(&body, &fx.other_tx)["review_id"],
        fx.review_id.to_string()
    );
}

#[tokio::test]
async fn two_matching_votes_confirm_the_first_claim() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let fx = fixture(&app, &pool, 1_000, 2_000).await;
    let admins = admin_tokens(&app, &pool, 2).await;

    let (status, body) = decide(&app, &admins[0].1, fx.review_id, "CONFIRM_FIRST").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["state"], "open");
    assert_eq!(body["data"]["votes"].as_array().expect("votes").len(), 1);

    let (status, body) = decide(&app, &admins[1].1, fx.review_id, "CONFIRM_FIRST").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["state"], "resolved");
    assert_eq!(body["data"]["decision"], "CONFIRM_FIRST");
    assert_eq!(body["data"]["other"]["state"], "rejected");
    assert_eq!(body["data"]["first"]["state"], "BLOCKCHAIN_SUBMISSION");

    let row = sqlx_core::query::query(
        "SELECT t.state, o.status AS outbox_status, a.consumed_minor \
         FROM transactions t \
         JOIN blockchain_outbox o ON o.tx_id = t.tx_id \
         JOIN offline_allowances a ON a.allowance_id = t.allowance_id \
         WHERE t.tx_id = $1",
    )
    .bind(&fx.first_tx)
    .fetch_one(&pool)
    .await
    .expect("first row");
    assert_eq!(row.get::<String, _>("state"), "BLOCKCHAIN_SUBMISSION");
    assert_eq!(row.get::<String, _>("outbox_status"), "held");
    assert_eq!(row.get::<i64, _>("consumed_minor"), 1_000);

    // A later replay of the losing claim is now terminally rejected.
    let (status, body) = sync(
        &app,
        &fx.sender_token,
        vec![item(&fx.other_tx, &fx.other_qr)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = item_status(&body, &fx.other_tx);
    assert_eq!(result["status"], "REJECTED");
    assert_eq!(result["code"], "CONFLICT");
    assert_eq!(result["review_id"], fx.review_id.to_string());
}

#[tokio::test]
async fn awarding_the_other_claim_swaps_the_transaction() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let fx = fixture(&app, &pool, 1_000, 2_000).await;
    let admins = admin_tokens(&app, &pool, 2).await;

    for admin in &admins {
        let (status, body) = decide(&app, admin.1.as_str(), fx.review_id, "AWARD_OTHER").await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let rows = sqlx_core::query::query(
        "SELECT t.tx_id, t.state, t.failure_code, o.status AS outbox_status \
         FROM transactions t LEFT JOIN blockchain_outbox o ON o.tx_id = t.tx_id \
         WHERE t.tx_id IN ($1, $2) ORDER BY t.tx_id",
    )
    .bind(&fx.first_tx)
    .bind(&fx.other_tx)
    .fetch_all(&pool)
    .await
    .expect("transaction rows");
    assert_eq!(rows.len(), 2, "both claims are now persisted");

    for row in &rows {
        let tx_id: String = row.get("tx_id");
        let state: String = row.get("state");
        let outbox: Option<String> = row.get("outbox_status");
        if tx_id == fx.first_tx {
            assert_eq!(state, "CONFLICT");
            assert_eq!(
                row.get::<Option<String>, _>("failure_code").as_deref(),
                Some("AWARDED_OTHER")
            );
            assert_eq!(outbox.as_deref(), Some("failed"));
        } else {
            assert_eq!(state, "BLOCKCHAIN_SUBMISSION");
            assert_eq!(outbox.as_deref(), Some("held"));
        }
    }

    let consumed: i64 = sqlx_core::query::query(
        "SELECT consumed_minor FROM offline_allowances WHERE allowance_id = $1",
    )
    .bind(fx.allowance_id)
    .fetch_one(&pool)
    .await
    .expect("allowance")
    .get("consumed_minor");
    assert_eq!(consumed, 2_000, "only the awarded claim stays consumed");

    let claim_state: String =
        sqlx_core::query::query("SELECT state FROM review_claims WHERE review_id = $1")
            .bind(fx.review_id)
            .fetch_one(&pool)
            .await
            .expect("claim")
            .get("state");
    assert_eq!(claim_state, "accepted");

    // Now the awarded claim is a normal accepted transaction.
    let (status, body) = sync(
        &app,
        &fx.sender_token,
        vec![item(&fx.other_tx, &fx.other_qr)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = item_status(&body, &fx.other_tx);
    assert_eq!(result["status"], "BLOCKCHAIN_SUBMISSION");
    assert_eq!(result["code"], "DUPLICATE_TX");
}

#[tokio::test]
async fn rejecting_both_reverses_the_first_consumption() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let fx = fixture(&app, &pool, 1_000, 2_000).await;
    let admins = admin_tokens(&app, &pool, 2).await;

    for admin in &admins {
        let (status, body) = decide(&app, admin.1.as_str(), fx.review_id, "REJECT_BOTH").await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let row = sqlx_core::query::query(
        "SELECT t.state, t.failure_code, o.status AS outbox_status, a.consumed_minor \
         FROM transactions t \
         JOIN blockchain_outbox o ON o.tx_id = t.tx_id \
         JOIN offline_allowances a ON a.allowance_id = t.allowance_id \
         WHERE t.tx_id = $1",
    )
    .bind(&fx.first_tx)
    .fetch_one(&pool)
    .await
    .expect("first row");
    assert_eq!(row.get::<String, _>("state"), "CONFLICT");
    assert_eq!(
        row.get::<Option<String>, _>("failure_code").as_deref(),
        Some("REJECTED_BOTH")
    );
    assert_eq!(row.get::<String, _>("outbox_status"), "failed");
    assert_eq!(row.get::<i64, _>("consumed_minor"), 0);

    let other: i64 =
        sqlx_core::query::query("SELECT count(*) AS n FROM transactions WHERE tx_id = $1")
            .bind(&fx.other_tx)
            .fetch_one(&pool)
            .await
            .expect("count")
            .get("n");
    assert_eq!(other, 0, "the rejected claim never becomes a transaction");
}

#[tokio::test]
async fn decisions_enforce_admin_recusal_and_vote_rules() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let fx = fixture(&app, &pool, 1_000, 2_000).await;
    let admins = admin_tokens(&app, &pool, 3).await;

    // Non-admin.
    let (_, _, outsider) = register(&app, &phone()).await;
    let (status, body) = decide(&app, &outsider, fx.review_id, "CONFIRM_FIRST").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "FORBIDDEN");

    // Unknown review.
    let (status, body) = decide(&app, &admins[0].1, Uuid::new_v4(), "CONFIRM_FIRST").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Invalid decision.
    let (status, body) = decide(&app, &admins[0].1, fx.review_id, "MAYBE").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "PAYLOAD_MALFORMED");

    // A repeated identical vote does not double-count.
    let (status, body) = decide(&app, &admins[0].1, fx.review_id, "CONFIRM_FIRST").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = decide(&app, &admins[0].1, fx.review_id, "CONFIRM_FIRST").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["state"], "open");
    assert_eq!(body["data"]["votes"].as_array().expect("votes").len(), 1);

    // Changing a vote is refused.
    let (status, body) = decide(&app, &admins[0].1, fx.review_id, "REJECT_BOTH").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "CONFLICT");

    // An admin who is party to either claim is recused.
    make_admin(&pool, fx.recipient_user).await;
    let (status, body) = decide(&app, &fx.recipient_token, fx.review_id, "CONFIRM_FIRST").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "FORBIDDEN");
}

#[tokio::test]
async fn review_listing_and_detail_are_admin_only() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let fx = fixture(&app, &pool, 1_000, 2_000).await;
    let admins = admin_tokens(&app, &pool, 2).await;

    let (_, _, outsider) = register(&app, &phone()).await;
    let (status, _, body) = call(&app, "GET", "/reviews", Some(&outsider), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, _, body) =
        call(&app, "GET", "/reviews?state=open", Some(&admins[0].1), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let reviews = body["data"]["reviews"].as_array().expect("reviews");
    assert!(reviews
        .iter()
        .any(|review| review["review_id"] == fx.review_id.to_string()));

    let (status, _, body) = call(&app, "GET", &fx.review_uri(), Some(&admins[0].1), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["first"]["tx_id"], fx.first_tx);
    assert_eq!(body["data"]["other"]["tx_id"], fx.other_tx);

    let (status, _, body) = call(
        &app,
        "GET",
        "/reviews?state=bogus",
        Some(&admins[0].1),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let (status, _, body) = call(
        &app,
        "GET",
        "/reviews/00000000-0000-4000-8000-000000000000",
        Some(&admins[0].1),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn review_listing_returns_claims_and_votes_for_every_review() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let voted = fixture(&app, &pool, 1_000, 2_000).await;
    let unvoted = fixture(&app, &pool, 700, 800).await;
    let admins = admin_tokens(&app, &pool, 2).await;

    let (status, body) = decide(&app, &admins[0].1, voted.review_id, "CONFIRM_FIRST").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["votes"].as_array().expect("votes").len(), 1);

    let (status, _, body) = call(
        &app,
        "GET",
        "/reviews?state=open&limit=100",
        Some(&admins[0].1),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let reviews = body["data"]["reviews"].as_array().expect("reviews");

    let voted_view = reviews
        .iter()
        .find(|review| review["review_id"] == voted.review_id.to_string())
        .expect("voted review in listing");
    assert_eq!(voted_view["first"]["tx_id"], voted.first_tx);
    assert_eq!(voted_view["other"]["tx_id"], voted.other_tx);
    assert_eq!(voted_view["other"]["amount_minor"], 2_000);
    let votes = voted_view["votes"].as_array().expect("votes");
    assert_eq!(votes.len(), 1);
    assert_eq!(votes[0]["admin_user_id"], admins[0].0.to_string());
    assert_eq!(votes[0]["decision"], "CONFIRM_FIRST");

    let unvoted_view = reviews
        .iter()
        .find(|review| review["review_id"] == unvoted.review_id.to_string())
        .expect("unvoted review in listing");
    assert_eq!(unvoted_view["first"]["tx_id"], unvoted.first_tx);
    assert_eq!(unvoted_view["other"]["tx_id"], unvoted.other_tx);
    assert_eq!(unvoted_view["other"]["amount_minor"], 800);
    assert!(unvoted_view["votes"].as_array().expect("votes").is_empty());
}

#[tokio::test]
async fn a_chain_bound_claim_cannot_be_reversed() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let fx = fixture(&app, &pool, 1_000, 2_000).await;
    let admins = admin_tokens(&app, &pool, 2).await;

    sqlx_core::query::query("UPDATE blockchain_outbox SET status = 'submitted' WHERE tx_id = $1")
        .bind(&fx.first_tx)
        .execute(&pool)
        .await
        .expect("mark submitted");

    // The first vote is accepted, the second executes and is refused.
    let (status, body) = decide(&app, &admins[0].1, fx.review_id, "AWARD_OTHER").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["state"], "open");
    let (status, body) = decide(&app, &admins[1].1, fx.review_id, "AWARD_OTHER").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "CONFLICT");

    // Nothing moved.
    let state: String = sqlx_core::query::query("SELECT state FROM reviews WHERE review_id = $1")
        .bind(fx.review_id)
        .fetch_one(&pool)
        .await
        .expect("review")
        .get("state");
    assert_eq!(state, "open");
    let first_state: String =
        sqlx_core::query::query("SELECT state FROM transactions WHERE tx_id = $1")
            .bind(&fx.first_tx)
            .fetch_one(&pool)
            .await
            .expect("tx")
            .get("state");
    assert_eq!(first_state, "BLOCKCHAIN_SUBMISSION");
}

#[tokio::test]
async fn conflicting_claims_on_the_same_counter_but_different_allowances_review() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let (sender_user, sender_wallet, sender_token) = register(&app, &phone()).await;
    let (_, recipient_wallet, _) = register(&app, &phone()).await;
    let (device_id, device_seed) = enrol_device(&app, sender_user, &sender_token).await;

    let first_allowance = issue_allowance(
        &app,
        &sender_token,
        device_id,
        sender_wallet,
        device_seed,
        5_000,
    )
    .await;
    let second_allowance = issue_allowance(
        &app,
        &sender_token,
        device_id,
        sender_wallet,
        device_seed,
        5_000,
    )
    .await;

    let first = payment_for(&first_allowance, recipient_wallet, 1_000, 1);
    let (first_tx, first_qr) = signed_qr(&first_allowance, device_seed, &first);
    let (status, body) = sync(&app, &sender_token, vec![item(&first_tx, &first_qr)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Same device counter, different allowance.
    let other = payment_for(&second_allowance, recipient_wallet, 2_000, 1);
    let (other_tx, other_qr) = signed_qr(&second_allowance, device_seed, &other);
    let (status, body) = sync(&app, &sender_token, vec![item(&other_tx, &other_qr)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = item_status(&body, &other_tx);
    assert_eq!(result["status"], "REVIEW_REQUIRED", "{body}");
    assert!(result["review_id"].is_string());

    let admins = admin_tokens(&app, &pool, 2).await;
    let review_id: Uuid = result["review_id"].as_str().unwrap().parse().unwrap();
    for admin in &admins {
        let (status, body) = decide(&app, admin.1.as_str(), review_id, "AWARD_OTHER").await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let first_consumed: i64 = sqlx_core::query::query(
        "SELECT consumed_minor FROM offline_allowances WHERE allowance_id = $1",
    )
    .bind(Uuid::from_slice(&first_allowance.allowance_id).unwrap())
    .fetch_one(&pool)
    .await
    .expect("first allowance")
    .get("consumed_minor");
    let second_consumed: i64 = sqlx_core::query::query(
        "SELECT consumed_minor FROM offline_allowances WHERE allowance_id = $1",
    )
    .bind(Uuid::from_slice(&second_allowance.allowance_id).unwrap())
    .fetch_one(&pool)
    .await
    .expect("second allowance")
    .get("consumed_minor");
    assert_eq!(
        first_consumed, 0,
        "the losing claim's allowance is credited back"
    );
    assert_eq!(second_consumed, 2_000, "the awarded claim is charged");
}

struct SharedFirstFixture {
    first_tx: String,
    other_txs: [String; 2],
    allowance_id: Uuid,
    review_ids: [Uuid; 2],
}

async fn consumed_minor(pool: &PgPool, allowance_id: Uuid) -> i64 {
    sqlx_core::query::query("SELECT consumed_minor FROM offline_allowances WHERE allowance_id = $1")
        .bind(allowance_id)
        .fetch_one(pool)
        .await
        .expect("allowance")
        .get("consumed_minor")
}

/// Opens two reviews that both point at the same accepted `first_tx_id`. A
/// later accepted spend keeps the allowance's `consumed_minor` high enough that
/// a second reversal of the first claim would be observable.
async fn two_reviews_sharing_first_tx(app: &Router, pool: &PgPool) -> SharedFirstFixture {
    let (sender_user, sender_wallet, sender_token) = register(app, &phone()).await;
    let (_, recipient_wallet, _) = register(app, &phone()).await;
    let (device_id, device_seed) = enrol_device(app, sender_user, &sender_token).await;
    let allowance = issue_allowance(
        app,
        &sender_token,
        device_id,
        sender_wallet,
        device_seed,
        5_000,
    )
    .await;
    let allowance_id = Uuid::from_slice(&allowance.allowance_id).expect("allowance uuid");

    let first = payment_for(&allowance, recipient_wallet, 1_000, 1);
    let (first_tx, first_qr) = signed_qr(&allowance, device_seed, &first);
    let (status, body) = sync(app, &sender_token, vec![item(&first_tx, &first_qr)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        item_status(&body, &first_tx)["status"],
        "BLOCKCHAIN_SUBMISSION"
    );

    let later = payment_for(&allowance, recipient_wallet, 3_000, 2);
    let (later_tx, later_qr) = signed_qr(&allowance, device_seed, &later);
    let (status, body) = sync(app, &sender_token, vec![item(&later_tx, &later_qr)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        item_status(&body, &later_tx)["status"],
        "BLOCKCHAIN_SUBMISSION"
    );

    let mut review_ids = [Uuid::nil(); 2];
    let mut other_txs = [String::new(), String::new()];
    for (index, amount) in [2_000u64, 2_500u64].into_iter().enumerate() {
        let conflict = payment_for(&allowance, recipient_wallet, amount, 1);
        let (other_tx, other_qr) = signed_qr(&allowance, device_seed, &conflict);
        let (status, body) = sync(app, &sender_token, vec![item(&other_tx, &other_qr)]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let result = item_status(&body, &other_tx);
        assert_eq!(result["status"], "REVIEW_REQUIRED", "{body}");
        assert_eq!(result["code"], "COUNTER_REPLAY", "{body}");
        review_ids[index] = result["review_id"]
            .as_str()
            .expect("review id")
            .parse()
            .expect("uuid");
        other_txs[index] = other_tx;
    }

    assert_ne!(review_ids[0], review_ids[1]);
    assert_ne!(other_txs[0], other_txs[1]);

    let rows = sqlx_core::query::query(
        "SELECT review_id, first_tx_id FROM reviews WHERE review_id IN ($1, $2)",
    )
    .bind(review_ids[0])
    .bind(review_ids[1])
    .fetch_all(pool)
    .await
    .expect("reviews");
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row.get::<String, _>("first_tx_id"), first_tx);
    }

    SharedFirstFixture {
        first_tx,
        other_txs,
        allowance_id,
        review_ids,
    }
}

#[tokio::test]
async fn reviews_sharing_a_first_claim_reverse_consumption_only_once() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let fx = two_reviews_sharing_first_tx(&app, &pool).await;
    let admins = admin_tokens(&app, &pool, 2).await;
    assert_eq!(consumed_minor(&pool, fx.allowance_id).await, 4_000);

    for admin in &admins {
        let (status, body) = decide(&app, &admin.1, fx.review_ids[0], "REJECT_BOTH").await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    assert_eq!(
        consumed_minor(&pool, fx.allowance_id).await,
        3_000,
        "the first review returns only the first claim's 1,000"
    );

    let mut second_body = None;
    for admin in &admins {
        let (status, body) = decide(&app, &admin.1, fx.review_ids[1], "REJECT_BOTH").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        second_body = Some(body);
    }
    let second_body = second_body.expect("second review decision");
    assert_eq!(second_body["data"]["state"], "resolved");
    assert_eq!(second_body["data"]["decision"], "REJECT_BOTH");

    let consumed = consumed_minor(&pool, fx.allowance_id).await;
    assert_eq!(
        consumed, 3_000,
        "the second review must not reverse the shared first claim again"
    );
    assert!(consumed >= 0);

    let first =
        sqlx_core::query::query("SELECT state, failure_code FROM transactions WHERE tx_id = $1")
            .bind(&fx.first_tx)
            .fetch_one(&pool)
            .await
            .expect("first transaction");
    assert_eq!(first.get::<String, _>("state"), "CONFLICT");
    assert_eq!(
        first.get::<Option<String>, _>("failure_code").as_deref(),
        Some("REJECTED_BOTH")
    );

    let second_claim: String =
        sqlx_core::query::query("SELECT state FROM review_claims WHERE review_id = $1")
            .bind(fx.review_ids[1])
            .fetch_one(&pool)
            .await
            .expect("second review claim")
            .get("state");
    assert_eq!(second_claim, "rejected");
}

#[tokio::test]
async fn awarding_other_then_rejecting_both_across_a_shared_first_claim_reverses_once() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let fx = two_reviews_sharing_first_tx(&app, &pool).await;
    let admins = admin_tokens(&app, &pool, 2).await;

    for admin in &admins {
        let (status, body) = decide(&app, &admin.1, fx.review_ids[0], "AWARD_OTHER").await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    assert_eq!(
        consumed_minor(&pool, fx.allowance_id).await,
        5_000,
        "the first claim's 1,000 is returned and the awarded claim's 2,000 is charged"
    );

    let mut second_body = None;
    for admin in &admins {
        let (status, body) = decide(&app, &admin.1, fx.review_ids[1], "REJECT_BOTH").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        second_body = Some(body);
    }
    let second_body = second_body.expect("second review decision");
    assert_eq!(second_body["data"]["state"], "resolved");
    assert_eq!(second_body["data"]["decision"], "REJECT_BOTH");

    let consumed = consumed_minor(&pool, fx.allowance_id).await;
    assert_eq!(
        consumed, 5_000,
        "the second review must not reverse an already awarded first claim"
    );
    assert!(consumed >= 0);

    let first = sqlx_core::query::query(
        "SELECT t.state, t.failure_code, o.status AS outbox_status, \
                o.decision AS outbox_decision \
         FROM transactions t JOIN blockchain_outbox o ON o.tx_id = t.tx_id \
         WHERE t.tx_id = $1",
    )
    .bind(&fx.first_tx)
    .fetch_one(&pool)
    .await
    .expect("first transaction");
    assert_eq!(first.get::<String, _>("state"), "CONFLICT");
    assert_eq!(
        first.get::<Option<String>, _>("failure_code").as_deref(),
        Some("AWARDED_OTHER")
    );
    assert_eq!(first.get::<String, _>("outbox_status"), "failed");
    assert_eq!(
        first.get::<Option<String>, _>("outbox_decision").as_deref(),
        Some("AWARD_OTHER")
    );

    let awarded_state: String =
        sqlx_core::query::query("SELECT state FROM transactions WHERE tx_id = $1")
            .bind(&fx.other_txs[0])
            .fetch_one(&pool)
            .await
            .expect("awarded transaction")
            .get("state");
    assert_eq!(awarded_state, "BLOCKCHAIN_SUBMISSION");

    let second_claim: String =
        sqlx_core::query::query("SELECT state FROM review_claims WHERE review_id = $1")
            .bind(fx.review_ids[1])
            .fetch_one(&pool)
            .await
            .expect("second review claim")
            .get("state");
    assert_eq!(second_claim, "rejected");
}

#[tokio::test]
async fn confirm_first_refuses_a_review_whose_first_claim_is_already_closed() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let fx = two_reviews_sharing_first_tx(&app, &pool).await;
    let admins = admin_tokens(&app, &pool, 2).await;

    for admin in &admins {
        let (status, body) = decide(&app, &admin.1, fx.review_ids[0], "AWARD_OTHER").await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let (status, body) = decide(&app, &admins[0].1, fx.review_ids[1], "CONFIRM_FIRST").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["state"], "open");

    let (status, body) = decide(&app, &admins[1].1, fx.review_ids[1], "CONFIRM_FIRST").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "CONFLICT");

    let review_state: String =
        sqlx_core::query::query("SELECT state FROM reviews WHERE review_id = $1")
            .bind(fx.review_ids[1])
            .fetch_one(&pool)
            .await
            .expect("review")
            .get("state");
    assert_eq!(review_state, "open");

    let claim_state: String =
        sqlx_core::query::query("SELECT state FROM review_claims WHERE review_id = $1")
            .bind(fx.review_ids[1])
            .fetch_one(&pool)
            .await
            .expect("claim")
            .get("state");
    assert_eq!(claim_state, "frozen");

    assert_eq!(consumed_minor(&pool, fx.allowance_id).await, 5_000);
}

#[tokio::test]
async fn new_conflicts_are_rejected_once_the_first_claim_is_chain_bound() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let fx = fixture(&app, &pool, 1_000, 2_000).await;
    let admins = admin_tokens(&app, &pool, 3).await;

    sqlx_core::query::query("UPDATE blockchain_outbox SET status = 'submitted' WHERE tx_id = $1")
        .bind(&fx.first_tx)
        .execute(&pool)
        .await
        .expect("mark submitted");

    // A fresh same-counter conflict cannot be frozen as a review: the first
    // claim is already on its way to the chain.
    let third = payment_for(&fx.allowance, fx.recipient_wallet, 1_500, 1);
    let (third_tx, third_qr) = signed_qr(&fx.allowance, fx.device_seed, &third);
    let (status, body) = sync(&app, &fx.sender_token, vec![item(&third_tx, &third_qr)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = item_status(&body, &third_tx);
    assert_eq!(result["status"], "REJECTED", "{body}");
    assert_eq!(result["code"], "CHAIN_BOUND", "{body}");
    assert!(result["review_id"].is_null(), "{body}");

    let reviews_for_first: i64 =
        sqlx_core::query::query("SELECT count(*) AS n FROM reviews WHERE first_tx_id = $1")
            .bind(&fx.first_tx)
            .fetch_one(&pool)
            .await
            .expect("count reviews")
            .get("n");
    assert_eq!(reviews_for_first, 1, "no second review was created");

    // Reversal is refused, but CONFIRM_FIRST (which only rejects the other
    // claim) still resolves the existing review.
    let (status, body) = decide(&app, &admins[0].1, fx.review_id, "REJECT_BOTH").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = decide(&app, &admins[1].1, fx.review_id, "REJECT_BOTH").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "CONFLICT");

    for admin in &admins[1..] {
        let (status, body) = decide(&app, &admin.1, fx.review_id, "CONFIRM_FIRST").await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, _, body) = call(&app, "GET", &fx.review_uri(), Some(&admins[1].1), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["state"], "resolved");
    assert_eq!(body["data"]["decision"], "CONFIRM_FIRST");
    assert_eq!(body["data"]["other"]["state"], "rejected");
}

#[tokio::test]
async fn awarding_other_advances_the_device_counter() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let (sender_user, sender_wallet, sender_token) = register(&app, &phone()).await;
    let (_, recipient_wallet, _) = register(&app, &phone()).await;
    let (device_id, device_seed) = enrol_device(&app, sender_user, &sender_token).await;
    let allowance = issue_allowance(
        &app,
        &sender_token,
        device_id,
        sender_wallet,
        device_seed,
        5_000,
    )
    .await;
    let allowance_id = Uuid::from_slice(&allowance.allowance_id).expect("allowance uuid");

    // Counter 1 spends 4,000 of 5,000; counter 2 asks for 2,000 and exhausts
    // the allowance, opening a review against the latest spend.
    let first = payment_for(&allowance, recipient_wallet, 4_000, 1);
    let (first_tx, first_qr) = signed_qr(&allowance, device_seed, &first);
    let (status, body) = sync(&app, &sender_token, vec![item(&first_tx, &first_qr)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        item_status(&body, &first_tx)["status"],
        "BLOCKCHAIN_SUBMISSION"
    );

    let other = payment_for(&allowance, recipient_wallet, 2_000, 2);
    let (other_tx, other_qr) = signed_qr(&allowance, device_seed, &other);
    let (status, body) = sync(&app, &sender_token, vec![item(&other_tx, &other_qr)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = item_status(&body, &other_tx);
    assert_eq!(result["status"], "REVIEW_REQUIRED", "{body}");
    assert_eq!(result["code"], "ALLOWANCE_EXHAUSTED", "{body}");
    let review_id: Uuid = result["review_id"]
        .as_str()
        .expect("review id")
        .parse()
        .expect("uuid");

    let before: i64 = sqlx_core::query::query("SELECT last_counter FROM devices WHERE id = $1")
        .bind(device_id)
        .fetch_one(&pool)
        .await
        .expect("device")
        .get("last_counter");
    assert_eq!(before, 1, "the accepted claim advanced the counter to 1");

    let admins = admin_tokens(&app, &pool, 2).await;
    for admin in &admins {
        let (status, body) = decide(&app, &admin.1, review_id, "AWARD_OTHER").await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let after: i64 = sqlx_core::query::query("SELECT last_counter FROM devices WHERE id = $1")
        .bind(device_id)
        .fetch_one(&pool)
        .await
        .expect("device")
        .get("last_counter");
    assert_eq!(
        after, 2,
        "AWARD_OTHER must not leave the device counter behind the awarded claim"
    );
    assert_eq!(consumed_minor(&pool, allowance_id).await, 2_000);
}

#[tokio::test]
async fn awarding_a_stale_claim_is_refused() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let (sender_user, sender_wallet, sender_token) = register(&app, &phone()).await;
    let (_, recipient_wallet, _) = register(&app, &phone()).await;
    let (device_id, device_seed) = enrol_device(&app, sender_user, &sender_token).await;
    let allowance = issue_allowance(
        &app,
        &sender_token,
        device_id,
        sender_wallet,
        device_seed,
        5_000,
    )
    .await;
    let allowance_id = Uuid::from_slice(&allowance.allowance_id).expect("allowance uuid");

    let first = payment_for(&allowance, recipient_wallet, 4_000, 1);
    let (first_tx, first_qr) = signed_qr(&allowance, device_seed, &first);
    let (status, body) = sync(&app, &sender_token, vec![item(&first_tx, &first_qr)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let other = payment_for(&allowance, recipient_wallet, 2_000, 2);
    let (other_tx, other_qr) = signed_qr(&allowance, device_seed, &other);
    let (status, body) = sync(&app, &sender_token, vec![item(&other_tx, &other_qr)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let review_id: Uuid = item_status(&body, &other_tx)["review_id"]
        .as_str()
        .expect("review id")
        .parse()
        .expect("uuid");

    let admins = admin_tokens(&app, &pool, 2).await;
    let (status, body) = decide(&app, &admins[0].1, review_id, "AWARD_OTHER").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Payment expiry is re-checked under lock when the second vote executes.
    sqlx_core::query::query(
        "UPDATE review_claims \
         SET payment_expires_at = EXTRACT(EPOCH FROM now())::bigint - 10 \
         WHERE review_id = $1",
    )
    .bind(review_id)
    .execute(&pool)
    .await
    .expect("expire claim");
    let (status, body) = decide(&app, &admins[1].1, review_id, "AWARD_OTHER").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "EXPIRED");

    // Allowance expiry blocks the award too.
    let now = chrono::Utc::now().timestamp();
    sqlx_core::query::query(
        "UPDATE review_claims \
         SET payment_expires_at = EXTRACT(EPOCH FROM now())::bigint + 600 \
         WHERE review_id = $1",
    )
    .bind(review_id)
    .execute(&pool)
    .await
    .expect("restore claim expiry");
    sqlx_core::query::query(
        "UPDATE offline_allowances SET not_before = $2, expires_at = $3 \
         WHERE allowance_id = $1",
    )
    .bind(allowance_id)
    .bind(now - 3_600)
    .bind(now - 10)
    .execute(&pool)
    .await
    .expect("expire allowance");
    let (status, body) = decide(&app, &admins[1].1, review_id, "AWARD_OTHER").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "EXPIRED");

    // An allowance that is not valid yet is refused as well.
    sqlx_core::query::query(
        "UPDATE offline_allowances SET not_before = $2, expires_at = $3 \
         WHERE allowance_id = $1",
    )
    .bind(allowance_id)
    .bind(now + 60)
    .bind(now + 600)
    .execute(&pool)
    .await
    .expect("set allowance not_before");
    let (status, body) = decide(&app, &admins[1].1, review_id, "AWARD_OTHER").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "CONFLICT");

    assert_eq!(consumed_minor(&pool, allowance_id).await, 4_000);
    let state: String = sqlx_core::query::query("SELECT state FROM reviews WHERE review_id = $1")
        .bind(review_id)
        .fetch_one(&pool)
        .await
        .expect("review")
        .get("state");
    assert_eq!(state, "open");

    // Once the allowance is valid again the pending vote resolves the review.
    sqlx_core::query::query(
        "UPDATE offline_allowances SET not_before = $2, expires_at = $3 \
         WHERE allowance_id = $1",
    )
    .bind(allowance_id)
    .bind(now - 60)
    .bind(now + 600)
    .execute(&pool)
    .await
    .expect("restore allowance validity");
    let (status, body) = decide(&app, &admins[1].1, review_id, "AWARD_OTHER").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["state"], "resolved");
    assert_eq!(consumed_minor(&pool, allowance_id).await, 2_000);
}

#[tokio::test]
async fn an_in_flight_submission_cannot_be_reversed() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));
    let fx = fixture(&app, &pool, 1_000, 2_000).await;
    let admins = admin_tokens(&app, &pool, 2).await;

    sqlx_core::query::query("UPDATE blockchain_outbox SET locked_at = now() WHERE tx_id = $1")
        .bind(&fx.first_tx)
        .execute(&pool)
        .await
        .expect("hold claim");

    let (status, body) = decide(&app, &admins[0].1, fx.review_id, "AWARD_OTHER").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = decide(&app, &admins[1].1, fx.review_id, "AWARD_OTHER").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "CONFLICT");

    let row = sqlx_core::query::query(
        "SELECT t.state, o.status AS outbox_status \
         FROM transactions t JOIN blockchain_outbox o ON o.tx_id = t.tx_id \
         WHERE t.tx_id = $1",
    )
    .bind(&fx.first_tx)
    .fetch_one(&pool)
    .await
    .expect("first claim");
    assert_eq!(row.get::<String, _>("state"), "BLOCKCHAIN_SUBMISSION");
    assert_eq!(row.get::<String, _>("outbox_status"), "held");
    assert_eq!(consumed_minor(&pool, fx.allowance_id).await, 1_000);

    // Once the claim lock is released the same vote can be retried.
    sqlx_core::query::query("UPDATE blockchain_outbox SET locked_at = NULL WHERE tx_id = $1")
        .bind(&fx.first_tx)
        .execute(&pool)
        .await
        .expect("release claim");
    let (status, body) = decide(&app, &admins[1].1, fx.review_id, "AWARD_OTHER").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["state"], "resolved");
    assert_eq!(consumed_minor(&pool, fx.allowance_id).await, 2_000);
}
