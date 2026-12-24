//! Application admin management and device-revocation integration tests.
//!
//! Requires `DATABASE_URL`. Each test uses its own pool and random phones.

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use http_body_util::BodyExt as _;
use ofpay_api::config::{InitialAdmin, IssuerSeed};
use ofpay_api::{app, AppState, Config};
use payment_engine::Challenge;
use rand::RngCore;
use serde_json::{json, Value};
use sqlx_core::row::Row;
use sqlx_postgres::{PgPool, PgPoolOptions};
use tower::ServiceExt as _;
use uuid::Uuid;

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

fn test_config(initial_admins: Vec<InitialAdmin>) -> Config {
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
        chain_context: "ofpay-devnet".to_owned(),
        max_sync_batch: 100,
        initial_admins,
        chain: None,
    }
}

fn phone() -> String {
    let value = Uuid::new_v4().as_u128() % 1_000_000_000;
    format!("+233{value:09}")
}

/// The tests share one `admins` table and the last-admin rule reads it live, so
/// concurrent bootstrap/remove calls make the outcome non-deterministic.
/// Serialise these tests; `reviews_flow` runs in a separate binary.
static ADMIN_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();

async fn admin_guard() -> tokio::sync::MutexGuard<'static, ()> {
    ADMIN_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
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

async fn register(app: &Router, phone_e164: &str) -> (Uuid, String) {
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
    let token = body["data"]["token"].as_str().expect("token").to_owned();
    (user_id, token)
}

fn random_seed() -> [u8; 32] {
    let mut seed = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut seed);
    seed
}

async fn enrol_device(app: &Router, user_id: Uuid, token: &str) -> Uuid {
    let seed = random_seed();
    let public_key = payment_engine::public_key_from_seed(&seed);
    let key_id = hex::encode(payment_engine::key_id(&public_key));
    let device_id = Uuid::new_v4();
    let (status, _, body) = call(app, "GET", "/devices/challenge", Some(token), None).await;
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
    device_id
}

