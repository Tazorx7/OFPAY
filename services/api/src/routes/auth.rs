//! `POST /auth/register` and `POST /auth/login`.
//!
//! Registration creates the user, the simulated wallet (seeded at
//! `wallet_seed_minor`) and the first session in one transaction.

use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx_core::row::Row;
use uuid::Uuid;

use crate::auth::{hash_password, is_valid_phone_e164, issue_session, verify_password};
use crate::envelope::created;
use crate::error::{ApiError, ErrorCode};
use crate::state::AppState;

use super::json_body;

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub phone_e164: String,
    pub password: String,
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct RegisterResponse {
    pub user_id: Uuid,
    pub wallet_id: Uuid,
    pub token: String,
    pub expires_at: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub phone_e164: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct LoginResponse {
    pub token: String,
    pub expires_at: String,
}

pub async fn register(
    State(state): State<AppState>,
    body: Result<Json<RegisterRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = json_body(body)?;
    validate_credentials(&request.phone_e164, &request.password)?;
    enforce_auth_rate_limit(&state, "register", &request.phone_e164)?;

    let user_id = Uuid::new_v4();
    let wallet_id = Uuid::new_v4();
    let password_hash = hash_password(&request.password)?;
    let seed_minor = i64::try_from(state.config.wallet_seed_minor)
        .map_err(|_| ApiError::internal("wallet seed does not fit in a database integer"))?;

    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ApiError::from_db(error, "begin registration"))?;

    sqlx_core::query::query(
        "INSERT INTO users (id, phone_e164, password_hash, display_name) VALUES ($1, $2, $3, $4)",
    )
    .bind(user_id)
    .bind(request.phone_e164.trim())
    .bind(&password_hash)
    .bind(request.display_name.as_deref().map(str::trim))
    .execute(&mut *transaction)
    .await
    .map_err(|error| match error {
        sqlx_core::Error::Database(ref db) if db.code().as_deref() == Some("23505") => {
            ApiError::new(
                ErrorCode::PhoneAlreadyRegistered,
                "phone number is already registered",
            )
        }
        other => ApiError::from_db(other, "insert user"),
    })?;

    sqlx_core::query::query(
        "INSERT INTO wallets (id, user_id, available_minor, reserved_minor, version) \
         VALUES ($1, $2, $3, 0, 0)",
    )
    .bind(wallet_id)
    .bind(user_id)
    .bind(seed_minor)
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "insert wallet"))?;

    let session = issue_session(&mut transaction, user_id, state.config.session_ttl_secs).await?;

    transaction
        .commit()
        .await
        .map_err(|error| ApiError::from_db(error, "commit registration"))?;

    // Configured admins are seeded as soon as their account exists, so a
    // bootstrap list may name a user who registers after the service starts.
    // The account and session are already committed; a bootstrap failure must
    // not turn a successful registration into a 500 (it is retried on the next
    // login or registration and on restart).
    bootstrap_admins_best_effort(&state, "after registration").await;

    Ok(created(RegisterResponse {
        user_id,
        wallet_id,
        token: session.token,
        expires_at: format_time(session.expires_at),
    }))
}

