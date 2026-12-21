//! End-to-end HTTP tests against Postgres.
//!
//! Requires `DATABASE_URL` (the `rust` CI job provides it). Tests share one
//! database but use their own pool and random phone number, so runs are
//! independent and repeatable.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt as _;
use ofpay_api::config::IssuerKey;
use ofpay_api::rate_limit::AuthRateLimiter;
use ofpay_api::{app, AppState, Config};
use serde_json::{json, Value};
use sqlx_core::row::Row;
use sqlx_postgres::{PgPool, PgPoolOptions};
use tower::ServiceExt as _;

/// Each test gets its own pool because `#[tokio::test]` creates (and then shuts
/// down) a runtime per test; a pool shared across runtimes loses its connections
/// when the first test finishes. Migrations are idempotent, so each test applies
/// them safely.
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

/// Same router, but with a small authentication budget so tests do not have to
/// make ten expensive password attempts.
fn test_app_with_auth_budget(pool: PgPool, max_attempts: u32) -> Router {
    let mut state = AppState::new(pool, test_config());
    state.auth_limiter = Arc::new(AuthRateLimiter::new(max_attempts, Duration::from_secs(60)));
    app(state)
}

/// A fresh E.164 number so repeated runs never collide.
fn phone() -> String {
    let value = uuid::Uuid::new_v4().as_u128() % 1_000_000_000;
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

async fn register(app: &Router, phone: &str) -> Value {
    let (status, _, body) = call(
        app,
        "POST",
        "/auth/register",
        None,
        Some(json!({
            "phone_e164": phone,
            "password": "correct horse battery",
            "display_name": "Ama"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body
}

#[tokio::test]
async fn register_creates_user_wallet_and_usable_session() {
    let app = test_app(pool().await);
    let phone = phone();

    let (status, headers, body) = call(
        &app,
        "POST",
        "/auth/register",
        None,
        Some(json!({
            "phone_e164": phone,
            "password": "correct horse battery",
            "display_name": "Ama"
        })),
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{body}");
    let token = body["data"]["token"].as_str().expect("token");
    assert!(!token.is_empty());
    assert!(body["data"]["expires_at"]
        .as_str()
        .expect("expires_at")
        .ends_with('Z'));
    assert_eq!(
        headers.get("x-request-id").expect("header"),
        body["meta"]["request_id"]
            .as_str()
            .expect("meta")
            .as_bytes()
    );

    let (status, _, wallet) = call(&app, "GET", "/wallets/me", Some(token), None).await;
    assert_eq!(status, StatusCode::OK, "{wallet}");
    assert_eq!(wallet["data"]["available_minor"], 500_000);
    assert_eq!(wallet["data"]["reserved_minor"], 0);
    assert_eq!(wallet["data"]["version"], 0);
    assert_eq!(wallet["data"]["wallet_id"], body["data"]["wallet_id"]);
}

#[tokio::test]
async fn balance_reports_the_wallet_snapshot_with_as_of() {
    let pool = pool().await;
    let app = test_app(pool.clone());
    let (status, _, body) = call(
        &app,
        "POST",
        "/auth/register",
        None,
        Some(json!({
            "phone_e164": phone(),
            "password": "correct horse battery",
            "display_name": "Kofi"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let token = body["data"]["token"].as_str().expect("token").to_owned();
    let wallet_id: uuid::Uuid = body["data"]["wallet_id"]
        .as_str()
        .expect("wallet_id")
        .parse()
        .expect("uuid");

    // Move money into reserve directly so the snapshot differs from the seed.
    sqlx_core::query::query(
        "UPDATE wallets SET available_minor = $2, reserved_minor = $3, version = version + 1 \
         WHERE id = $1",
    )
    .bind(wallet_id)
    .bind(499_766_i64)
    .bind(234_i64)
    .execute(&pool)
    .await
    .expect("update wallet");

    let (status, _, balance) = call(&app, "GET", "/wallets/balance", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "{balance}");
    assert_eq!(balance["data"]["available_minor"], 499_766);
    assert_eq!(balance["data"]["reserved_minor"], 234);
    assert!(
        balance["data"]["as_of"]
            .as_str()
            .expect("as_of")
            .ends_with('Z'),
        "as_of must be a UTC RFC 3339 instant: {balance}"
    );

    // The snapshot agrees with /wallets/me.
    let (_, _, me) = call(&app, "GET", "/wallets/me", Some(&token), None).await;
    assert_eq!(
        balance["data"]["available_minor"],
        me["data"]["available_minor"]
    );
    assert_eq!(
        balance["data"]["reserved_minor"],
        me["data"]["reserved_minor"]
    );

    let (status, _, _) = call(&app, "GET", "/wallets/balance", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn duplicate_phone_is_a_conflict() {
    let app = test_app(pool().await);
    let phone = phone();
    register(&app, &phone).await;

    let (status, _, body) = call(
        &app,
        "POST",
        "/auth/register",
        None,
        Some(json!({
            "phone_e164": phone,
            "password": "another password"
        })),
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "PHONE_ALREADY_REGISTERED");
    assert!(body["meta"]["server_time"].is_string());
}

#[tokio::test]
async fn login_issues_a_new_session_and_rejects_bad_passwords() {
    let app = test_app(pool().await);
    let phone = phone();
    register(&app, &phone).await;

    let (status, _, body) = call(
        &app,
        "POST",
        "/auth/login",
        None,
        Some(json!({ "phone_e164": phone, "password": "correct horse battery" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let token = body["data"]["token"].as_str().expect("token");
    let (status, _, _) = call(&app, "GET", "/wallets/me", Some(token), None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, body) = call(
        &app,
        "POST",
        "/auth/login",
        None,
        Some(json!({ "phone_e164": phone, "password": "wrong password" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "AUTH_INVALID");
}

#[tokio::test]
async fn login_is_rate_limited_per_phone() {
    let app = test_app_with_auth_budget(pool().await, 2);
    let phone_number = phone();

    for attempt in 1..=2 {
        let (status, _, body) = call(
            &app,
            "POST",
            "/auth/login",
            None,
            Some(json!({ "phone_e164": phone_number, "password": "wrong password" })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "attempt {attempt}: {body}"
        );
        assert_eq!(body["error"]["code"], "AUTH_INVALID");
    }

    let (status, _, body) = call(
        &app,
        "POST",
        "/auth/login",
        None,
        Some(json!({ "phone_e164": phone_number, "password": "wrong password" })),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["error"]["code"], "RATE_LIMITED");
    assert!(
        body["error"]["details"]["retry_after_secs"]
            .as_u64()
            .is_some_and(|seconds| seconds > 0),
        "{body}"
    );

    // The budget is per phone, so another account can still authenticate.
    let (status, _, body) = call(
        &app,
        "POST",
        "/auth/login",
        None,
        Some(json!({ "phone_e164": phone(), "password": "wrong password" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[tokio::test]
async fn register_is_rate_limited_per_phone() {
    let app = test_app_with_auth_budget(pool().await, 2);
    let phone = phone();

    register(&app, &phone).await;
    // A duplicate registration is still an attempt, so it uses the last slot.
    let (status, _, body) = call(
        &app,
        "POST",
        "/auth/register",
        None,
        Some(json!({ "phone_e164": phone, "password": "another password" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let (status, _, body) = call(
        &app,
        "POST",
        "/auth/register",
        None,
        Some(json!({ "phone_e164": phone, "password": "another password" })),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["error"]["code"], "RATE_LIMITED");
}

#[tokio::test]
async fn authentication_errors_are_distinguished() {
    let shared = pool().await;
    let app = test_app(shared.clone());

    let (status, _, body) = call(&app, "GET", "/wallets/me", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "AUTH_INVALID");

    let (status, _, body) = call(&app, "GET", "/wallets/me", Some("not-a-token"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "AUTH_INVALID");

    let registered = register(&app, &phone()).await;
    let user_id: uuid::Uuid = registered["data"]["user_id"]
        .as_str()
        .expect("user id")
        .parse()
        .expect("uuid");

    let token = format!("expired-{}", uuid::Uuid::new_v4());
    let token_hash = payment_engine::sha256(token.as_bytes());
    sqlx_core::query::query(
        "INSERT INTO sessions (id, token_hash, user_id, expires_at) \
         VALUES ($1, $2, $3, now() - interval '1 minute')",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(token_hash.as_slice())
    .bind(user_id)
    .execute(&shared)
    .await
    .expect("insert expired session");

    let (status, _, body) = call(&app, "GET", "/wallets/me", Some(token.as_str()), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "AUTH_EXPIRED");
}

async fn raw_call(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    content_type: Option<&str>,
    body: Body,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(content_type) = content_type {
        builder = builder.header(header::CONTENT_TYPE, content_type);
    }
    let response = app
        .clone()
        .oneshot(builder.body(body).expect("request"))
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

#[tokio::test]
async fn json_and_query_rejections_are_sanitized() {
    let app = test_app(pool().await);

    let (status, body) = raw_call(
        &app,
        "POST",
        "/auth/register",
        None,
        Some("application/json"),
        Body::from("{"),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "PAYLOAD_MALFORMED");
    assert_eq!(body["error"]["message"], "request body is malformed");
    assert!(body["error"]["details"].is_null(), "{body}");

    let (status, body) = raw_call(
        &app,
        "POST",
        "/auth/register",
        None,
        Some("application/json"),
        Body::from(r#"{"phone_e164":"+233200000001"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["message"], "request body is malformed");
    let rendered = body.to_string();
    assert!(!rendered.contains("missing field"), "{rendered}");
    assert!(!rendered.contains("line"), "{rendered}");

    // Bodies above Axum's limit are 413 PAYLOAD_TOO_LARGE, not malformed JSON.
    let huge = format!(
        r#"{{"phone_e164":"+233200000001","password":"x","display_name":"{}"}}"#,
        "a".repeat(2 * 1024 * 1024 + 1)
    );
    let (status, body) = raw_call(
        &app,
        "POST",
        "/auth/register",
        None,
        Some("application/json"),
        Body::from(huge),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
    assert_eq!(body["error"]["code"], "PAYLOAD_TOO_LARGE");
    assert_eq!(body["error"]["message"], "request body is too large");

    // Query rejections use the same sanitized envelope.
    let registered = register(&app, &phone()).await;
    let token = registered["data"]["token"].as_str().expect("token");
    let (status, _, body) = call(
        &app,
        "GET",
        "/transactions?limit=not-a-number",
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "PAYLOAD_MALFORMED");
    assert_eq!(body["error"]["message"], "query parameters are invalid");
    let rendered = body.to_string();
    assert!(!rendered.contains("invalid digit"), "{rendered}");
    assert!(!rendered.contains("query string"), "{rendered}");
}

#[tokio::test]
async fn cleanup_removes_expired_sessions_and_challenges() {
    let shared = pool().await;
    let app = test_app(shared.clone());
    let registered = register(&app, &phone()).await;
    let user_id: uuid::Uuid = registered["data"]["user_id"]
        .as_str()
        .expect("user id")
        .parse()
        .expect("uuid");

    let expired_session = uuid::Uuid::new_v4();
    let fresh_session = uuid::Uuid::new_v4();
    for (id, offset_secs) in [(expired_session, -60_i64), (fresh_session, 3_600)] {
        let hash = payment_engine::sha256(format!("cleanup-session-{id}").as_bytes());
        sqlx_core::query::query(
            "INSERT INTO sessions (id, token_hash, user_id, expires_at) \
             VALUES ($1, $2, $3, now() + make_interval(secs => $4))",
        )
        .bind(id)
        .bind(hash.as_slice())
        .bind(user_id)
        .bind(offset_secs as f64)
        .execute(&shared)
        .await
        .expect("insert session");
    }
    let expired_challenge = uuid::Uuid::new_v4();
    let fresh_challenge = uuid::Uuid::new_v4();
    for (id, offset_secs) in [(expired_challenge, -60_i64), (fresh_challenge, 3_600)] {
        let nonce = payment_engine::sha256(format!("cleanup-challenge-{id}").as_bytes());
        sqlx_core::query::query(
            "INSERT INTO device_challenges (id, user_id, session_id, nonce, expires_at) \
             VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))",
        )
        .bind(id)
        .bind(user_id)
        .bind(fresh_session)
        .bind(nonce.as_slice())
        .bind(offset_secs as f64)
        .execute(&shared)
        .await
        .expect("insert challenge");
    }

    assert_eq!(
        ofpay_api::cleanup::cleanup_expired_auth(&shared, 0)
            .await
            .expect("no-op cleanup"),
        (0, 0)
    );
    let (challenges, sessions) = ofpay_api::cleanup::cleanup_expired_auth(&shared, 1_000_000)
        .await
        .expect("cleanup");
    assert!(challenges >= 1, "expired challenge should be removed");
    assert!(sessions >= 1, "expired session should be removed");

    let remaining_sessions: i64 =
        sqlx_core::query::query("SELECT count(*) AS n FROM sessions WHERE id = $1 OR id = $2")
            .bind(expired_session)
            .bind(fresh_session)
            .fetch_one(&shared)
            .await
            .expect("count sessions")
            .get("n");
    assert_eq!(
        remaining_sessions, 1,
        "only the fresh session should remain"
    );
    let remaining_challenges: i64 = sqlx_core::query::query(
        "SELECT count(*) AS n FROM device_challenges WHERE id = $1 OR id = $2",
    )
    .bind(expired_challenge)
    .bind(fresh_challenge)
    .fetch_one(&shared)
    .await
    .expect("count challenges")
    .get("n");
    assert_eq!(
        remaining_challenges, 1,
        "only the fresh challenge should remain"
    );
}

#[tokio::test]
async fn malformed_bodies_and_unknown_routes_use_the_envelope() {
    let app = test_app(pool().await);

    let request = Request::builder()
        .method("POST")
        .uri("/auth/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{"))
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body: Value = serde_json::from_slice(
        &response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes(),
    )
    .expect("json");
    assert_eq!(body["error"]["code"], "PAYLOAD_MALFORMED");

    let (status, _, body) = call(&app, "GET", "/nope", None, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "NOT_FOUND");

    let (status, _, body) = call(&app, "GET", "/auth/login", None, None).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(body["error"]["code"], "METHOD_NOT_ALLOWED");
}

#[tokio::test]
async fn healthz_pings_the_database() {
    let app = test_app(pool().await);

    let (status, _, body) = call(&app, "GET", "/healthz", None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["status"], "ok");
    assert_eq!(body["data"]["service"], "ofpay-api");
    assert!(body["meta"]["request_id"].is_string());
}

#[tokio::test]
async fn config_keys_expose_engine_key_ids() {
    let app = test_app(pool().await);

    let (status, _, body) = call(&app, "GET", "/config/keys", None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let keys = body["data"]["keys"].as_array().expect("keys");
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0]["algorithm"], "Ed25519");
    assert_eq!(keys[0]["key_id"], "0001020304050607");
    assert_eq!(body["data"]["chain_context"], "ofpay-devnet");
}
