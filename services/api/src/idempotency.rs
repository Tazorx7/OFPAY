//! Shared `Idempotency-Key` parsing, request hashing and expiry cleanup.
//!
//! Contract: `docs/API.md` §3.4. Scopes are
//! `(user_id, device_id, route, key)`; records are retained for
//! [`RETENTION_DAYS`] days and a background sweep deletes expired rows. Stored
//! responses are the domain `data` object so a replay keeps a fresh envelope
//! timestamp.

use std::time::Duration as StdDuration;

use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::{Duration, Utc};
use serde_json::Value;
use sqlx_core::row::Row;
use sqlx_postgres::{PgConnection, PgPool};
use tokio::sync::watch;
use uuid::{Uuid, Version};

use crate::envelope::with_status;
use crate::error::{ApiError, ErrorCode};

/// Retention window for idempotency records (`P1-01`).
pub const RETENTION_DAYS: i64 = 7;

/// How often [`run_cleanup`] deletes expired records.
pub const CLEANUP_INTERVAL_SECS: u64 = 60 * 60;

/// A claimed row. `status_code`/`response` are set once the original request
/// committed; both `None` means the original is still in flight.
pub struct Claim {
    pub id: Uuid,
    pub status_code: Option<i16>,
    pub response: Option<String>,
}

impl Claim {
    /// Rebuilds the stored response with a fresh envelope timestamp, or `None`
    /// while the original request is still in flight. `fallback` is used if the
    /// stored status code is somehow out of the HTTP range.
    pub fn completed_response_with(
        &self,
        fallback: StatusCode,
    ) -> Result<Option<Response>, ApiError> {
        let (Some(status_code), Some(stored)) = (self.status_code, self.response.as_deref()) else {
            return Ok(None);
        };
        let data: Value = serde_json::from_str(stored)
            .map_err(|_| ApiError::internal("stored idempotent response is not valid JSON"))?;
        let status = u16::try_from(status_code)
            .ok()
            .and_then(|code| StatusCode::from_u16(code).ok())
            .unwrap_or(fallback);
        Ok(Some(with_status(status, data)))
    }
}

/// Parses the `Idempotency-Key` header. Absent means "no replay protection".
/// A present value must be a UUID v4, matching `docs/API.md` §3.4.
pub fn parse_key(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let Some(value) = headers.get("idempotency-key") else {
        return Ok(None);
    };
    let raw = value
        .to_str()
        .map_err(|_| malformed_header("Idempotency-Key must be ASCII"))?;
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(malformed_header("Idempotency-Key must not be empty"));
    }
    let id =
        Uuid::parse_str(raw).map_err(|_| malformed_header("Idempotency-Key must be a UUID v4"))?;
    if id.get_version() != Some(Version::Random) {
        return Err(malformed_header("Idempotency-Key must be a UUID v4"));
    }
    Ok(Some(raw.to_ascii_lowercase()))
}

fn malformed_header(reason: &'static str) -> ApiError {
    ApiError::new(ErrorCode::PayloadMalformed, reason)
        .with_details(serde_json::json!({ "field": "Idempotency-Key" }))
}

/// Canonical request hash for replay detection. `serde_json` maps are sorted
/// by key by default, so this matches the "sorted keys, body only" rule.
pub fn request_hash(body: &Value) -> [u8; 32] {
    let canonical = serde_json::to_vec(body).expect("a JSON value always serialises");
    payment_engine::sha256(&canonical)
}