#[tokio::test]
async fn bootstrap_admin_can_list_add_and_remove() {
    let _guard = admin_guard().await;
    let pool = pool().await;
    let admin_phone = phone();
    let member_phone = phone();
    let config = test_config(vec![InitialAdmin {
        user_id: None,
        phone_e164: Some(admin_phone.clone()),
        github_login: Some("Tazorx7".to_owned()),
    }]);
    // migrate+bootstrap happens in main; tests do it explicitly
    let app = app(AppState::new(pool.clone(), config.clone()));
    let (admin_id, admin_token) = register(&app, &admin_phone).await;
    let (member_id, _member_token) = register(&app, &member_phone).await;
    // bootstrap after registration (as startup would on a fresh boot that already has users)
    ofpay_api::db::bootstrap_admins(&pool, &config.initial_admins)
        .await
        .expect("bootstrap admins");

    let (status, _, body) = call(&app, "GET", "/admins", Some(&admin_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let admins = body["data"]["admins"].as_array().unwrap();
    let me = admins
        .iter()
        .find(|a| a["user_id"] == admin_id.to_string())
        .expect("bootstrapped admin present");
    assert_eq!(me["github_login"], "Tazorx7");

    // add
    let (status, _, body) = call(
        &app,
        "POST",
        "/admins",
        Some(&admin_token),
        Some(json!({"user_id": member_id, "github_login": "asarepok"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["status"], "active");
    assert_eq!(body["data"]["github_login"], "asarepok");

    // idempotent add returns the persisted admin row, including its login
    let (status, _, body) = call(
        &app,
        "POST",
        "/admins",
        Some(&admin_token),
        Some(json!({"phone_e164": member_phone})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["github_login"], "asarepok");

    // remove member
    let (status, _, body) = call(
        &app,
        "DELETE",
        &format!("/admins/{member_id}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["status"], "removed");
    assert_eq!(body["data"]["github_login"], "asarepok");

    // A later bootstrap run does not resurrect a removed admin or overwrite
    // its recorded metadata: removal stays an explicit admin action.
    ofpay_api::db::bootstrap_admins(
        &pool,
        &[InitialAdmin {
            user_id: Some(member_id),
            phone_e164: None,
            github_login: Some("changed".to_owned()),
        }],
    )
    .await
    .expect("re-bootstrap admins");
    let row = sqlx_core::query::query("SELECT status, github_login FROM admins WHERE user_id = $1")
        .bind(member_id)
        .fetch_one(&pool)
        .await
        .expect("member admin row");
    assert_eq!(row.get::<String, _>("status"), "removed");
    assert_eq!(
        row.get::<Option<String>, _>("github_login").as_deref(),
        Some("asarepok")
    );
}

#[tokio::test]
async fn non_admin_cannot_manage_admins_or_revoke() {
    let _guard = admin_guard().await;
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config(Vec::new())));
    let (user_id, token) = register(&app, &phone()).await;
    let device_id = enrol_device(&app, user_id, &token).await;

    let (status, _, body) = call(&app, "GET", "/admins", Some(&token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "FORBIDDEN");

    let (status, _, body) = call(
        &app,
        "POST",
        &format!("/devices/{device_id}/revoke"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn concurrent_removals_cannot_remove_both_last_admins() {
    let _guard = admin_guard().await;
    let pool = pool().await;
    let phone_a = phone();
    let phone_b = phone();
    let config = test_config(vec![
        InitialAdmin {
            user_id: None,
            phone_e164: Some(phone_a.clone()),
            github_login: None,
        },
        InitialAdmin {
            user_id: None,
            phone_e164: Some(phone_b.clone()),
            github_login: None,
        },
    ]);
    let app = app(AppState::new(pool.clone(), config.clone()));
    let (id_a, token_a) = register(&app, &phone_a).await;
    let (id_b, token_b) = register(&app, &phone_b).await;
    ofpay_api::db::bootstrap_admins(&pool, &config.initial_admins)
        .await
        .expect("bootstrap admins");
    // The last-admin rule counts the whole table, so isolate these two rows.
    sqlx_core::query::query("DELETE FROM admins WHERE user_id NOT IN ($1, $2)")
        .bind(id_a)
        .bind(id_b)
        .execute(&pool)
        .await
        .expect("isolate admin rows");

    let path_b = format!("/admins/{id_b}");
    let path_a = format!("/admins/{id_a}");
    let (remove_b, remove_a) = tokio::join!(
        call(&app, "DELETE", &path_b, Some(&token_a), None),
        call(&app, "DELETE", &path_a, Some(&token_b), None),
    );

    let statuses = [remove_b.0, remove_a.0];
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::OK)
            .count(),
        1,
        "exactly one removal may succeed: {remove_b:?} {remove_a:?}"
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|status| matches!(**status, StatusCode::CONFLICT | StatusCode::FORBIDDEN))
            .count(),
        1,
        "the loser must be refused: {remove_b:?} {remove_a:?}"
    );

    let active = sqlx_core::query::query(
        "SELECT user_id FROM admins WHERE user_id IN ($1, $2) AND status = 'active'",
    )
    .bind(id_a)
    .bind(id_b)
    .fetch_all(&pool)
    .await
    .expect("active admins");
    assert_eq!(active.len(), 1, "one of the two admins must remain active");
}

#[tokio::test]
async fn cannot_remove_last_admin_and_revocation_is_immediate() {
    let _guard = admin_guard().await;
    let pool = pool().await;
    let admin_phone = phone();
    let config = test_config(vec![InitialAdmin {
        user_id: None,
        phone_e164: Some(admin_phone.clone()),
        github_login: None,
    }]);
    let app = app(AppState::new(pool.clone(), config.clone()));
    let (admin_id, admin_token) = register(&app, &admin_phone).await;
    let (user_id, user_token) = register(&app, &phone()).await;
    ofpay_api::db::bootstrap_admins(&pool, &config.initial_admins)
        .await
        .expect("bootstrap admins");
    // Isolate "last admin" semantics on the shared test database.
    sqlx_core::query::query("DELETE FROM admins WHERE user_id <> $1")
        .bind(admin_id)
        .execute(&pool)
        .await
        .expect("isolate admin rows");

    // cannot remove last
    let (status, _, body) = call(
        &app,
        "DELETE",
        &format!("/admins/{admin_id}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "CONFLICT");

    // enrol then revoke
    let device_id = enrol_device(&app, user_id, &user_token).await;
    let (status, _, body) = call(
        &app,
        "POST",
        &format!("/devices/{device_id}/revoke"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["status"], "revoked");
    assert!(body["data"]["revoked_at"].is_string());

    // The admin revoke is immediately visible in storage and to sync/guards.
    let (_, _, _) = call(
        &app,
        "POST",
        &format!("/devices/{device_id}/keys"),
        Some(&user_token),
        Some(json!({"key_id":"00","algorithm":"Ed25519","public_key_b64":"AA","proof_b64":"AA"})),
    )
    .await;
    let row = sqlx_core::query::query("SELECT status FROM devices WHERE id = $1")
        .bind(device_id)
        .fetch_one(&pool)
        .await
        .expect("device");
    let status_db: String = row.try_get("status").unwrap();
    assert_eq!(status_db, "revoked");
    let key_status: String = sqlx_core::query::query(
        "SELECT status FROM device_public_keys WHERE device_id = $1 LIMIT 1",
    )
    .bind(device_id)
    .fetch_one(&pool)
    .await
    .expect("key")
    .try_get("status")
    .unwrap();
    assert_eq!(key_status, "revoked");
}
