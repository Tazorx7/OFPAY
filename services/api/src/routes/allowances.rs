//! Offline allowance issuance and discovery (`docs/API.md` §3.2).
//!
//! Issuance reserves the capped amount in one transaction, then asks
//! `payment-engine` to sign the canonical allowance. Idempotency is scoped to
//! `(user_id, device_id, "POST /allowances", Idempotency-Key)` and stores the
//! domain `data` object so replays keep a fresh envelope timestamp.

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use chrono::{Duration, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx_core::row::Row;
use uuid::{Uuid, Version};

use crate::auth::AuthenticatedUser;
use crate::envelope::{created, ok, with_status};
use crate::error::{ApiError, ErrorCode};
use crate::state::AppState;

use super::devices::parse_device_id;
use super::json_body;

const IDEMPOTENCY_SCOPE: &str = "POST /allowances";
const IDEMPOTENCY_RETENTION_DAYS: i64 = 7;
const NOT_BEFORE_GRACE_SECS: i64 = 60;

#[derive(Debug, Deserialize)]
struct AllowanceRequest {
    device_id: String,
    amount_minor: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AllowanceResponse {
    pub allowance_id: Uuid,
    /// Standard base64 of the 32-byte nonce.
    pub nonce: String,
    pub max_amount_minor: u64,
    pub mode: String,
    pub not_before: i64,
    pub expires_at: i64,
    /// Standard base64 of the issuer signature over the allowance bytes.
    pub signature_b64: String,
    /// Lower-case hex of the issuer's 8-byte `key_id`.
    pub issuer_key_id: String,
}

#[derive(Debug, Serialize)]
pub struct ActiveAllowancesResponse {
    pub allowances: Vec<AllowanceResponse>,
}

#[derive(Debug, Deserialize)]
pub struct ActiveQuery {
    device_id: Option<String>,
}

/// `POST /allowances` — reserve the capped amount and return a signed allowance.
pub async fn issue(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    headers: HeaderMap,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(body) = json_body(body)?;
    let request: AllowanceRequest = serde_json::from_value(body.clone())
        .map_err(|error| ApiError::new(ErrorCode::PayloadMalformed, error.to_string()))?;
    let device_id = parse_device_id(&request.device_id)?;
    let idempotency_key = idempotency_key(&headers)?;
    let request_hash = canonical_request_hash(&body);

    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ApiError::from_db(error, "begin allowance issuance"))?;

    let idempotency_row = if let Some(key) = idempotency_key.as_deref() {
        let expires_at = Utc::now() + Duration::days(IDEMPOTENCY_RETENTION_DAYS);
        sqlx_core::query::query(
            "INSERT INTO idempotency_keys \
             (id, user_id, device_id, scope, key, request_hash, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (user_id, device_id, scope, key) DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(user.user_id)
        .bind(device_id)
        .bind(IDEMPOTENCY_SCOPE)
        .bind(key)
        .bind(request_hash.as_slice())
        .bind(expires_at)
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "insert idempotency key"))?;

        let row = sqlx_core::query::query(
            "SELECT id, request_hash, status_code, response FROM idempotency_keys \
             WHERE user_id = $1 AND device_id = $2 AND scope = $3 AND key = $4 \
             FOR UPDATE",
        )
        .bind(user.user_id)
        .bind(device_id)
        .bind(IDEMPOTENCY_SCOPE)
        .bind(key)
        .fetch_one(&mut *transaction)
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

        let status_code: Option<i16> = row
            .try_get("status_code")
            .map_err(|_| ApiError::internal("could not read the idempotency record"))?;
        let stored: Option<String> = row
            .try_get("response")
            .map_err(|_| ApiError::internal("could not read the idempotency record"))?;

        if let (Some(status_code), Some(stored)) = (status_code, stored) {
            let data: Value = serde_json::from_str(&stored)
                .map_err(|_| ApiError::internal("stored idempotent response is not valid JSON"))?;
            let status = u16::try_from(status_code)
                .ok()
                .and_then(|code| StatusCode::from_u16(code).ok())
                .unwrap_or(StatusCode::CREATED);
            return Ok(with_status(status, data));
        }

        Some(
            row.try_get::<Uuid, _>("id")
                .map_err(|_| ApiError::internal("could not read the idempotency record"))?,
        )
    } else {
        None
    };

    // Serialise rotations against issuance for this device, and issuance
    // against other reservations for this wallet.
    let device = sqlx_core::query::query(
        "SELECT status FROM devices WHERE id = $1 AND user_id = $2 FOR SHARE",
    )
    .bind(device_id)
    .bind(user.user_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "select device for allowance"))?;

    let Some(device) = device else {
        return Err(ApiError::new(
            ErrorCode::DeviceNotRegistered,
            "device is not registered to this account",
        ));
    };
    let device_status: String = device
        .try_get("status")
        .map_err(|_| ApiError::internal("could not read the device"))?;
    if device_status != "active" {
        return Err(ApiError::new(
            ErrorCode::DeviceKeyRevoked,
            "device key has been revoked",
        ));
    }

    let active_key = sqlx_core::query::query(
        "SELECT key_id FROM device_public_keys \
         WHERE device_id = $1 AND status = 'active'",
    )
    .bind(device_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "select active device key"))?;

    let Some(active_key) = active_key else {
        return Err(ApiError::new(
            ErrorCode::DeviceKeyRevoked,
            "device has no active key",
        ));
    };
    let key_id: Vec<u8> = active_key
        .try_get("key_id")
        .map_err(|_| ApiError::internal("could not read the device key"))?;
    if key_id.len() != 8 {
        return Err(ApiError::internal(
            "stored device key id has the wrong length",
        ));
    }

    let wallet = sqlx_core::query::query(
        "SELECT id, available_minor FROM wallets WHERE user_id = $1 FOR UPDATE",
    )
    .bind(user.user_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "select wallet for allowance"))?;

    let Some(wallet) = wallet else {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            "no wallet is linked to this account",
        ));
    };
    let wallet_id: Uuid = wallet
        .try_get("id")
        .map_err(|_| ApiError::internal("could not read the wallet"))?;
    let available_minor: i64 = wallet
        .try_get("available_minor")
        .map_err(|_| ApiError::internal("could not read the wallet"))?;

    if request.amount_minor == 0 {
        return Err(ApiError::new(
            ErrorCode::AmountInvalid,
            "amount_minor must be greater than zero",
        )
        .with_details(serde_json::json!({ "field": "amount_minor" })));
    }

    let available = u64::try_from(available_minor)
        .map_err(|_| ApiError::internal("wallet available balance is negative"))?;
    let capped = request
        .amount_minor
        .min(state.config.allowance_cap_minor)
        .min(available);
    if capped == 0 {
        return Err(ApiError::new(
            ErrorCode::AllowanceExhausted,
            "no available balance remains for a new allowance",
        ));
    }
    let capped_minor = i64::try_from(capped)
        .map_err(|_| ApiError::internal("allowance amount does not fit in the database"))?;

    let server_now: i64 =
        sqlx_core::query::query("SELECT EXTRACT(EPOCH FROM now())::bigint AS server_now")
            .fetch_one(&mut *transaction)
            .await
            .map_err(|error| ApiError::from_db(error, "read server time"))?
            .try_get("server_now")
            .map_err(|_| ApiError::internal("could not read the server clock"))?;

    let seed = state
        .config
        .issuer_seed
        .as_ref()
        .ok_or_else(|| ApiError::internal("allowance issuer signing key is not configured"))?;
    let issuer_public = payment_engine::public_key_from_seed(seed.as_bytes());
    let issuer_key_id = payment_engine::key_id(&issuer_public);

    let allowance_id = Uuid::new_v4();
    let mut nonce = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let not_before = server_now - NOT_BEFORE_GRACE_SECS;
    let expires_at = server_now
        .checked_add(state.config.allowance_ttl_secs)
        .ok_or_else(|| ApiError::internal("allowance expiry overflow"))?;

    let allowance = payment_engine::Allowance {
        schema_version: payment_engine::SCHEMA_VERSION,
        issuer_key_id: issuer_key_id.to_vec(),
        allowance_id: allowance_id.as_bytes().to_vec(),
        nonce: nonce.to_vec(),
        wallet_id: wallet_id.as_bytes().to_vec(),
        device_id: device_id.as_bytes().to_vec(),
        key_id: key_id.clone(),
        max_amount_minor: capped,
        currency: payment_engine::CURRENCY.to_owned(),
        not_before,
        expires_at,
        mode: payment_engine::AllowanceMode::MultiSpend,
    };
    let signature = payment_engine::sign_with_seed(seed.as_bytes(), &allowance)
        .map_err(|_| ApiError::internal("could not sign the allowance"))?;

    sqlx_core::query::query(
        "INSERT INTO offline_allowances \
         (allowance_id, nonce, wallet_id, device_id, key_id, issuer_key_id, \
          max_amount_minor, consumed_minor, mode, currency, not_before, \
          expires_at, signature) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 0, $8, $9, $10, $11, $12)",
    )
    .bind(allowance_id)
    .bind(nonce.as_slice())
    .bind(wallet_id)
    .bind(device_id)
    .bind(key_id.as_slice())
    .bind(issuer_key_id.as_slice())
    .bind(capped_minor)
    .bind("multi_spend")
    .bind(payment_engine::CURRENCY)
    .bind(not_before)
    .bind(expires_at)
    .bind(signature.as_slice())
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "insert allowance"))?;

    sqlx_core::query::query(
        "UPDATE wallets \
         SET available_minor = available_minor - $2, \
             reserved_minor = reserved_minor + $2, \
             version = version + 1 \
         WHERE id = $1",
    )
    .bind(wallet_id)
    .bind(capped_minor)
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "reserve allowance funds"))?;

    let response = AllowanceResponse {
        allowance_id,
        nonce: STANDARD.encode(nonce),
        max_amount_minor: capped,
        mode: "multi_spend".to_owned(),
        not_before,
        expires_at,
        signature_b64: STANDARD.encode(signature),
        issuer_key_id: hex::encode(issuer_key_id),
    };

    if let Some(row_id) = idempotency_row {
        let stored = serde_json::to_string(&response)
            .map_err(|_| ApiError::internal("could not store the idempotent response"))?;
        sqlx_core::query::query(
            "UPDATE idempotency_keys SET status_code = $2, response = $3 WHERE id = $1",
        )
        .bind(row_id)
        .bind(StatusCode::CREATED.as_u16() as i16)
        .bind(stored)
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "store idempotent response"))?;
    }

    transaction
        .commit()
        .await
        .map_err(|error| ApiError::from_db(error, "commit allowance issuance"))?;

    Ok(created(response))
}

