//! Transaction sync, verify and read integration tests (`docs/API.md` §3.3).
//!
//! Requires `DATABASE_URL`. Tests use a shared database but unique users,
//! devices and allowances; each test owns its SQLx pool.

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

fn test_config(max_sync_batch: usize) -> Config {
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
        max_sync_batch,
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
        Some(json!({
            "device_id": device_id,
            "amount_minor": amount_minor,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let data = &body["data"];
    let allowance_id: Uuid = data["allowance_id"]
        .as_str()
        .expect("allowance id")
        .parse()
        .expect("uuid");
    let issuer_key_id = hex::decode(data["issuer_key_id"].as_str().expect("issuer key id"))
        .expect("issuer key id hex");
    let nonce = STANDARD
        .decode(data["nonce"].as_str().expect("nonce"))
        .expect("nonce base64");
    Allowance {
        schema_version: payment_engine::SCHEMA_VERSION,
        issuer_key_id,
        allowance_id: allowance_id.as_bytes().to_vec(),
        nonce,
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
    expires_at: i64,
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
        expires_at,
        chain_context: CHAIN_CONTEXT.to_owned(),
    }
}

fn qr_item(
    allowance: &Allowance,
    allowance_signature: [u8; 64],
    payment: &Payment,
    payment_signature: [u8; 64],
) -> (String, String) {
    let qr =
        payment_engine::encode_qr(payment, &payment_signature, allowance, &allowance_signature)
            .expect("encode qr");
    (
        payment_engine::tx_id(payment).expect("tx id"),
        STANDARD.encode(qr),
    )
}

fn signed_qr(allowance: &Allowance, device_seed: [u8; 32], payment: &Payment) -> (String, String) {
    let allowance_signature =
        payment_engine::sign_with_seed(&ISSUER_SEED, allowance).expect("sign allowance");
    let payment_signature =
        payment_engine::sign_with_seed(&device_seed, payment).expect("sign payment");
    qr_item(allowance, allowance_signature, payment, payment_signature)
}

async fn sync(
    app: &Router,
    token: Option<&str>,
    batch_id: Uuid,
    items: Vec<Value>,
) -> (StatusCode, Value) {
    let (status, _, body) = call(
        app,
        "POST",
        "/transactions/sync",
        token,
        Some(json!({ "batch_id": batch_id, "items": items })),
    )
    .await;
    (status, body)
}

async fn sync_with_idempotency(
    app: &Router,
    token: &str,
    key: &str,
    batch_id: Uuid,
    items: Vec<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder()
        .method("POST")
        .uri("/transactions/sync")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header("Idempotency-Key", key)
        .header(header::CONTENT_TYPE, "application/json");
    let body = json!({ "batch_id": batch_id, "items": items });
    let response = app
        .clone()
        .oneshot(builder.body(Body::from(body.to_string())).expect("request"))
        .await
        .expect("router response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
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

#[tokio::test]
async fn accepted_item_is_held_and_duplicate_replay_returns_prior_status() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config(100)));
    let (user_id, wallet_id, token) = register(&app, &phone()).await;
    let (_, recipient_wallet_id, _) = register(&app, &phone()).await;
    let (device_id, device_seed) = enrol_device(&app, user_id, &token).await;
    let allowance = issue_allowance(&app, &token, device_id, wallet_id, device_seed, 5_000).await;

    let payment = payment_for(
        &allowance,
        recipient_wallet_id,
        3_000,
        1,
        allowance.expires_at - 1,
    );
    let (tx_id, qr_b64) = signed_qr(&allowance, device_seed, &payment);
    let batch_id = Uuid::new_v4();

    let (status, body) = sync(&app, Some(&token), batch_id, vec![item(&tx_id, &qr_b64)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = item_status(&body, &tx_id);
    assert_eq!(result["status"], "BLOCKCHAIN_SUBMISSION");
    assert!(result["code"].is_null());
    assert_eq!(result["chain_status"], "held");

    let row = sqlx_core::query::query(
        "SELECT t.state, o.status AS outbox_status, o.held_until, a.consumed_minor, \
                d.last_counter \
         FROM transactions t \
         JOIN blockchain_outbox o ON o.tx_id = t.tx_id \
         JOIN offline_allowances a ON a.allowance_id = t.allowance_id \
         JOIN devices d ON d.id = t.sender_device_id \
         WHERE t.tx_id = $1",
    )
    .bind(&tx_id)
    .fetch_one(&pool)
    .await
    .expect("transaction row");
    assert_eq!(row.get::<String, _>("state"), "BLOCKCHAIN_SUBMISSION");
    assert_eq!(row.get::<String, _>("outbox_status"), "held");
    assert_eq!(row.get::<i64, _>("consumed_minor"), 3_000);
    assert_eq!(row.get::<i64, _>("last_counter"), 1);
    assert!(row.get::<i64, _>("held_until") > chrono::Utc::now().timestamp());

    // Replaying the same item is idempotent and returns the stored status.
    let (status, body) = sync(&app, Some(&token), batch_id, vec![item(&tx_id, &qr_b64)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = item_status(&body, &tx_id);
    assert_eq!(result["status"], "BLOCKCHAIN_SUBMISSION");
    assert_eq!(result["code"], "DUPLICATE_TX");
    assert_eq!(result["chain_status"], "held");

    let count: i64 =
        sqlx_core::query::query("SELECT count(*) AS n FROM transactions WHERE tx_id = $1")
            .bind(&tx_id)
            .fetch_one(&pool)
            .await
            .expect("count")
            .get("n");
    assert_eq!(count, 1);
}

#[tokio::test]
async fn sync_idempotency_key_replays_from_db_and_rejects_a_changed_body() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config(100)));
    let (user_id, wallet_id, token) = register(&app, &phone()).await;
    let (_, recipient_wallet_id, _) = register(&app, &phone()).await;
    let (device_id, device_seed) = enrol_device(&app, user_id, &token).await;
    let allowance = issue_allowance(&app, &token, device_id, wallet_id, device_seed, 5_000).await;

    let payment = payment_for(
        &allowance,
        recipient_wallet_id,
        3_000,
        1,
        allowance.expires_at - 1,
    );
    let (tx_id, qr_b64) = signed_qr(&allowance, device_seed, &payment);
    let batch_id = Uuid::new_v4();
    let key = Uuid::new_v4().to_string();

    let (status, body) =
        sync_with_idempotency(&app, &token, &key, batch_id, vec![item(&tx_id, &qr_b64)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        item_status(&body, &tx_id)["status"],
        "BLOCKCHAIN_SUBMISSION"
    );

    // Same key and body: the item is reprocessed from DB, so it is now a
    // duplicate, and the effects are not applied twice.
    let (status, body) =
        sync_with_idempotency(&app, &token, &key, batch_id, vec![item(&tx_id, &qr_b64)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(item_status(&body, &tx_id)["code"], "DUPLICATE_TX");

    let count: i64 =
        sqlx_core::query::query("SELECT count(*) AS n FROM transactions WHERE tx_id = $1")
            .bind(&tx_id)
            .fetch_one(&pool)
            .await
            .expect("count")
            .get("n");
    assert_eq!(count, 1);

    // Same key under a different body is rejected before any item is touched.
    let (status, body) = sync_with_idempotency(
        &app,
        &token,
        &key,
        Uuid::new_v4(),
        vec![item(&tx_id, &qr_b64)],
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "IDEMPOTENCY_CONFLICT");

    // A malformed key is a client error, not a silent no-op.
    let (status, body) = sync_with_idempotency(
        &app,
        &token,
        "not-a-uuid",
        batch_id,
        vec![item(&tx_id, &qr_b64)],
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "PAYLOAD_MALFORMED");
}

#[tokio::test]
async fn one_bad_item_does_not_block_the_next_and_counter_replay_is_a_conflict() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config(100)));
    let (user_id, wallet_id, token) = register(&app, &phone()).await;
    let (_, recipient_wallet_id, _) = register(&app, &phone()).await;
    let (device_id, device_seed) = enrol_device(&app, user_id, &token).await;
    let allowance = issue_allowance(&app, &token, device_id, wallet_id, device_seed, 5_000).await;

    let first = payment_for(
        &allowance,
        recipient_wallet_id,
        1_000,
        1,
        allowance.expires_at - 1,
    );
    let (first_tx, first_qr) = signed_qr(&allowance, device_seed, &first);

    // Different bytes, same counter: a conflicting claim after the first item.
    let conflicting = payment_for(
        &allowance,
        recipient_wallet_id,
        2_000,
        1,
        allowance.expires_at - 1,
    );
    let (conflict_tx, conflict_qr) = signed_qr(&allowance, device_seed, &conflicting);

    let (status, body) = sync(
        &app,
        Some(&token),
        Uuid::new_v4(),
        vec![item(&first_tx, &first_qr), item(&conflict_tx, &conflict_qr)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        item_status(&body, &first_tx)["status"],
        "BLOCKCHAIN_SUBMISSION"
    );
    let conflict = item_status(&body, &conflict_tx);
    assert_eq!(conflict["status"], "REVIEW_REQUIRED");
    assert_eq!(conflict["code"], "COUNTER_REPLAY");
    assert!(conflict.get("chain_status").is_none());
}

#[tokio::test]
async fn rejects_expired_bad_signature_unknown_recipient_and_revoked_device() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config(100)));
    let (user_id, wallet_id, token) = register(&app, &phone()).await;
    let (_, recipient_wallet_id, _) = register(&app, &phone()).await;
    let (device_id, device_seed) = enrol_device(&app, user_id, &token).await;
    let allowance = issue_allowance(&app, &token, device_id, wallet_id, device_seed, 5_000).await;

    let now = chrono::Utc::now().timestamp();
    let expired = payment_for(&allowance, recipient_wallet_id, 500, 1, now - 1);
    let (expired_tx, expired_qr) = signed_qr(&allowance, device_seed, &expired);

    let bad_signature = payment_for(&allowance, recipient_wallet_id, 500, 2, now + 600);
    let (bad_tx, bad_qr) = qr_item(
        &allowance,
        payment_engine::sign_with_seed(&ISSUER_SEED, &allowance).expect("sign allowance"),
        &bad_signature,
        [0u8; 64],
    );

    let unknown = payment_for(&allowance, Uuid::new_v4(), 500, 3, now + 600);
    let (unknown_tx, unknown_qr) = signed_qr(&allowance, device_seed, &unknown);

    let (status, body) = sync(
        &app,
        Some(&token),
        Uuid::new_v4(),
        vec![
            item(&expired_tx, &expired_qr),
            item(&bad_tx, &bad_qr),
            item(&unknown_tx, &unknown_qr),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    assert_eq!(item_status(&body, &expired_tx)["code"], "EXPIRED");
    assert_eq!(item_status(&body, &bad_tx)["code"], "SIGNATURE_INVALID");
    assert_eq!(item_status(&body, &unknown_tx)["code"], "RECIPIENT_UNKNOWN");

    // Revocation is checked before admission for later items.
    let revoked = payment_for(&allowance, recipient_wallet_id, 500, 4, now + 600);
    let (revoked_tx, revoked_qr) = signed_qr(&allowance, device_seed, &revoked);
    sqlx_core::query::query(
        "UPDATE devices SET status = 'revoked', revoked_at = now() WHERE id = $1",
    )
    .bind(device_id)
    .execute(&pool)
    .await
    .expect("revoke device in test");

    let (status, body) = sync(
        &app,
        Some(&token),
        Uuid::new_v4(),
        vec![item(&revoked_tx, &revoked_qr)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        item_status(&body, &revoked_tx)["code"],
        "DEVICE_KEY_REVOKED"
    );
}

#[tokio::test]
async fn exhausted_allowance_and_foreign_device_are_reported_per_item() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config(100)));
    let (owner_id, owner_wallet, owner_token) = register(&app, &phone()).await;
    let (_, recipient_wallet_id, _) = register(&app, &phone()).await;
    let (owner_device, owner_seed) = enrol_device(&app, owner_id, &owner_token).await;
    let allowance = issue_allowance(
        &app,
        &owner_token,
        owner_device,
        owner_wallet,
        owner_seed,
        1_000,
    )
    .await;

    let spend = payment_for(
        &allowance,
        recipient_wallet_id,
        1_000,
        1,
        allowance.expires_at - 1,
    );
    let (spend_tx, spend_qr) = signed_qr(&allowance, owner_seed, &spend);

    let extra = payment_for(
        &allowance,
        recipient_wallet_id,
        1,
        2,
        allowance.expires_at - 1,
    );
    let (extra_tx, extra_qr) = signed_qr(&allowance, owner_seed, &extra);

    let (other_id, other_wallet_id, other_token) = register(&app, &phone()).await;
    let (other_device, other_seed) = enrol_device(&app, other_id, &other_token).await;
    let other_allowance = issue_allowance(
        &app,
        &other_token,
        other_device,
        other_wallet_id,
        other_seed,
        1_000,
    )
    .await;
    let foreign = payment_for(
        &other_allowance,
        recipient_wallet_id,
        1,
        1,
        other_allowance.expires_at - 1,
    );
    // The QR is well signed, but its sender device belongs to another account;
    // the route rejects ownership before any admission decision.
    let (foreign_tx, foreign_qr) = signed_qr(&other_allowance, other_seed, &foreign);

    let (status, body) = sync(
        &app,
        Some(&owner_token),
        Uuid::new_v4(),
        vec![
            item(&spend_tx, &spend_qr),
            item(&extra_tx, &extra_qr),
            item(&foreign_tx, &foreign_qr),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        item_status(&body, &spend_tx)["status"],
        "BLOCKCHAIN_SUBMISSION"
    );
    let exhausted = item_status(&body, &extra_tx);
    assert_eq!(exhausted["status"], "REVIEW_REQUIRED");
    assert_eq!(exhausted["code"], "ALLOWANCE_EXHAUSTED");
    assert_eq!(
        item_status(&body, &foreign_tx)["code"],
        "DEVICE_NOT_REGISTERED"
    );
}

#[tokio::test]
async fn batch_cap_is_enforced_and_auth_is_required() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config(1)));
    let (_, _, token) = register(&app, &phone()).await;

    let (status, body) = sync(
        &app,
        Some(&token),
        Uuid::new_v4(),
        vec![item("x", "AA"), item("y", "AA")],
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
    assert_eq!(body["error"]["code"], "PAYLOAD_TOO_LARGE");

    let (status, body) = sync(&app, None, Uuid::new_v4(), vec![item("x", "AA")]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "AUTH_INVALID");
}

