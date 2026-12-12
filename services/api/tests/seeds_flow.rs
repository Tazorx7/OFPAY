//! The committed demo seeds must be usable, not decorative (`B-seed`).
//!
//! Applies `database/seeds/*.sql` to the migrated test database exactly as
//! `psql -f` would, twice, and then logs in through the real router. This is
//! what pins the seeded argon2 hashes to the verifier in `auth.rs`: if the
//! hashing parameters or the crate ever drift, this test fails before someone
//! discovers it during a demo.

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt as _;
use ofpay_api::config::IssuerKey;
use ofpay_api::{app, AppState, Config};
use serde_json::{json, Value};
use sqlx_postgres::{PgPool, PgPoolOptions};
use tower::ServiceExt as _;

const SEEDS: &str = include_str!("../../../database/seeds/0001_demo_users.sql");

/// Each test gets its own pool: `#[tokio::test]` creates a runtime per test and
/// a pool shared across runtimes loses its connections when the first finishes.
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

async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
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
        .expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, value)
}

#[tokio::test]
async fn seeded_demo_users_log_in_and_keep_their_balances() {
    let pool = pool().await;
    let app = app(AppState::new(pool.clone(), test_config()));

    sqlx_core::raw_sql::raw_sql(SEEDS)
        .execute(&pool)
        .await
        .expect("apply seeds");
    // Re-running the seeds must be a no-op, not a duplicate-key failure.
    sqlx_core::raw_sql::raw_sql(SEEDS)
        .execute(&pool)
        .await
        .expect("re-apply seeds");

    let accounts = [
        ("+233200000001", "ofpay-demo-a"),
        ("+233200000002", "ofpay-demo-b"),
        ("+233200000003", "ofpay-demo-admin"),
    ];

    for (phone, password) in accounts {
        let (status, _, body) = call(
            &app,
            "POST",
            "/auth/login",
            Some(json!({ "phone_e164": phone, "password": password })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{phone}: {body}");
        assert!(
            body["data"]["token"]
                .as_str()
                .is_some_and(|t| !t.is_empty()),
            "{phone}: {body}"
        );
        assert!(body["meta"]["server_time"].is_string(), "{phone}: {body}");
    }

    // A seeded account must not accept a different password.
    let (status, _, body) = call(
        &app,
        "POST",
        "/auth/login",
        Some(json!({ "phone_e164": "+233200000001", "password": "ofpay-demo-b" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

    // Balances are the default seed balance, reserved untouched.
    let balance: (i64, i64) = sqlx_core::query_as::query_as(
        "SELECT available_minor, reserved_minor FROM wallets WHERE user_id = $1",
    )
    .bind(uuid::Uuid::parse_str("11111111-1111-4111-8111-111111111111").expect("uuid"))
    .fetch_one(&pool)
    .await
    .expect("wallet");
    assert_eq!(balance, (500_000, 0));

    // Re-running the seeds did not duplicate users or wallets.
    let users: i64 = sqlx_core::query_scalar::query_scalar(
        "SELECT count(*) FROM users WHERE phone_e164 LIKE '+233200000%'",
    )
    .fetch_one(&pool)
    .await
    .expect("count users");
    let wallets: i64 = sqlx_core::query_scalar::query_scalar(
        "SELECT count(*) FROM wallets WHERE id::text LIKE 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa%'",
    )
    .fetch_one(&pool)
    .await
    .expect("count wallets");
    assert_eq!(users, 3);
    assert_eq!(wallets, 3);
}