/// Inserts-or-selects the scoped row and rejects a key reused with a different
/// body. A row past its retention window is treated as absent even before the
/// hourly sweep: it is replaced by a fresh claim (new id, hash, response and
/// expiry) instead of enforcing an expired key. Run it inside the caller's
/// transaction when the claim must be ordered against the work it guards
/// (allowance issuance); sync uses a short transaction of its own.
pub async fn claim(
    conn: &mut PgConnection,
    user_id: Uuid,
    device_id: Uuid,
    scope: &str,
    key: &str,
    request_hash: &[u8; 32],
) -> Result<Claim, ApiError> {
    let expires_at = Utc::now() + Duration::days(RETENTION_DAYS);
    sqlx_core::query::query(
        "INSERT INTO idempotency_keys \
         (id, user_id, device_id, scope, key, request_hash, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (user_id, device_id, scope, key) DO UPDATE SET \
             id = EXCLUDED.id, \
             request_hash = EXCLUDED.request_hash, \
             status_code = NULL, \
             response = NULL, \
             created_at = now(), \
             expires_at = EXCLUDED.expires_at \
         WHERE idempotency_keys.expires_at <= now()",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(device_id)
    .bind(scope)
    .bind(key)
    .bind(request_hash.as_slice())
    .bind(expires_at)
    .execute(&mut *conn)
    .await
    .map_err(|error| ApiError::from_db(error, "insert idempotency key"))?;

    let row = sqlx_core::query::query(
        "SELECT id, request_hash, status_code, response FROM idempotency_keys \
         WHERE user_id = $1 AND device_id = $2 AND scope = $3 AND key = $4 \
         FOR UPDATE",
    )
    .bind(user_id)
    .bind(device_id)
    .bind(scope)
    .bind(key)
    .fetch_one(&mut *conn)
    .await
    .map_err(|error| ApiError::from_db(error, "select idempotency key"))?;

    let stored_hash: Vec<u8> = row
        .try_get("request_hash")
        .map_err(|_| ApiError::internal("could not read the idempotency record"))?;
    if stored_hash.as_slice() != request_hash.as_slice() {
        return Err(ApiError::new(
            ErrorCode::IdempotencyConflict,
            "Idempotency-Key was reused with a different request body",
        ));
    }

    Ok(Claim {
        id: row
            .try_get("id")
            .map_err(|_| ApiError::internal("could not read the idempotency record"))?,
        status_code: row
            .try_get("status_code")
            .map_err(|_| ApiError::internal("could not read the idempotency record"))?,
        response: row
            .try_get("response")
            .map_err(|_| ApiError::internal("could not read the idempotency record"))?,
    })
}

/// Stores the domain `data` object for a claim so an identical retry can replay
/// it and so the row is auditable. Run it in the same transaction as the work
/// when the work itself is transactional (`POST /allowances`); sync stores
/// after its per-item transactions, so its copy is audit-only.
pub async fn store_response(
    conn: &mut PgConnection,
    id: Uuid,
    status_code: StatusCode,
    data: &Value,
) -> Result<(), ApiError> {
    let response = serde_json::to_string(data)
        .map_err(|_| ApiError::internal("could not serialise idempotent response"))?;
    sqlx_core::query::query(
        "UPDATE idempotency_keys SET status_code = $2, response = $3 WHERE id = $1",
    )
    .bind(id)
    .bind(status_code.as_u16() as i16)
    .bind(response)
    .execute(&mut *conn)
    .await
    .map_err(|error| ApiError::from_db(error, "store idempotency response"))?;
    Ok(())
}

/// Deletes records past their retention window. Returns the number removed.
pub async fn cleanup_expired(pool: &PgPool) -> Result<u64, sqlx_core::Error> {
    let result = sqlx_core::query::query("DELETE FROM idempotency_keys WHERE expires_at <= now()")
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

/// Background sweep started by the service binary. The first pass runs at
/// startup, then once per [`CLEANUP_INTERVAL_SECS`].
pub async fn run_cleanup(pool: PgPool, mut shutdown: watch::Receiver<bool>) {
    let mut ticker = tokio::time::interval(StdDuration::from_secs(CLEANUP_INTERVAL_SECS));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        if *shutdown.borrow() {
            break;
        }
        tokio::select! {
            _ = ticker.tick() => {
                match cleanup_expired(&pool).await {
                    Ok(0) => {}
                    Ok(rows) => tracing::info!(rows, "deleted expired idempotency records"),
                    Err(error) => tracing::warn!(%error, "idempotency cleanup failed"),
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn idempotency_keys_must_be_uuid_v4() {
        let mut headers = HeaderMap::new();
        assert!(parse_key(&headers).expect("absent").is_none());

        headers.insert("idempotency-key", HeaderValue::from_static("not-a-uuid"));
        assert!(parse_key(&headers).is_err());

        headers.insert(
            "idempotency-key",
            HeaderValue::from_static("00000000-0000-0000-0000-000000000000"),
        );
        assert!(parse_key(&headers).is_err());

        let key = Uuid::new_v4().to_string();
        headers.insert("idempotency-key", HeaderValue::from_str(&key).expect("key"));
        assert_eq!(parse_key(&headers).expect("valid"), Some(key));
    }

    #[test]
    fn canonical_hash_ignores_key_order_and_is_stable() {
        let a: Value =
            serde_json::from_str(r#"{"device_id":"x","amount_minor":3000}"#).expect("json");
        let b: Value =
            serde_json::from_str(r#"{"amount_minor":3000,"device_id":"x"}"#).expect("json");
        assert_eq!(request_hash(&a), request_hash(&b));
    }
}
