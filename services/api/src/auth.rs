//! Password hashing, opaque session tokens and bearer authentication.
//!
//! Sessions store only `SHA-256(token)`; the token itself is returned once.
//! Token hashing uses `payment_engine::sha256` so the service never grows its
//! own hash implementation.

use argon2::password_hash::rand_core::OsRng as PasswordOsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use sqlx_core::row::Row;
use sqlx_postgres::PgConnection;
use uuid::Uuid;

use crate::error::{ApiError, ErrorCode};
use crate::state::AppState;

pub const MIN_PASSWORD_LEN: usize = 8;

#[derive(Debug, Clone)]
pub struct IssuedSession {
    pub token: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy)]
pub struct AuthenticatedUser {
    pub user_id: Uuid,
    pub session_id: Uuid,
}

pub fn hash_password(password: &str) -> Result<String, ApiError> {
    let salt = SaltString::generate(&mut PasswordOsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|error| {
            tracing::error!(error = %error, "argon2 hashing failed");
            ApiError::internal("could not create the account")
        })
}

pub fn verify_password(password_hash: &str, password: &str) -> bool {
    match PasswordHash::new(password_hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(error) => {
            tracing::error!(error = %error, "stored password hash is invalid");
            false
        }
    }
}

/// Issues an opaque token and stores its hash. The caller owns the transaction.
pub async fn issue_session(
    conn: &mut PgConnection,
    user_id: Uuid,
    ttl_secs: i64,
) -> Result<IssuedSession, ApiError> {
    let mut token_bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut token_bytes);
    let token = URL_SAFE_NO_PAD.encode(token_bytes);
    let token_hash = payment_engine::sha256(token.as_bytes());
    let expires_at = Utc::now() + Duration::seconds(ttl_secs);

    sqlx_core::query::query(
        "INSERT INTO sessions (id, token_hash, user_id, expires_at) VALUES ($1, $2, $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(token_hash.as_slice())
    .bind(user_id)
    .bind(expires_at)
    .execute(conn)
    .await
    .map_err(|error| ApiError::from_db(error, "insert session"))?;

    Ok(IssuedSession { token, expires_at })
}

/// E.164: `+`, 7–15 digits, no leading zero.
pub fn is_valid_phone_e164(phone: &str) -> bool {
    let Some(digits) = phone.strip_prefix('+') else {
        return false;
    };
    (7..=15).contains(&digits.len())
        && !digits.starts_with('0')
        && digits.bytes().all(|byte| byte.is_ascii_digit())
}

impl FromRequestParts<AppState> for AuthenticatedUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer_token(parts)?;
        let token_hash = payment_engine::sha256(token.as_bytes());

        let row = sqlx_core::query::query(
            "SELECT id, user_id, (expires_at <= now()) AS expired \
             FROM sessions WHERE token_hash = $1 AND revoked_at IS NULL",
        )
        .bind(token_hash.as_slice())
        .fetch_optional(&state.pool)
        .await
        .map_err(|error| ApiError::from_db(error, "select session"))?;

        let Some(row) = row else {
            return Err(ApiError::new(
                ErrorCode::AuthInvalid,
                "session token is not valid",
            ));
        };

        let expired: bool = row
            .try_get("expired")
            .map_err(|_| ApiError::internal("could not read the session"))?;
        if expired {
            return Err(ApiError::new(
                ErrorCode::AuthExpired,
                "session token has expired",
            ));
        }

        Ok(Self {
            user_id: row
                .try_get("user_id")
                .map_err(|_| ApiError::internal("could not read the session"))?,
            session_id: row
                .try_get("id")
                .map_err(|_| ApiError::internal("could not read the session"))?,
        })
    }
}

fn bearer_token(parts: &Parts) -> Result<String, ApiError> {
    let header = parts
        .headers
        .get(AUTHORIZATION)
        .ok_or_else(|| ApiError::new(ErrorCode::AuthInvalid, "missing bearer token"))?;
    let value = header
        .to_str()
        .map_err(|_| ApiError::new(ErrorCode::AuthInvalid, "authorization header is not text"))?;
    let token = value
        .strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| ApiError::new(ErrorCode::AuthInvalid, "expected `Bearer <token>`"))?;
    Ok(token.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_validation_is_strict_e164() {
        assert!(is_valid_phone_e164("+233201234567"));
        assert!(!is_valid_phone_e164("233201234567"));
        assert!(!is_valid_phone_e164("+02320123456"));
        assert!(!is_valid_phone_e164("+233 201234567"));
        assert!(!is_valid_phone_e164("+123456"));
    }

    #[test]
    fn passwords_round_trip_and_reject_wrong_input() {
        let hash = hash_password("correct horse battery").expect("hash");
        assert!(verify_password(&hash, "correct horse battery"));
        assert!(!verify_password(&hash, "wrong password"));
        assert!(!verify_password("not-a-hash", "whatever"));
    }
}
