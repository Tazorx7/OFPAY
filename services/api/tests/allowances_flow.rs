//! Offline allowance issuance and discovery integration tests.
//!
//! Requires `DATABASE_URL` (the `rust` CI job provides it). Each test uses its
//! own pool (separate Tokio runtimes) and random phone/device ids, and a fixed
//! issuer seed so issued allowances can be verified with the engine.

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use http_body_util::BodyExt as _;
use ofpay_api::config::{IssuerKey, IssuerSeed};
use ofpay_api::{app, AppState, Config};
use payment_engine::{Allowance, AllowanceMode, Challenge};
use rand::RngCore;
use serde_json::{json, Value};
use sqlx_core::row::Row;
use sqlx_postgres::{PgPool, PgPoolOptions};
use tower::ServiceExt as _;
use uuid::Uuid;

/// Fixed issuer seed shared by every test in this file.
const ISSUER_SEED: [u8; 32] = [9u8; 32];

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

fn test_config(wallet_seed_minor: u64, allowance_cap_minor: u64) -> Config {
    Config {
        bind: "127.0.0.1:0".to_owned(),
        database_url: "unused-in-tests".to_owned(),
        allowance_cap_minor,
        wallet_seed_minor,
        contest_window_secs: 300,
        session_ttl_secs: 86_400,
        challenge_ttl_secs: 300,
        allowance_ttl_secs: 1_800,
        issuer_seed: Some(IssuerSeed::from_seed(ISSUER_SEED)),
        issuer_keys: vec![IssuerKey {
            key_id: "0001020304050607".to_owned(),
            public_key_b64: "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=".to_owned(),
            algorithm: "Ed25519",
        }],
        chain_context: "ofpay-devnet".to_owned(),
        max_sync_batch: 100,
        initial_admins: Vec::new(),
        chain: None,
    }
}

fn test_app(pool: PgPool, config: Config) -> Router {
    app(AppState::new(pool, config))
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
    call_with_idem(app, method, uri, token, body, None).await
}