/// `GET /allowances/active` — active signed allowances for this account,
/// optionally filtered by `?device_id=`.
pub async fn active(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    query: Result<Query<ActiveQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(query) = query
        .map_err(|rejection| ApiError::new(ErrorCode::PayloadMalformed, rejection.body_text()))?;
    let device_id = match query.device_id.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(parse_device_id(raw)?),
        _ => None,
    };

    let rows = sqlx_core::query::query(
        "SELECT a.allowance_id, a.nonce, a.max_amount_minor, a.mode, \
                a.not_before, a.expires_at, a.signature, a.issuer_key_id \
         FROM offline_allowances a \
         JOIN wallets w ON w.id = a.wallet_id \
         WHERE w.user_id = $1 \
           AND a.status = 'active' \
           AND a.expires_at > EXTRACT(EPOCH FROM now())::bigint \
           AND ($2::uuid IS NULL OR a.device_id = $2) \
         ORDER BY a.created_at DESC",
    )
    .bind(user.user_id)
    .bind(device_id)
    .fetch_all(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "select active allowances"))?;

    let mut allowances = Vec::with_capacity(rows.len());
    for row in rows {
        let max_amount_minor: i64 = row
            .try_get("max_amount_minor")
            .map_err(|_| ApiError::internal("could not read an allowance"))?;
        let nonce: Vec<u8> = row
            .try_get("nonce")
            .map_err(|_| ApiError::internal("could not read an allowance"))?;
        let signature: Vec<u8> = row
            .try_get("signature")
            .map_err(|_| ApiError::internal("could not read an allowance"))?;
        let issuer_key_id: Vec<u8> = row
            .try_get("issuer_key_id")
            .map_err(|_| ApiError::internal("could not read an allowance"))?;

        allowances.push(AllowanceResponse {
            allowance_id: row
                .try_get("allowance_id")
                .map_err(|_| ApiError::internal("could not read an allowance"))?,
            nonce: STANDARD.encode(nonce),
            max_amount_minor: u64::try_from(max_amount_minor)
                .map_err(|_| ApiError::internal("stored allowance amount is negative"))?,
            mode: row
                .try_get("mode")
                .map_err(|_| ApiError::internal("could not read an allowance"))?,
            not_before: row
                .try_get("not_before")
                .map_err(|_| ApiError::internal("could not read an allowance"))?,
            expires_at: row
                .try_get("expires_at")
                .map_err(|_| ApiError::internal("could not read an allowance"))?,
            signature_b64: STANDARD.encode(signature),
            issuer_key_id: hex::encode(issuer_key_id),
        });
    }

    Ok(ok(ActiveAllowancesResponse { allowances }))
}