pub async fn login(
    State(state): State<AppState>,
    body: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = json_body(body)?;
    if request.phone_e164.trim().is_empty() || request.password.is_empty() {
        return Err(ApiError::new(
            ErrorCode::AuthInvalid,
            "phone number and password are required",
        ));
    }
    enforce_auth_rate_limit(&state, "login", &request.phone_e164)?;

    let user = sqlx_core::query::query("SELECT id, password_hash FROM users WHERE phone_e164 = $1")
        .bind(request.phone_e164.trim())
        .fetch_optional(&state.pool)
        .await
        .map_err(|error| ApiError::from_db(error, "select user for login"))?;

    let Some(user) = user else {
        // Keep the unknown-account path as expensive as the known-account path
        // so response timing cannot be used to enumerate registered phones.
        let _ = verify_password(dummy_password_hash(), &request.password);
        return Err(ApiError::new(
            ErrorCode::AuthInvalid,
            "phone number or password is incorrect",
        ));
    };

    let user_id: Uuid = user
        .try_get("id")
        .map_err(|_| ApiError::internal("could not read the account"))?;
    let password_hash: String = user
        .try_get("password_hash")
        .map_err(|_| ApiError::internal("could not read the account"))?;

    if !verify_password(&password_hash, &request.password) {
        return Err(ApiError::new(
            ErrorCode::AuthInvalid,
            "phone number or password is incorrect",
        ));
    }

    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ApiError::from_db(error, "begin login"))?;
    let session = issue_session(&mut transaction, user_id, state.config.session_ttl_secs).await?;
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::from_db(error, "commit login"))?;

    bootstrap_admins_best_effort(&state, "after login").await;

    Ok(crate::envelope::ok(LoginResponse {
        token: session.token,
        expires_at: format_time(session.expires_at),
    }))
}

fn enforce_auth_rate_limit(
    state: &AppState,
    scope: &str,
    phone_e164: &str,
) -> Result<(), ApiError> {
    let phone = phone_e164.trim();
    let key = if phone.is_empty() {
        format!("{scope}:unknown")
    } else {
        format!("{scope}:{phone}")
    };
    match state.auth_limiter.check_and_record(&key) {
        Ok(()) => Ok(()),
        Err(retry_after) => Err(ApiError::new(
            ErrorCode::RateLimited,
            "too many authentication attempts; try again later",
        )
        .with_details(json!({
            "retry_after_secs": retry_after.as_secs().max(1),
        }))),
    }
}

/// A valid Argon2id hash used only to equalise login timing for unknown
/// phones. Its parameters match `Argon2::default()` / `hash_password`.
fn dummy_password_hash() -> &'static str {
    "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHR2YWx1ZQ$OaqHPmuDv7w9mwzmRxj/F+ikdFtDbtyowwUh7CXaxKA"
}

async fn bootstrap_admins_best_effort(state: &AppState, context: &'static str) {
    if state.config.initial_admins.is_empty() {
        return;
    }
    if let Err(error) = crate::db::bootstrap_admins(&state.pool, &state.config.initial_admins).await
    {
        tracing::error!(
            %error,
            context,
            "admin bootstrap failed after a committed auth operation; retrying on the next login/register"
        );
    }
}

fn validate_credentials(phone_e164: &str, password: &str) -> Result<(), ApiError> {
    if !is_valid_phone_e164(phone_e164.trim()) {
        return Err(ApiError::new(
            ErrorCode::PayloadMalformed,
            "phone_e164 must be an E.164 number such as +233201234567",
        )
        .with_details(serde_json::json!({ "field": "phone_e164" })));
    }
    if password.len() < crate::auth::MIN_PASSWORD_LEN {
        return Err(ApiError::new(
            ErrorCode::PayloadMalformed,
            format!(
                "password must be at least {} characters",
                crate::auth::MIN_PASSWORD_LEN
            ),
        )
        .with_details(serde_json::json!({ "field": "password" })));
    }
    Ok(())
}

fn format_time(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dummy_password_hash_is_a_valid_argon2_hash() {
        assert!(verify_password(
            dummy_password_hash(),
            "ofpay-dummy-password-for-timing"
        ));
        assert!(!verify_password(dummy_password_hash(), "anything else"));
    }

    #[test]
    fn credentials_are_validated_before_hashing() {
        assert!(validate_credentials("+233201234567", "long enough").is_ok());

        let bad_phone = validate_credentials("0201234567", "long enough").expect_err("bad phone");
        assert_eq!(bad_phone.code, ErrorCode::PayloadMalformed);

        let short_password = validate_credentials("+233201234567", "short").expect_err("short");
        assert_eq!(short_password.code, ErrorCode::PayloadMalformed);
    }
}