async fn call_with_idem(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
    idempotency_key: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(key) = idempotency_key {
        builder = builder.header("idempotency-key", key);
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

async fn register(app: &Router) -> (Uuid, String) {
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
    let user_id = body["data"]["user_id"]
        .as_str()
        .expect("user id")
        .parse()
        .expect("uuid");
    let token = body["data"]["token"].as_str().expect("token").to_owned();
    (user_id, token)
}

fn random_seed() -> [u8; 32] {
    let mut seed = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut seed);
    seed
}

/// Registers a user and enrols a device, returning `(user_id, token, device_id, key_id)`.
async fn user_with_device(app: &Router) -> (Uuid, String, Uuid, String) {
    let (user_id, token) = register(app).await;
    let seed = random_seed();
    let public_key = payment_engine::public_key_from_seed(&seed);
    let key_id = hex::encode(payment_engine::key_id(&public_key));
    let device_id = Uuid::new_v4();

    let (status, _, body) = call(app, "GET", "/devices/challenge", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let nonce = STANDARD
        .decode(body["data"]["challenge"].as_str().expect("challenge"))
        .expect("base64 nonce");

    let challenge = Challenge {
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
        Some(&token),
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
    (user_id, token, device_id, key_id)
}

async fn issue(
    app: &Router,
    token: &str,
    device_id: Uuid,
    amount_minor: u64,
    idempotency_key: Option<&str>,
) -> (StatusCode, Value) {
    let (status, _, body) = call_with_idem(
        app,
        "POST",
        "/allowances",
        Some(token),
        Some(json!({ "device_id": device_id, "amount_minor": amount_minor })),
        idempotency_key,
    )
    .await;
    (status, body)
}

async fn wallet(pool: &PgPool, user_id: Uuid) -> (Uuid, i64, i64, i64) {
    let row = sqlx_core::query::query(
        "SELECT id, available_minor, reserved_minor, version FROM wallets WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
    .expect("wallet row");
    (
        row.try_get("id").expect("wallet id"),
        row.try_get("available_minor").expect("available"),
        row.try_get("reserved_minor").expect("reserved"),
        row.try_get("version").expect("version"),
    )
}

#[tokio::test]
async fn issuance_reserves_funds_and_returns_a_verifiable_signature() {
    let pool = pool().await;
    let app = test_app(pool.clone(), test_config(500_000, 10_000));
    let (user_id, token, device_id, key_id) = user_with_device(&app).await;
    let (wallet_id, available_before, reserved_before, version_before) =
        wallet(&pool, user_id).await;
    assert_eq!(reserved_before, 0);

    let (status, body) = issue(&app, &token, device_id, 3_000, None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let data = &body["data"];
    let allowance_id: Uuid = data["allowance_id"]
        .as_str()
        .expect("allowance id")
        .parse()
        .expect("uuid");
    assert_eq!(data["max_amount_minor"].as_u64(), Some(3_000));
    assert_eq!(data["consumed_minor"].as_u64(), Some(0));
    assert_eq!(data["mode"], "multi_spend");
    let not_before = data["not_before"].as_i64().expect("not_before");
    let expires_at = data["expires_at"].as_i64().expect("expires_at");
    assert!(not_before < expires_at);

    // The signature must verify with the engine over the reconstructed allowance.
    let issuer_public = payment_engine::public_key_from_seed(&ISSUER_SEED);
    assert_eq!(
        data["issuer_key_id"].as_str().expect("issuer key id"),
        hex::encode(payment_engine::key_id(&issuer_public))
    );
    let nonce = STANDARD
        .decode(data["nonce"].as_str().expect("nonce"))
        .expect("nonce b64");
    let signature: [u8; 64] = STANDARD
        .decode(data["signature_b64"].as_str().expect("signature"))
        .expect("signature b64")
        .try_into()
        .expect("64-byte signature");
    let allowance = Allowance {
        schema_version: payment_engine::SCHEMA_VERSION,
        issuer_key_id: hex::decode(data["issuer_key_id"].as_str().unwrap()).unwrap(),
        allowance_id: allowance_id.as_bytes().to_vec(),
        nonce: nonce.clone(),
        wallet_id: wallet_id.as_bytes().to_vec(),
        device_id: device_id.as_bytes().to_vec(),
        key_id: hex::decode(&key_id).unwrap(),
        max_amount_minor: 3_000,
        currency: "GHS".to_owned(),
        not_before,
        expires_at,
        mode: AllowanceMode::MultiSpend,
    };
    payment_engine::verify_with_public(&issuer_public, &allowance, &signature)
        .expect("issued allowance signature verifies");

    let (_, available_after, reserved_after, version_after) = wallet(&pool, user_id).await;
    assert_eq!(available_after, available_before - 3_000);
    assert_eq!(reserved_after, 3_000);
    assert_eq!(version_after, version_before + 1);

    let stored = sqlx_core::query::query(
        "SELECT nonce, max_amount_minor, status, mode, signature FROM offline_allowances \
         WHERE allowance_id = $1",
    )
    .bind(allowance_id)
    .fetch_one(&pool)
    .await
    .expect("allowance row");
    assert_eq!(stored.try_get::<Vec<u8>, _>("nonce").unwrap(), nonce);
    assert_eq!(stored.try_get::<i64, _>("max_amount_minor").unwrap(), 3_000);
    assert_eq!(stored.try_get::<String, _>("status").unwrap(), "active");
    assert_eq!(stored.try_get::<String, _>("mode").unwrap(), "multi_spend");
    assert_eq!(
        stored.try_get::<Vec<u8>, _>("signature").unwrap(),
        signature
    );
}

#[tokio::test]
async fn amounts_are_capped_by_config() {
    let pool = pool().await;
    let app = test_app(pool.clone(), test_config(500_000, 10_000));
    let (user_id, token, device_id, _) = user_with_device(&app).await;

    let (status, body) = issue(&app, &token, device_id, 20_000, None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["max_amount_minor"].as_u64(), Some(10_000));

    let (_, available_after, reserved_after, _) = wallet(&pool, user_id).await;
    assert_eq!(available_after, 490_000);
    assert_eq!(reserved_after, 10_000);
}

#[tokio::test]
async fn zero_amount_is_rejected() {
    let pool = pool().await;
    let app = test_app(pool, test_config(500_000, 10_000));
    let (_, token, device_id, _) = user_with_device(&app).await;

    let (status, body) = issue(&app, &token, device_id, 0, None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "AMOUNT_INVALID");
    assert_eq!(body["error"]["details"]["field"], "amount_minor");
}

#[tokio::test]
async fn exhausted_wallet_is_rejected() {
    let pool = pool().await;
    let app = test_app(pool.clone(), test_config(100, 10_000));
    let (user_id, token, device_id, _) = user_with_device(&app).await;

    let (status, body) = issue(&app, &token, device_id, 10_000, None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // Capped to the available balance of 100.
    assert_eq!(body["data"]["max_amount_minor"].as_u64(), Some(100));
    let (_, available_after, reserved_after, _) = wallet(&pool, user_id).await;
    assert_eq!(available_after, 0);
    assert_eq!(reserved_after, 100);

    let (status, body) = issue(&app, &token, device_id, 10_000, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "ALLOWANCE_EXHAUSTED");
}

#[tokio::test]
async fn idempotency_key_replays_the_same_allowance() {
    let pool = pool().await;
    let app = test_app(pool.clone(), test_config(500_000, 10_000));
    let (user_id, token, device_id, _) = user_with_device(&app).await;
    let key = Uuid::new_v4().to_string();

    let (status, first) = issue(&app, &token, device_id, 3_000, Some(&key)).await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let first_id = first["data"]["allowance_id"].as_str().unwrap().to_owned();

    let (status, replay) = issue(&app, &token, device_id, 3_000, Some(&key)).await;
    assert_eq!(status, StatusCode::CREATED, "{replay}");
    assert_eq!(replay["data"]["allowance_id"].as_str().unwrap(), first_id);

    // The replay must not have reserved twice.
    let (_, available_after, reserved_after, _) = wallet(&pool, user_id).await;
    assert_eq!(available_after, 497_000);
    assert_eq!(reserved_after, 3_000);

    // Same key, different body -> conflict.
    let (status, body) = issue(&app, &token, device_id, 4_000, Some(&key)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "IDEMPOTENCY_CONFLICT");
}

#[tokio::test]
async fn expired_idempotency_key_is_replaced_by_a_fresh_claim() {
    let pool = pool().await;
    let app = test_app(pool.clone(), test_config(500_000, 10_000));
    let (user_id, token, device_id, _) = user_with_device(&app).await;
    let key = Uuid::new_v4().to_string();

    let (status, first) = issue(&app, &token, device_id, 1_000, Some(&key)).await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let first_id = first["data"]["allowance_id"].as_str().unwrap().to_owned();

    // Move the stored row past its retention window without running the sweep.
    sqlx_core::query::query(
        "UPDATE idempotency_keys SET expires_at = now() - interval '1 second' \
         WHERE user_id = $1 AND device_id = $2 AND scope = 'POST /allowances' AND key = $3",
    )
    .bind(user_id)
    .bind(device_id)
    .bind(&key)
    .execute(&pool)
    .await
    .expect("expire idempotency row");

    // Same key with a different body now starts a fresh claim instead of
    // conflicting with or replaying the expired row.
    let (status, second) = issue(&app, &token, device_id, 2_000, Some(&key)).await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let second_id = second["data"]["allowance_id"].as_str().unwrap().to_owned();
    assert_ne!(second_id, first_id);

    let (status, replay) = issue(&app, &token, device_id, 2_000, Some(&key)).await;
    assert_eq!(status, StatusCode::CREATED, "{replay}");
    assert_eq!(replay["data"]["allowance_id"].as_str().unwrap(), second_id);

    // The expired row was replaced rather than accumulated, and only the two
    // issued allowances are reserved.
    let rows: i64 = sqlx_core::query::query(
        "SELECT count(*) AS n FROM idempotency_keys \
         WHERE user_id = $1 AND device_id = $2 AND scope = 'POST /allowances' AND key = $3",
    )
    .bind(user_id)
    .bind(device_id)
    .bind(&key)
    .fetch_one(&pool)
    .await
    .expect("count idempotency rows")
    .get("n");
    assert_eq!(rows, 1);

    let (_, available_after, reserved_after, _) = wallet(&pool, user_id).await;
    assert_eq!(available_after, 497_000);
    assert_eq!(reserved_after, 3_000);
}

#[tokio::test]
async fn cleanup_deletes_only_expired_idempotency_records() {
    let pool = pool().await;
    let app = test_app(pool.clone(), test_config(500_000, 10_000));
    let (user_id, _token, device_id, _) = user_with_device(&app).await;

    let expired = Uuid::new_v4();
    let fresh = Uuid::new_v4();
    for (id, offset_secs) in [(expired, -1_i64), (fresh, 3_600)] {
        sqlx_core::query::query(
            "INSERT INTO idempotency_keys \
             (id, user_id, device_id, scope, key, request_hash, expires_at) \
             VALUES ($1, $2, $3, 'test', $4, $5, now() + make_interval(secs => $6))",
        )
        .bind(id)
        .bind(user_id)
        .bind(device_id)
        .bind(Uuid::new_v4().to_string())
        .bind(vec![0u8; 32])
        .bind(offset_secs as f64)
        .execute(&pool)
        .await
        .expect("insert idempotency row");
    }

    let removed = ofpay_api::idempotency::cleanup_expired(&pool)
        .await
        .expect("cleanup");
    assert!(removed >= 1, "the expired row should be removed");

    let surviving: i64 = sqlx_core::query::query(
        "SELECT count(*) AS n FROM idempotency_keys WHERE id = $1 OR id = $2",
    )
    .bind(expired)
    .bind(fresh)
    .fetch_one(&pool)
    .await
    .expect("count")
    .get("n");
    assert_eq!(surviving, 1, "only the fresh row should remain");

    let fresh_exists: i64 =
        sqlx_core::query::query("SELECT count(*) AS n FROM idempotency_keys WHERE id = $1")
            .bind(fresh)
            .fetch_one(&pool)
            .await
            .expect("count")
            .get("n");
    assert_eq!(fresh_exists, 1);
}

#[tokio::test]
async fn active_lists_owned_unexpired_allowances() {
    let pool = pool().await;
    let app = test_app(pool.clone(), test_config(500_000, 10_000));
    let (_owner_id, owner_token, device_id, _) = user_with_device(&app).await;
    let (_, other_token) = register(&app).await;

    let (status, first) = issue(&app, &owner_token, device_id, 1_000, None).await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let (status, second) = issue(&app, &owner_token, device_id, 2_000, None).await;
    assert_eq!(status, StatusCode::CREATED, "{second}");

    let (status, _, body) = call(&app, "GET", "/allowances/active", Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["allowances"].as_array().unwrap().len(), 2);
    assert!(
        body["data"]["allowances"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["consumed_minor"].as_u64() == Some(0)),
        "{body}"
    );

    // Consumed spend is exposed so a refreshed client does not reset it to 0.
    let second_id: Uuid = second["data"]["allowance_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    sqlx_core::query::query(
        "UPDATE offline_allowances SET consumed_minor = 400 WHERE allowance_id = $1",
    )
    .bind(second_id)
    .execute(&pool)
    .await
    .expect("record consumption");
    let (status, _, body) = call(&app, "GET", "/allowances/active", Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["allowances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["allowance_id"] == second_id.to_string())
            .expect("second allowance")["consumed_minor"]
            .as_u64(),
        Some(400),
        "{body}"
    );

    let uri = format!("/allowances/active?device_id={device_id}");
    let (status, _, body) = call(&app, "GET", &uri, Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["allowances"].as_array().unwrap().len(), 2);

    // Another user sees none of the owner's allowances.
    let (status, _, body) = call(&app, "GET", "/allowances/active", Some(&other_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"]["allowances"].as_array().unwrap().is_empty());

    // An expires_at in the past drops out of the active listing.
    let first_id: Uuid = first["data"]["allowance_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    sqlx_core::query::query(
        "UPDATE offline_allowances SET not_before = 1, expires_at = 2 WHERE allowance_id = $1",
    )
    .bind(first_id)
    .execute(&pool)
    .await
    .expect("expire allowance");
    let (status, _, body) = call(&app, "GET", "/allowances/active", Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["allowances"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn unknown_or_revoked_device_is_rejected() {
    let pool = pool().await;
    let app = test_app(pool.clone(), test_config(500_000, 10_000));
    let (_, owner_token, device_id, _) = user_with_device(&app).await;
    let (_, stranger_token) = register(&app).await;

    // A device that belongs to somebody else.
    let (status, body) = issue(&app, &stranger_token, device_id, 1_000, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "DEVICE_NOT_REGISTERED");

    // A revoked device is rejected before any reservation.
    sqlx_core::query::query(
        "UPDATE devices SET status = 'revoked', revoked_at = now() WHERE id = $1",
    )
    .bind(device_id)
    .execute(&pool)
    .await
    .expect("revoke device");
    let (status, body) = issue(&app, &owner_token, device_id, 1_000, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "DEVICE_KEY_REVOKED");
}

#[tokio::test]
async fn allowances_require_auth() {
    let pool = pool().await;
    let app = test_app(pool, test_config(500_000, 10_000));

    let (status, _, body) = call(&app, "GET", "/allowances/active", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "AUTH_INVALID");
}

async fn allowance_id_from(body: &Value) -> Uuid {
    body["data"]["allowance_id"]
        .as_str()
        .expect("allowance id")
        .parse()
        .expect("uuid")
}

async fn expire_allowance(
    pool: &PgPool,
    allowance_id: Uuid,
    consumed_minor: i64,
    status: &str,
    expires_at: i64,
) {
    sqlx_core::query::query(
        "UPDATE offline_allowances \
         SET not_before = $2 - 1000, expires_at = $2, consumed_minor = $3, status = $4 \
         WHERE allowance_id = $1",
    )
    .bind(allowance_id)
    .bind(expires_at)
    .bind(consumed_minor)
    .bind(status)
    .execute(pool)
    .await
    .expect("expire allowance");
}

/// Serialises the reserve-release tests. They all drive the same global scan,
/// so running them concurrently would let one test release another's rows and
/// make the wallet-balance deltas non-deterministic.
static RELEASE_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();

async fn release_guard() -> tokio::sync::MutexGuard<'static, ()> {
    RELEASE_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}

/// Runs the release scan with a limit large enough to cover leftovers from
/// earlier test runs in the shared database.
async fn run_release(pool: &PgPool) -> u64 {
    ofpay_api::release::release_expired_allowances(pool, 300, 10_000)
        .await
        .expect("release scan")
}

async fn released_minor(pool: &PgPool, allowance_id: Uuid) -> Option<i64> {
    let row = sqlx_core::query::query(
        "SELECT status, released_at, \
                (SELECT (detail->>'released_minor')::bigint FROM reconciliation_events \
                 WHERE event_type = 'allowance_released' \
                   AND detail->>'allowance_id' = $2::text \
                 ORDER BY created_at DESC LIMIT 1) AS released_minor \
         FROM offline_allowances WHERE allowance_id = $1",
    )
    .bind(allowance_id)
    .bind(allowance_id.to_string())
    .fetch_one(pool)
    .await
    .expect("allowance row");
    assert_eq!(
        row.try_get::<String, _>("status").unwrap(),
        "released",
        "allowance should be released"
    );
    assert!(row
        .try_get::<Option<chrono::DateTime<chrono::Utc>>, _>("released_at")
        .unwrap()
        .is_some());
    row.try_get("released_minor").unwrap()
}

#[tokio::test]
async fn release_returns_unused_reserve_and_is_idempotent() {
    let _guard = release_guard().await;
    let pool = pool().await;
    let app = test_app(pool.clone(), test_config(500_000, 10_000));
    let (user_id, token, device_id, _) = user_with_device(&app).await;

    let (status, body) = issue(&app, &token, device_id, 5_000, None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let allowance_id = allowance_id_from(&body).await;

    let (wallet_id, available, reserved, version) = wallet(&pool, user_id).await;
    assert_eq!((available, reserved), (495_000, 5_000));
    let _ = wallet_id;

    // Simulate 2,000 pesewas already spent and the contest window elapsed.
    expire_allowance(
        &pool,
        allowance_id,
        2_000,
        "active",
        chrono::Utc::now().timestamp() - 400,
    )
    .await;

    let released = run_release(&pool).await;
    assert!(released >= 1, "the expired allowance must be released");
    let (_, available_after, reserved_after, version_after) = wallet(&pool, user_id).await;
    // The unused 3,000 returns; the spent 2,000 stays reserved for settlement.
    assert_eq!((available_after, reserved_after), (498_000, 2_000));
    assert_eq!(version_after, version + 1);
    assert_eq!(released_minor(&pool, allowance_id).await, Some(3_000));

    // Re-running never releases the same allowance twice.
    let _ = run_release(&pool).await;
    let (_, available_final, reserved_final, _) = wallet(&pool, user_id).await;
    assert_eq!((available_final, reserved_final), (498_000, 2_000));
}

#[tokio::test]
async fn release_skips_review_and_not_yet_due_allowances() {
    let _guard = release_guard().await;
    let pool = pool().await;
    let app = test_app(pool.clone(), test_config(500_000, 10_000));
    let (user_id, token, device_id, _) = user_with_device(&app).await;

    let (_, review_body) = issue(&app, &token, device_id, 1_000, None).await;
    let review_id = allowance_id_from(&review_body).await;
    let (_, future_body) = issue(&app, &token, device_id, 1_000, None).await;
    let future_id = allowance_id_from(&future_body).await;

    expire_allowance(
        &pool,
        review_id,
        0,
        "review",
        chrono::Utc::now().timestamp() - 400,
    )
    .await;
    expire_allowance(
        &pool,
        future_id,
        0,
        "active",
        chrono::Utc::now().timestamp() + 10_000,
    )
    .await;

    let _ = run_release(&pool).await;
    let (_, available, reserved, _) = wallet(&pool, user_id).await;
    assert_eq!(
        (available, reserved),
        (498_000, 2_000),
        "review and not-yet-due allowances stay reserved"
    );

    // Once review clears, the elapsed allowance is released; the future one is not.
    sqlx_core::query::query(
        "UPDATE offline_allowances SET status = 'active' WHERE allowance_id = $1",
    )
    .bind(review_id)
    .execute(&pool)
    .await
    .expect("clear review");
    let released = run_release(&pool).await;
    assert!(released >= 1);
    let (_, available, reserved, _) = wallet(&pool, user_id).await;
    assert_eq!((available, reserved), (499_000, 1_000));
    assert_eq!(released_minor(&pool, review_id).await, Some(1_000));

    // Later the second allowance also expires and is released.
    sqlx_core::query::query(
        "UPDATE offline_allowances SET not_before = $2 - 1000, expires_at = $2 WHERE allowance_id = $1",
    )
    .bind(future_id)
    .bind(chrono::Utc::now().timestamp() - 400)
    .execute(&pool)
    .await
    .expect("expire future allowance");
    let released = run_release(&pool).await;
    assert!(released >= 1);
    let (_, available, reserved, _) = wallet(&pool, user_id).await;
    assert_eq!((available, reserved), (500_000, 0));
}

#[tokio::test]
async fn release_quarantines_a_bad_row_and_still_releases_later_rows() {
    let _guard = release_guard().await;
    let pool = pool().await;
    let app = test_app(pool.clone(), test_config(500_000, 10_000));
    let (bad_user, bad_token, bad_device, _) = user_with_device(&app).await;
    let (good_user, good_token, good_device, _) = user_with_device(&app).await;

    let (status, bad_body) = issue(&app, &bad_token, bad_device, 5_000, None).await;
    assert_eq!(status, StatusCode::CREATED, "{bad_body}");
    let bad_id = allowance_id_from(&bad_body).await;
    let (status, good_body) = issue(&app, &good_token, good_device, 2_000, None).await;
    assert_eq!(status, StatusCode::CREATED, "{good_body}");
    let good_id = allowance_id_from(&good_body).await;

    // Make the first row fail validation (`ReservedUnderflow`) and give it an
    // earlier expiry so the scan sees it before the healthy row.
    expire_allowance(
        &pool,
        bad_id,
        0,
        "active",
        chrono::Utc::now().timestamp() - 800,
    )
    .await;
    expire_allowance(
        &pool,
        good_id,
        0,
        "active",
        chrono::Utc::now().timestamp() - 400,
    )
    .await;
    sqlx_core::query::query("UPDATE wallets SET reserved_minor = 0 WHERE user_id = $1")
        .bind(bad_user)
        .execute(&pool)
        .await
        .expect("break reserved balance");

    let released = run_release(&pool).await;
    assert!(released >= 1, "the healthy row must still be released");

    let bad = sqlx_core::query::query(
        "SELECT status, release_failed_at, release_error FROM offline_allowances \
         WHERE allowance_id = $1",
    )
    .bind(bad_id)
    .fetch_one(&pool)
    .await
    .expect("bad allowance");
    assert_eq!(bad.get::<String, _>("status"), "active");
    assert!(bad
        .try_get::<Option<chrono::DateTime<chrono::Utc>>, _>("release_failed_at")
        .unwrap()
        .is_some());
    assert!(bad
        .get::<Option<String>, _>("release_error")
        .as_deref()
        .is_some_and(|message| message.contains("reserved balance is below")));

    let event = sqlx_core::query::query(
        "SELECT detail FROM reconciliation_events \
         WHERE event_type = 'allowance_release_failed' \
           AND detail->>'allowance_id' = $1 \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(bad_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("quarantine event");
    let detail: Value = event.get("detail");
    assert_eq!(detail["max_amount_minor"], 5_000);

    // The quarantined row is skipped on later scans and does not duplicate the
    // audit event.
    let _ = run_release(&pool).await;
    let events: i64 = sqlx_core::query::query(
        "SELECT count(*) AS n FROM reconciliation_events \
         WHERE event_type = 'allowance_release_failed' \
           AND detail->>'allowance_id' = $1",
    )
    .bind(bad_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("event count")
    .get("n");
    assert_eq!(events, 1);

    // The healthy allowance was released despite the earlier bad row.
    let (_, available, _, _) = wallet(&pool, good_user).await;
    assert_eq!(available, 500_000);

    // The broken wallet itself was not modified by the failed release.
    let (_, bad_available, bad_reserved, _) = wallet(&pool, bad_user).await;
    assert_eq!((bad_available, bad_reserved), (495_000, 0));
}

#[tokio::test]
async fn fully_consumed_allowance_is_closed_without_returning_money() {
    let _guard = release_guard().await;
    let pool = pool().await;
    let app = test_app(pool.clone(), test_config(500_000, 10_000));
    let (user_id, token, device_id, _) = user_with_device(&app).await;

    let (_, body) = issue(&app, &token, device_id, 1_000, None).await;
    let allowance_id = allowance_id_from(&body).await;
    expire_allowance(
        &pool,
        allowance_id,
        1_000,
        "exhausted",
        chrono::Utc::now().timestamp() - 400,
    )
    .await;

    let released = run_release(&pool).await;
    assert!(released >= 1);
    let (_, available, reserved, _) = wallet(&pool, user_id).await;
    assert_eq!(
        (available, reserved),
        (499_000, 1_000),
        "spent funds stay reserved for settlement"
    );
    assert_eq!(released_minor(&pool, allowance_id).await, Some(0));
}