/// `Idempotency-Key` must be a UUID v4; absent means "no replay protection".
fn idempotency_key(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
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
fn canonical_request_hash(body: &Value) -> [u8; 32] {
    let canonical = serde_json::to_vec(body).expect("a JSON value always serialises");
    payment_engine::sha256(&canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_hash_ignores_key_order_and_is_stable() {
        let a: Value =
            serde_json::from_str(r#"{"device_id":"x","amount_minor":3000}"#).expect("json");
        let b: Value =
            serde_json::from_str(r#"{"amount_minor":3000,"device_id":"x"}"#).expect("json");
        assert_eq!(canonical_request_hash(&a), canonical_request_hash(&b));
    }

    #[test]
    fn idempotency_keys_must_be_uuid_v4() {
        let mut headers = HeaderMap::new();
        assert!(idempotency_key(&headers).expect("absent").is_none());

        headers.insert(
            "idempotency-key",
            Uuid::new_v4().to_string().parse().expect("header"),
        );
        assert!(idempotency_key(&headers).expect("v4").is_some());

        headers.insert(
            "idempotency-key",
            "00000000-0000-1000-8000-000000000000"
                .parse()
                .expect("header"),
        );
        assert_eq!(
            idempotency_key(&headers).expect_err("v1").code,
            ErrorCode::PayloadMalformed
        );

        headers.insert("idempotency-key", "not-a-uuid".parse().expect("header"));
        assert_eq!(
            idempotency_key(&headers).expect_err("bad").code,
            ErrorCode::PayloadMalformed
        );
    }
}
