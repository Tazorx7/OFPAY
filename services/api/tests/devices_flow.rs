//! Device enrolment, challenge and key-rotation integration tests.
//!
//! Requires `DATABASE_URL` (the `rust` CI job provides it). Each test uses its
//! own pool (separate Tokio runtimes) and random phone/device ids.

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use http_body_util::BodyExt as _;
use ofpay_api::config::IssuerKey;
use ofpay_api::{app, AppState, Config};
use payment_engine::Challenge;
use rand::RngCore;
use serde_json::{json, Value};
use sqlx_core::row::Row;
use sqlx_postgres::{PgPool, PgPoolOptions};
use tower::ServiceExt as _;
use uuid::Uuid;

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
        issuer_seed: None,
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

fn test_app(pool: PgPool) -> Router {
    app(AppState::new(pool, test_config()))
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

async fn challenge(app: &Router, token: &str) -> Vec<u8> {
    let (status, _, body) = call(app, "GET", "/devices/challenge", Some(token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"]["expires_at"]
        .as_str()
        .expect("expires_at")
        .ends_with('Z'));
    STANDARD
        .decode(body["data"]["challenge"].as_str().expect("challenge"))
        .expect("base64 nonce")
}

fn random_seed() -> [u8; 32] {
    let mut seed = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut seed);
    seed
}

fn key_material(seed: &[u8; 32]) -> (String, String, [u8; 32]) {
    let public_key = payment_engine::public_key_from_seed(seed);
    (
        hex::encode(payment_engine::key_id(&public_key)),
        STANDARD.encode(public_key),
        public_key,
    )
}

fn sign_challenge(
    seed: &[u8; 32],
    user_id: Uuid,
    device_id: Uuid,
    public_key: [u8; 32],
    nonce: &[u8],
) -> String {
    let challenge = Challenge {
        schema_version: payment_engine::SCHEMA_VERSION,
        user_id: user_id.as_bytes().to_vec(),
        device_id: device_id.as_bytes().to_vec(),
        public_key: public_key.to_vec(),
        challenge: nonce.to_vec(),
    };
    let signature = payment_engine::sign_with_seed(seed, &challenge).expect("sign challenge");
    STANDARD.encode(signature)
}

fn enrol_body(device_id: Uuid, key_id: &str, public_key_b64: &str, proof_b64: &str) -> Value {
    json!({
        "device_id": device_id,
        "key_id": key_id,
        "algorithm": "Ed25519",
        "public_key_b64": public_key_b64,
        "proof_b64": proof_b64
    })
}

async fn enrol(app: &Router, token: &str, user_id: Uuid, seed: &[u8; 32]) -> (Uuid, String) {
    let device_id = Uuid::new_v4();
    let nonce = challenge(app, token).await;
    let (key_id, public_key_b64, public_key) = key_material(seed);
    let proof = sign_challenge(seed, user_id, device_id, public_key, &nonce);

    let (status, _, body) = call(
        app,
        "POST",
        "/devices",
        Some(token),
        Some(enrol_body(device_id, &key_id, &public_key_b64, &proof)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["device_id"], device_id.to_string());
    assert_eq!(body["data"]["key_id"], key_id);
    assert_eq!(body["data"]["status"], "active");
    (device_id, key_id)
}

#[tokio::test]
async fn enrolment_registers_an_active_key_for_the_user() {
    let pool = pool().await;
    let app = test_app(pool.clone());
    let (user_id, token) = register(&app).await;
    let seed = random_seed();

    let (device_id, key_id) = enrol(&app, &token, user_id, &seed).await;

    let device =
        sqlx_core::query::query("SELECT user_id, status, last_counter FROM devices WHERE id = $1")
            .bind(device_id)
            .fetch_one(&pool)
            .await
            .expect("device row");
    assert_eq!(device.try_get::<Uuid, _>("user_id").expect("user"), user_id);
    assert_eq!(
        device.try_get::<String, _>("status").expect("status"),
        "active"
    );
    assert_eq!(
        device.try_get::<i64, _>("last_counter").expect("counter"),
        0
    );

    let keys = sqlx_core::query::query(
        "SELECT key_id, status, valid_to FROM device_public_keys WHERE device_id = $1",
    )
    .bind(device_id)
    .fetch_all(&pool)
    .await
    .expect("keys");
    assert_eq!(keys.len(), 1);
    assert_eq!(
        keys[0].try_get::<String, _>("status").expect("status"),
        "active"
    );
    assert!(keys[0]
        .try_get::<Option<chrono::DateTime<chrono::Utc>>, _>("valid_to")
        .expect("valid_to")
        .is_none());
    assert_eq!(
        hex::encode(
            keys[0]
                .try_get::<Vec<u8>, _>("key_id")
                .expect("stored key id")
        ),
        key_id
    );
}

#[tokio::test]
async fn device_key_lookup_returns_the_registered_public_key() {
    let app = test_app(pool().await);
    let (user_id, token) = register(&app).await;
    let seed = random_seed();
    let (device_id, key_id) = enrol(&app, &token, user_id, &seed).await;
    let (_, public_key_b64, _) = key_material(&seed);

    let (status, _, body) = call(
        &app,
        "GET",
        &format!("/devices/keys/{key_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["key_id"], key_id);
    assert_eq!(body["data"]["device_id"], device_id.to_string());
    assert_eq!(body["data"]["public_key_b64"], public_key_b64);
    assert_eq!(body["data"]["status"], "active");
    assert!(body["data"]["valid_from"]
        .as_str()
        .expect("valid_from")
        .ends_with('Z'));
    assert!(body["data"]["valid_to"].is_null());

    let (status, _, body) = call(
        &app,
        "GET",
        "/devices/keys/0000000000000000",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, _, _) = call(&app, "GET", &format!("/devices/keys/{key_id}"), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn challenge_is_single_use() {
    let app = test_app(pool().await);
    let (user_id, token) = register(&app).await;
    let seed = random_seed();
    let device_id = Uuid::new_v4();

    let nonce = challenge(&app, &token).await;
    let (key_id, public_key_b64, public_key) = key_material(&seed);
    let proof = sign_challenge(&seed, user_id, device_id, public_key, &nonce);

    let body = enrol_body(device_id, &key_id, &public_key_b64, &proof);
    let (status, _, first) = call(&app, "POST", "/devices", Some(&token), Some(body.clone())).await;
    assert_eq!(status, StatusCode::CREATED, "{first}");

    let (status, _, replay) = call(&app, "POST", "/devices", Some(&token), Some(body)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{replay}");
    assert_eq!(replay["error"]["code"], "PAYLOAD_MALFORMED");
    assert_eq!(replay["error"]["details"]["reason"], "challenge_required");
}

#[tokio::test]
async fn bad_proof_does_not_consume_the_challenge() {
    let app = test_app(pool().await);
    let (user_id, token) = register(&app).await;
    let seed = random_seed();
    let device_id = Uuid::new_v4();

    let nonce = challenge(&app, &token).await;
    let (key_id, public_key_b64, public_key) = key_material(&seed);
    let mut proof = payment_engine::sign_with_seed(
        &seed,
        &Challenge {
            schema_version: payment_engine::SCHEMA_VERSION,
            user_id: user_id.as_bytes().to_vec(),
            device_id: device_id.as_bytes().to_vec(),
            public_key: public_key.to_vec(),
            challenge: nonce.clone(),
        },
    )
    .expect("sign");
    proof[0] ^= 0xff;

    let (status, _, bad) = call(
        &app,
        "POST",
        "/devices",
        Some(&token),
        Some(enrol_body(
            device_id,
            &key_id,
            &public_key_b64,
            &STANDARD.encode(proof),
        )),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    assert_eq!(bad["error"]["code"], "SIGNATURE_INVALID");

    // The failed attempt rolled back, so the same challenge still works.
    let good = sign_challenge(&seed, user_id, device_id, public_key, &nonce);
    let (status, _, body) = call(
        &app,
        "POST",
        "/devices",
        Some(&token),
        Some(enrol_body(device_id, &key_id, &public_key_b64, &good)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn rotation_retires_the_old_key_and_keeps_the_counter() {
    let pool = pool().await;
    let app = test_app(pool.clone());
    let (user_id, token) = register(&app).await;
    let seed_a = random_seed();
    let (device_id, key_a) = enrol(&app, &token, user_id, &seed_a).await;

    sqlx_core::query::query("UPDATE devices SET last_counter = 7 WHERE id = $1")
        .bind(device_id)
        .execute(&pool)
        .await
        .expect("seed counter");

    let seed_b = random_seed();
    let nonce = challenge(&app, &token).await;
    let (key_b, public_key_b64, public_key) = key_material(&seed_b);
    let proof = sign_challenge(&seed_b, user_id, device_id, public_key, &nonce);

    let (status, _, body) = call(
        &app,
        "POST",
        &format!("/devices/{device_id}/keys"),
        Some(&token),
        Some(json!({
            "key_id": key_b,
            "algorithm": "Ed25519",
            "public_key_b64": public_key_b64,
            "proof_b64": proof
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["key_id"], key_b);
    assert_eq!(body["data"]["status"], "active");

    let keys = sqlx_core::query::query(
        "SELECT key_id, status, valid_to FROM device_public_keys \
         WHERE device_id = $1 ORDER BY created_at",
    )
    .bind(device_id)
    .fetch_all(&pool)
    .await
    .expect("keys");
    assert_eq!(keys.len(), 2);
    assert_eq!(
        hex::encode(keys[0].try_get::<Vec<u8>, _>("key_id").unwrap()),
        key_a
    );
    assert_eq!(keys[0].try_get::<String, _>("status").unwrap(), "retired");
    assert!(keys[0]
        .try_get::<Option<chrono::DateTime<chrono::Utc>>, _>("valid_to")
        .unwrap()
        .is_some());
    assert_eq!(
        hex::encode(keys[1].try_get::<Vec<u8>, _>("key_id").unwrap()),
        key_b
    );
    assert_eq!(keys[1].try_get::<String, _>("status").unwrap(), "active");

    let counter: i64 = sqlx_core::query::query("SELECT last_counter FROM devices WHERE id = $1")
        .bind(device_id)
        .fetch_one(&pool)
        .await
        .expect("device")
        .try_get("last_counter")
        .expect("counter");
    assert_eq!(counter, 7);
}

#[tokio::test]
async fn rotation_overlap_is_bounded_by_live_allowance_expiry() {
    let pool = pool().await;
    let app = test_app(pool.clone());
    let (user_id, token) = register(&app).await;
    let seed_a = random_seed();
    let (device_id, key_a) = enrol(&app, &token, user_id, &seed_a).await;

    let wallet_id: Uuid = sqlx_core::query::query("SELECT id FROM wallets WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .expect("wallet")
        .get("id");

    let now = chrono::Utc::now().timestamp();
    let expires_at = now + 600;
    let key_a_bytes = hex::decode(&key_a).expect("key hex");
    sqlx_core::query::query(
        "INSERT INTO offline_allowances \
         (allowance_id, nonce, wallet_id, device_id, key_id, issuer_key_id, \
          max_amount_minor, consumed_minor, mode, not_before, expires_at, signature) \
         VALUES ($1, $2, $3, $4, $5, $6, 5000, 0, 'multi_spend', $7, $8, $9)",
    )
    .bind(Uuid::new_v4())
    .bind(random_seed().to_vec())
    .bind(wallet_id)
    .bind(device_id)
    .bind(key_a_bytes.clone())
    .bind(random_seed()[..8].to_vec())
    .bind(now - 60)
    .bind(expires_at)
    .bind(vec![0u8; 64])
    .execute(&pool)
    .await
    .expect("insert allowance");

    let seed_b = random_seed();
    let nonce = challenge(&app, &token).await;
    let (key_b, public_key_b64, public_key) = key_material(&seed_b);
    let proof = sign_challenge(&seed_b, user_id, device_id, public_key, &nonce);
    let (status, _, body) = call(
        &app,
        "POST",
        &format!("/devices/{device_id}/keys"),
        Some(&token),
        Some(json!({
            "key_id": key_b,
            "algorithm": "Ed25519",
            "public_key_b64": public_key_b64,
            "proof_b64": proof
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let valid_to: Option<chrono::DateTime<chrono::Utc>> = sqlx_core::query::query(
        "SELECT valid_to FROM device_public_keys WHERE device_id = $1 AND key_id = $2",
    )
    .bind(device_id)
    .bind(key_a_bytes)
    .fetch_one(&pool)
    .await
    .expect("old key")
    .get("valid_to");
    let valid_to = valid_to.expect("retired key keeps a bounded overlap");
    let expected =
        chrono::DateTime::<chrono::Utc>::from_timestamp(expires_at, 0).expect("timestamp");
    assert!(
        (valid_to - expected).num_seconds().abs() <= 2,
        "valid_to {valid_to} should track the allowance expiry {expected}"
    );
    assert!(valid_to < chrono::Utc::now() + chrono::Duration::hours(24));
}

#[tokio::test]
async fn rotation_rejects_unknown_foreign_and_revoked_devices() {
    let pool = pool().await;
    let app = test_app(pool.clone());
    let (user_id, token) = register(&app).await;
    let seed = random_seed();
    let (device_id, _) = enrol(&app, &token, user_id, &seed).await;

    let seed_new = random_seed();
    let (key_new, public_key_b64, public_key) = key_material(&seed_new);

    // Unknown device id.
    let nonce = challenge(&app, &token).await;
    let unknown = Uuid::new_v4();
    let proof = sign_challenge(&seed_new, user_id, unknown, public_key, &nonce);
    let (status, _, body) = call(
        &app,
        "POST",
        &format!("/devices/{unknown}/keys"),
        Some(&token),
        Some(json!({
            "key_id": key_new,
            "algorithm": "Ed25519",
            "public_key_b64": public_key_b64,
            "proof_b64": proof
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "DEVICE_NOT_REGISTERED");

    // Another user cannot rotate this device either.
    let (_, other_token) = register(&app).await;
    let nonce = challenge(&app, &other_token).await;
    let proof = sign_challenge(&seed_new, user_id, device_id, public_key, &nonce);
    let (status, _, body) = call(
        &app,
        "POST",
        &format!("/devices/{device_id}/keys"),
        Some(&other_token),
        Some(json!({
            "key_id": key_new,
            "algorithm": "Ed25519",
            "public_key_b64": public_key_b64,
            "proof_b64": proof
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "DEVICE_NOT_REGISTERED");

    // Revoked devices are terminal until re-enrolment with a new id.
    sqlx_core::query::query(
        "UPDATE devices SET status = 'revoked', revoked_at = now() WHERE id = $1",
    )
    .bind(device_id)
    .execute(&pool)
    .await
    .expect("revoke");
    let nonce = challenge(&app, &token).await;
    let proof = sign_challenge(&seed_new, user_id, device_id, public_key, &nonce);
    let (status, _, body) = call(
        &app,
        "POST",
        &format!("/devices/{device_id}/keys"),
        Some(&token),
        Some(json!({
            "key_id": key_new,
            "algorithm": "Ed25519",
            "public_key_b64": public_key_b64,
            "proof_b64": proof
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "DEVICE_KEY_REVOKED");
}

#[tokio::test]
async fn expired_challenges_and_malformed_ids_are_rejected() {
    let pool = pool().await;
    let app = test_app(pool.clone());
    let (user_id, token) = register(&app).await;
    let device_id = Uuid::new_v4();
    let seed = random_seed();
    let (key_id, public_key_b64, public_key) = key_material(&seed);

    let nonce = challenge(&app, &token).await;
    sqlx_core::query::query(
        "UPDATE device_challenges SET expires_at = now() - interval '1 second' \
         WHERE user_id = $1 AND consumed_at IS NULL",
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("expire challenge");
    let proof = sign_challenge(&seed, user_id, device_id, public_key, &nonce);

    let (status, _, body) = call(
        &app,
        "POST",
        "/devices",
        Some(&token),
        Some(enrol_body(device_id, &key_id, &public_key_b64, &proof)),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "EXPIRED");

    let (status, _, body) = call(
        &app,
        "POST",
        "/devices",
        Some(&token),
        Some(enrol_body(Uuid::nil(), &key_id, &public_key_b64, &proof)),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "PAYLOAD_MALFORMED");
    assert_eq!(body["error"]["details"]["field"], "device_id");
}

#[tokio::test]
async fn device_endpoints_require_a_session() {
    let app = test_app(pool().await);

    let (status, _, body) = call(&app, "GET", "/devices/challenge", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "AUTH_INVALID");

    let (status, _, body) = call(
        &app,
        "POST",
        "/devices",
        None,
        Some(json!({
            "device_id": Uuid::new_v4(),
            "key_id": "0000000000000000",
            "algorithm": "Ed25519",
            "public_key_b64": STANDARD.encode([1u8; 32]),
            "proof_b64": STANDARD.encode([1u8; 64])
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "AUTH_INVALID");
}