async fn verify(
    app: &Router,
    token: Option<&str>,
    tx_id: &str,
    qr_b64: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = call(
        app,
        "POST",
        "/transactions/verify",
        token,
        Some(json!({ "tx_id": tx_id, "qr_b64": qr_b64 })),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn verify_preflights_without_writing_and_reports_engine_codes() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config(100)));
    let (user_id, wallet_id, token) = register(&app, &phone()).await;
    let (_, recipient_wallet_id, _) = register(&app, &phone()).await;
    let (device_id, device_seed) = enrol_device(&app, user_id, &token).await;
    let allowance = issue_allowance(&app, &token, device_id, wallet_id, device_seed, 5_000).await;

    let payment = payment_for(
        &allowance,
        recipient_wallet_id,
        3_000,
        1,
        allowance.expires_at - 1,
    );
    let (tx_id, qr_b64) = signed_qr(&allowance, device_seed, &payment);

    let (status, body) = verify(&app, Some(&token), &tx_id, &qr_b64).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["valid"], true, "{body}");
    assert_eq!(body["data"]["tx_id"], tx_id);
    assert!(body["data"]["code"].is_null(), "{body}");

    // No writes: preflight never advances the counter, consumes the allowance or
    // records a transaction.
    let row = sqlx_core::query::query(
        "SELECT d.last_counter, a.consumed_minor, \
                (SELECT count(*) FROM transactions WHERE tx_id = $3) AS tx_rows \
         FROM devices d JOIN offline_allowances a ON a.device_id = d.id \
         WHERE d.id = $1 AND a.allowance_id = $2",
    )
    .bind(device_id)
    .bind(Uuid::from_slice(&allowance.allowance_id).expect("allowance uuid"))
    .bind(&tx_id)
    .fetch_one(&pool)
    .await
    .expect("read state");
    assert_eq!(row.try_get::<i64, _>("last_counter").unwrap(), 0);
    assert_eq!(row.try_get::<i64, _>("consumed_minor").unwrap(), 0);
    assert_eq!(row.try_get::<i64, _>("tx_rows").unwrap(), 0);

    let mismatched = Uuid::new_v4().simple().to_string();
    let (status, body) = verify(&app, Some(&token), &mismatched, &qr_b64).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["valid"], false, "{body}");
    assert_eq!(body["data"]["code"], "TX_ID_MISMATCH", "{body}");

    let expired = payment_for(
        &allowance,
        recipient_wallet_id,
        500,
        2,
        chrono::Utc::now().timestamp() - 10,
    );
    let (expired_tx, expired_qr) = signed_qr(&allowance, device_seed, &expired);
    let (status, body) = verify(&app, Some(&token), &expired_tx, &expired_qr).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["valid"], false, "{body}");
    assert_eq!(body["data"]["code"], "EXPIRED", "{body}");

    let allowance_signature =
        payment_engine::sign_with_seed(&ISSUER_SEED, &allowance).expect("allowance signature");
    let wrong_seed = random_seed();
    let bad_signature =
        payment_engine::sign_with_seed(&wrong_seed, &payment).expect("bad signature");
    let (bad_tx, bad_qr) = qr_item(&allowance, allowance_signature, &payment, bad_signature);
    let (status, body) = verify(&app, Some(&token), &bad_tx, &bad_qr).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["valid"], false, "{body}");
    assert_eq!(body["data"]["code"], "SIGNATURE_INVALID", "{body}");

    let (status, body) = verify(&app, None, &tx_id, &qr_b64).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[tokio::test]
async fn verify_is_scoped_to_the_callers_device_and_rate_limited() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config(100)));
    let (user_id, wallet_id, token) = register(&app, &phone()).await;
    let (_, recipient_wallet_id, _) = register(&app, &phone()).await;
    let (_, _, other_token) = register(&app, &phone()).await;
    let (device_id, device_seed) = enrol_device(&app, user_id, &token).await;
    let allowance = issue_allowance(&app, &token, device_id, wallet_id, device_seed, 5_000).await;
    let payment = payment_for(
        &allowance,
        recipient_wallet_id,
        3_000,
        1,
        allowance.expires_at - 1,
    );
    let (tx_id, qr_b64) = signed_qr(&allowance, device_seed, &payment);

    let (status, body) = verify(&app, Some(&token), &tx_id, &qr_b64).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["valid"], true, "{body}");

    // Another account cannot use verify to probe the owner's payment or
    // allowance: foreign IDs collapse to the same invalid result.
    let (status, body) = verify(&app, Some(&other_token), &tx_id, &qr_b64).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["valid"], false, "{body}");
    assert_eq!(body["data"]["code"], "DEVICE_NOT_REGISTERED", "{body}");

    // Preflight has a per-user budget: 60 requests per 15 minutes. The probe
    // above used one slot, so 59 more succeed and the next is rate-limited.
    let malformed_qr = STANDARD.encode(b"not-an-ofpay-qr");
    for attempt in 1..=59 {
        let (status, body) = verify(&app, Some(&other_token), "aa", &malformed_qr).await;
        assert_eq!(status, StatusCode::OK, "attempt {attempt}: {body}");
        assert_eq!(body["data"]["valid"], false, "attempt {attempt}: {body}");
    }
    let (status, body) = verify(&app, Some(&other_token), "aa", &malformed_qr).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["error"]["code"], "RATE_LIMITED");
    assert!(
        body["error"]["details"]["retry_after_secs"]
            .as_u64()
            .is_some_and(|seconds| seconds > 0),
        "{body}"
    );
}

#[tokio::test]
async fn history_and_detail_are_scoped_to_participants_and_paginate() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config(100)));
    let (user_id, wallet_id, token) = register(&app, &phone()).await;
    let (_, recipient_wallet_id, recipient_token) = register(&app, &phone()).await;
    let (_, outsider_wallet_id, outsider_token) = register(&app, &phone()).await;
    let (device_id, device_seed) = enrol_device(&app, user_id, &token).await;
    let allowance = issue_allowance(&app, &token, device_id, wallet_id, device_seed, 5_000).await;

    let mut synced = Vec::new();
    for counter in 1..=3u64 {
        let payment = payment_for(
            &allowance,
            recipient_wallet_id,
            100,
            counter,
            allowance.expires_at - 1,
        );
        let (tx_id, qr_b64) = signed_qr(&allowance, device_seed, &payment);
        let (status, body) = sync(
            &app,
            Some(&token),
            Uuid::new_v4(),
            vec![item(&tx_id, &qr_b64)],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            item_status(&body, &tx_id)["status"],
            "BLOCKCHAIN_SUBMISSION"
        );
        synced.push(tx_id);
    }

    let (status, _, body) = call(&app, "GET", "/transactions?limit=2", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let page = body["data"]["transactions"]
        .as_array()
        .expect("transactions");
    assert_eq!(page.len(), 2, "{body}");
    assert_eq!(page[0]["direction"], "sent");
    assert_eq!(
        page[0]["counterparty_wallet_id"],
        recipient_wallet_id.to_string()
    );
    assert_eq!(page[0]["status"], "BLOCKCHAIN_SUBMISSION");
    assert_eq!(page[0]["chain_status"], "held");
    assert_eq!(page[0]["amount_minor"], 100);
    let cursor = body["data"]["next_cursor"].as_str().expect("next cursor");

    let (status, _, body) = call(
        &app,
        "GET",
        &format!("/transactions?limit=2&cursor={cursor}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let second = body["data"]["transactions"]
        .as_array()
        .expect("transactions");
    assert_eq!(second.len(), 1, "{body}");
    assert!(body["data"]["next_cursor"].is_null(), "{body}");
    assert_ne!(page[0]["tx_id"], second[0]["tx_id"]);
    assert_ne!(page[1]["tx_id"], second[0]["tx_id"]);

    let (status, _, body) = call(
        &app,
        "GET",
        "/transactions?status=REJECTED",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["transactions"]
            .as_array()
            .expect("transactions")
            .len(),
        0
    );

    let (status, _, body) = call(&app, "GET", "/transactions?limit=0", Some(&token), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "PAYLOAD_MALFORMED");

    let (status, _, body) = call(
        &app,
        "GET",
        "/transactions?status=BOGUS",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "PAYLOAD_MALFORMED");

    let (status, _, body) = call(
        &app,
        "GET",
        &format!("/transactions/{}", synced[0]),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["tx_id"], synced[0]);
    assert_eq!(body["data"]["direction"], "sent");
    assert_eq!(body["data"]["sender_key_id"].as_str().unwrap().len(), 16);
    assert_eq!(body["data"]["batch_id"].as_str().unwrap().len(), 36);

    let (status, _, body) = call(
        &app,
        "GET",
        &format!("/transactions/{}", synced[0]),
        Some(&recipient_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["direction"], "received");
    assert_eq!(
        body["data"]["counterparty_wallet_id"],
        wallet_id.to_string()
    );

    let (status, _, body) = call(
        &app,
        "GET",
        &format!("/transactions/{}", synced[0]),
        Some(&outsider_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, _, body) = call(&app, "GET", "/transactions", Some(&outsider_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["transactions"]
            .as_array()
            .expect("transactions")
            .len(),
        0,
        "outsider wallet {outsider_wallet_id} must not see others' history"
    );

    let (status, _, body) = call(&app, "GET", "/transactions", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

/// Strict `YYYY-MM-DDTHH:MM:SSZ`: the shape `meta_now()` produces and the one
/// the phone's `ServerClock` parses. Returns the stamp.
fn server_time_secs(body: &Value) -> String {
    let stamp = body["meta"]["server_time"]
        .as_str()
        .unwrap_or_else(|| panic!("meta.server_time missing: {body}"));
    assert_eq!(stamp.len(), 20, "expected second precision: {stamp}");
    for (index, byte) in stamp.bytes().enumerate() {
        let expected = match index {
            4 | 7 => b'-',
            10 => b'T',
            13 | 16 => b':',
            19 => b'Z',
            _ => {
                assert!(byte.is_ascii_digit(), "unexpected byte in {stamp}");
                continue;
            }
        };
        assert_eq!(byte, expected, "unexpected byte in {stamp}");
    }
    stamp.to_owned()
}

/// B4: every response carries `meta.server_time`, and an idempotent replay
/// regenerates it instead of copying the stored row (`docs/API.md` §1, §3.4).
/// The phone treats this field as its only trusted clock source, so a replay
/// that echoed the original timestamp would quietly move a client's clock
/// backwards.
#[tokio::test]
async fn meta_server_time_is_fresh_on_replay_and_present_on_error() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config(100)));
    let (user_id, wallet_id, token) = register(&app, &phone()).await;
    let (_, recipient_wallet_id, _) = register(&app, &phone()).await;
    let (device_id, device_seed) = enrol_device(&app, user_id, &token).await;
    let allowance = issue_allowance(&app, &token, device_id, wallet_id, device_seed, 5_000).await;
    let payment = payment_for(
        &allowance,
        recipient_wallet_id,
        1_000,
        1,
        allowance.expires_at - 1,
    );
    let (tx_id, qr_b64) = signed_qr(&allowance, device_seed, &payment);
    let batch_id = Uuid::new_v4();
    let key = Uuid::new_v4().to_string();

    let (status, first) =
        sync_with_idempotency(&app, &token, &key, batch_id, vec![item(&tx_id, &qr_b64)]).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let first_stamp = server_time_secs(&first);

    // Second precision: wait for the next second so "fresh" is observable.
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;

    let (status, replay) =
        sync_with_idempotency(&app, &token, &key, batch_id, vec![item(&tx_id, &qr_b64)]).await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    let replay_stamp = server_time_secs(&replay);
    assert!(
        replay_stamp > first_stamp,
        "replay must regenerate meta.server_time: first {first_stamp}, replay {replay_stamp}"
    );

    // The error envelope carries the same field for the same reason.
    let (status, body) = sync_with_idempotency(
        &app,
        &token,
        "not-a-uuid",
        batch_id,
        vec![item(&tx_id, &qr_b64)],
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "PAYLOAD_MALFORMED");
    server_time_secs(&body);
}
