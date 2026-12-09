//! Device enrolment and key rotation (P0 #2, P1-3).
//!
//! The device proves possession of its private key by signing the engine's
//! `Challenge` object (`ofpay/challenge/v1`), which already binds the user,
//! device id, public key and nonce. This module only orchestrates: random
//! nonces, storage, and the engine's verification. It never reimplements
//! canonical encoding or signature checks.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::response::Response;
use axum::Json;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine as _;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use payment_engine::Challenge;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sqlx_core::row::Row;
use sqlx_postgres::PgConnection;
use uuid::{Uuid, Version};

use crate::admin::AppAdmin;
use crate::auth::AuthenticatedUser;
use crate::envelope::{created, ok};
use crate::error::{ApiError, ErrorCode};
use crate::state::AppState;

use super::json_body;

const DEVICE_ID_FIELD: &str = "device_id";
const KEY_ID_FIELD: &str = "key_id";
const PUBLIC_KEY_FIELD: &str = "public_key_b64";
const PROOF_FIELD: &str = "proof_b64";

/// Upper bound for the retired-key overlap. Once allowances exist, the window
/// is tightened to `min(24h, allowance.expires_at)` per `docs/API.md` §3.6.
const DEVICE_KEY_OVERLAP_SECS: i64 = 24 * 60 * 60;

#[derive(Debug, Deserialize)]
pub struct EnrolRequest {
    pub device_id: String,
    pub key_id: String,
    pub algorithm: String,
    pub public_key_b64: String,
    pub proof_b64: String,
}

#[derive(Debug, Deserialize)]
pub struct RotateKeyRequest {
    pub key_id: String,
    pub algorithm: String,
    pub public_key_b64: String,
    pub proof_b64: String,
}

#[derive(Debug, Serialize)]
pub struct ChallengeResponse {
    /// Standard base64 of the 32-byte nonce.
    pub challenge: String,
    pub expires_at: String,
}

#[derive(Debug, Serialize)]
pub struct DeviceResponse {
    pub device_id: Uuid,
    /// Lower-case hex of the engine's 8-byte `key_id`.
    pub key_id: String,
    pub status: &'static str,
}

#[derive(Debug, Serialize)]
pub struct RevokedDeviceResponse {
    pub device_id: Uuid,
    pub status: &'static str,
    pub revoked_at: String,
}

#[derive(Debug)]
struct ParsedKey {
    key_id: [u8; 8],
    public_key: [u8; 32],
    proof: [u8; 64],
}

impl ParsedKey {
    fn parse(
        key_id_hex: &str,
        algorithm: &str,
        public_key_b64: &str,
        proof_b64: &str,
    ) -> Result<Self, ApiError> {
        if algorithm != "Ed25519" {
            return Err(malformed(
                "algorithm",
                "only Ed25519 device keys are supported",
            ));
        }

        let key_id = decode_hex_exact::<8>(key_id_hex, KEY_ID_FIELD)?;
        let public_key = decode_b64_exact::<32>(public_key_b64, PUBLIC_KEY_FIELD)?;
        let proof = decode_b64_exact::<64>(proof_b64, PROOF_FIELD)?;

        if payment_engine::key_id(&public_key) != key_id {
            return Err(malformed(
                KEY_ID_FIELD,
                "key_id must be the 8-byte SHA-256 prefix of public_key_b64",
            ));
        }

        Ok(Self {
            key_id,
            public_key,
            proof,
        })
    }
}

struct StoredChallenge {
    id: Uuid,
    nonce: Vec<u8>,
}

/// `GET /devices/challenge` — a session-scoped, single-use nonce.
pub async fn challenge(
    State(state): State<AppState>,
    user: AuthenticatedUser,
) -> Result<Response, ApiError> {
    let mut nonce = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let expires_at = Utc::now() + Duration::seconds(state.config.challenge_ttl_secs);

    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ApiError::from_db(error, "begin challenge"))?;

    // Only the newest challenge for a session may be used.
    sqlx_core::query::query(
        "DELETE FROM device_challenges WHERE session_id = $1 AND consumed_at IS NULL",
    )
    .bind(user.session_id)
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "clear challenges"))?;

    sqlx_core::query::query(
        "INSERT INTO device_challenges (id, user_id, session_id, nonce, expires_at) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(user.user_id)
    .bind(user.session_id)
    .bind(nonce.as_slice())
    .bind(expires_at)
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "insert challenge"))?;

    transaction
        .commit()
        .await
        .map_err(|error| ApiError::from_db(error, "commit challenge"))?;

    Ok(ok(ChallengeResponse {
        challenge: STANDARD.encode(nonce),
        expires_at: format_time(expires_at),
    }))
}

/// `POST /devices` — consume the session challenge and register the key.
pub async fn enrol(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    body: Result<Json<EnrolRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = json_body(body)?;
    let device_id = parse_device_id(&request.device_id)?;
    let key = ParsedKey::parse(
        &request.key_id,
        &request.algorithm,
        &request.public_key_b64,
        &request.proof_b64,
    )?;

    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ApiError::from_db(error, "begin enrolment"))?;

    let stored = take_challenge(&mut transaction, user.user_id, user.session_id).await?;
    verify_proof(user.user_id, device_id, &key, &stored.nonce)?;

    sqlx_core::query::query("INSERT INTO devices (id, user_id) VALUES ($1, $2)")
        .bind(device_id)
        .bind(user.user_id)
        .execute(&mut *transaction)
        .await
        .map_err(map_device_conflict)?;

    insert_key(&mut transaction, device_id, &key).await?;
    consume_challenge(&mut transaction, stored.id).await?;

    transaction
        .commit()
        .await
        .map_err(|error| ApiError::from_db(error, "commit enrolment"))?;

    Ok(created(DeviceResponse {
        device_id,
        key_id: hex::encode(key.key_id),
        status: "active",
    }))
}

/// `POST /devices/{device_id}/revoke` — immediate admin revocation of a
/// device and every key it holds. Already-issued allowances cannot be synced
/// afterwards; no reserve is released here (that is the release job).
pub async fn revoke(
    State(state): State<AppState>,
    admin: AppAdmin,
    Path(raw_device_id): Path<String>,
) -> Result<Response, ApiError> {
    let device_id = parse_device_id(&raw_device_id)?;

    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ApiError::from_db(error, "begin revocation"))?;

    let device = sqlx_core::query::query(
        "SELECT user_id, status, revoked_at FROM devices WHERE id = $1 FOR UPDATE",
    )
    .bind(device_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "select device for revoke"))?;

    let Some(device) = device else {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            "device is not registered",
        ));
    };
    let owner_id: Uuid = device
        .try_get("user_id")
        .map_err(|_| ApiError::internal("could not read the device"))?;
    let status: String = device
        .try_get("status")
        .map_err(|_| ApiError::internal("could not read the device"))?;
    let revoked_at: Option<DateTime<Utc>> = device
        .try_get("revoked_at")
        .map_err(|_| ApiError::internal("could not read the device"))?;

    if status != "revoked" {
        sqlx_core::query::query(
            "UPDATE devices SET status = 'revoked', revoked_at = now(), updated_at = now()              WHERE id = $1",
        )
        .bind(device_id)
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "revoke device"))?;

        sqlx_core::query::query(
            "UPDATE device_public_keys SET status = 'revoked', valid_to = now()              WHERE device_id = $1 AND status IN ('active', 'retired')                AND (valid_to IS NULL OR valid_to > now())",
        )
        .bind(device_id)
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "revoke device keys"))?;

        sqlx_core::query::query(
            "INSERT INTO admin_events (id, target_user, action, actor_user, detail)              VALUES ($1, $2, 'device_revoked', $3, $4)",
        )
        .bind(Uuid::new_v4())
        .bind(owner_id)
        .bind(admin.user_id)
        .bind(serde_json::json!({ "device_id": device_id.to_string() }))
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "append revocation event"))?;
    }

    transaction
        .commit()
        .await
        .map_err(|error| ApiError::from_db(error, "commit revocation"))?;

    let revoked_at = match revoked_at {
        Some(value) => value,
        None => {
            let row = sqlx_core::query::query("SELECT revoked_at FROM devices WHERE id = $1")
                .bind(device_id)
                .fetch_one(&state.pool)
                .await
                .map_err(|error| ApiError::from_db(error, "read revocation time"))?;
            row.try_get("revoked_at")
                .map_err(|_| ApiError::internal("could not read the revocation time"))?
        }
    };

    Ok(ok(RevokedDeviceResponse {
        device_id,
        status: "revoked",
        revoked_at: format_time(revoked_at),
    }))
}

/// `POST /devices/{device_id}/keys` — rotate to a key proven by the same
/// session challenge. The old key keeps a bounded overlap for existing
/// allowances; the device counter is untouched.
pub async fn rotate_key(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Path(raw_device_id): Path<String>,
    body: Result<Json<RotateKeyRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let device_id = parse_device_id(&raw_device_id)?;
    let Json(request) = json_body(body)?;
    let key = ParsedKey::parse(
        &request.key_id,
        &request.algorithm,
        &request.public_key_b64,
        &request.proof_b64,
    )?;

    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ApiError::from_db(error, "begin rotation"))?;

    let device = sqlx_core::query::query(
        "SELECT status FROM devices WHERE id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(device_id)
    .bind(user.user_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "select device"))?;

    let Some(device) = device else {
        return Err(ApiError::new(
            ErrorCode::DeviceNotRegistered,
            "device is not registered to this account",
        ));
    };

    let status: String = device
        .try_get("status")
        .map_err(|_| ApiError::internal("could not read the device"))?;
    if status != "active" {
        return Err(ApiError::new(
            ErrorCode::DeviceKeyRevoked,
            "device key has been revoked",
        ));
    }

    let stored = take_challenge(&mut transaction, user.user_id, user.session_id).await?;
    verify_proof(user.user_id, device_id, &key, &stored.nonce)?;

    // Retire the active key with a bounded overlap. The old key only needs to
    // stay verifiable for allowances already issued against it, so its
    // `valid_to` is the latest such expiry, capped at the 24 h upper bound; with
    // no live allowance it retires immediately (`now()`). Issuance takes a
    // shared lock on the device row, so this cannot race a new allowance.
    let overlap_until = DEVICE_KEY_OVERLAP_SECS as f64;
    sqlx_core::query::query(
        "UPDATE device_public_keys SET status = 'retired', \
         valid_to = LEAST( \
             now() + make_interval(secs => $2::double precision), \
             COALESCE( \
                 (SELECT to_timestamp(MAX(a.expires_at)) \
                  FROM offline_allowances a \
                  WHERE a.device_id = $1 \
                    AND a.key_id = device_public_keys.key_id \
                    AND a.status IN ('active', 'exhausted') \
                    AND a.expires_at > EXTRACT(EPOCH FROM now())::bigint), \
                 now() \
             ) \
         ) \
         WHERE device_id = $1 AND status = 'active'",
    )
    .bind(device_id)
    .bind(overlap_until)
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "retire device key"))?;

    insert_key(&mut transaction, device_id, &key).await?;

    sqlx_core::query::query("UPDATE devices SET updated_at = now() WHERE id = $1")
        .bind(device_id)
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "touch device"))?;

    consume_challenge(&mut transaction, stored.id).await?;

    transaction
        .commit()
        .await
        .map_err(|error| ApiError::from_db(error, "commit rotation"))?;

    Ok(ok(DeviceResponse {
        device_id,
        key_id: hex::encode(key.key_id),
        status: "active",
    }))
}

async fn take_challenge(
    conn: &mut PgConnection,
    user_id: Uuid,
    session_id: Uuid,
) -> Result<StoredChallenge, ApiError> {
    let row = sqlx_core::query::query(
        "SELECT id, nonce, (expires_at <= now()) AS expired FROM device_challenges \
         WHERE session_id = $1 AND user_id = $2 AND consumed_at IS NULL \
         ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
    )
    .bind(session_id)
    .bind(user_id)
    .fetch_optional(conn)
    .await
    .map_err(|error| ApiError::from_db(error, "select challenge"))?;

    let Some(row) = row else {
        return Err(challenge_required());
    };

    let expired: bool = row
        .try_get("expired")
        .map_err(|_| ApiError::internal("could not read the challenge"))?;
    if expired {
        return Err(ApiError::new(
            ErrorCode::Expired,
            "device challenge has expired; request a new one",
        ));
    }

    Ok(StoredChallenge {
        id: row
            .try_get("id")
            .map_err(|_| ApiError::internal("could not read the challenge"))?,
        nonce: row
            .try_get("nonce")
            .map_err(|_| ApiError::internal("could not read the challenge"))?,
    })
}

async fn consume_challenge(conn: &mut PgConnection, id: Uuid) -> Result<(), ApiError> {
    let result = sqlx_core::query::query(
        "UPDATE device_challenges SET consumed_at = now() \
         WHERE id = $1 AND consumed_at IS NULL",
    )
    .bind(id)
    .execute(conn)
    .await
    .map_err(|error| ApiError::from_db(error, "consume challenge"))?;

    if result.rows_affected() != 1 {
        return Err(challenge_required());
    }
    Ok(())
}

async fn insert_key(
    conn: &mut PgConnection,
    device_id: Uuid,
    key: &ParsedKey,
) -> Result<(), ApiError> {
    sqlx_core::query::query(
        "INSERT INTO device_public_keys (key_id, device_id, public_key) \
         VALUES ($1, $2, $3)",
    )
    .bind(key.key_id.as_slice())
    .bind(device_id)
    .bind(key.public_key.as_slice())
    .execute(conn)
    .await
    .map_err(map_key_conflict)?;
    Ok(())
}

fn verify_proof(
    user_id: Uuid,
    device_id: Uuid,
    key: &ParsedKey,
    nonce: &[u8],
) -> Result<(), ApiError> {
    let challenge = Challenge {
        schema_version: payment_engine::SCHEMA_VERSION,
        user_id: user_id.as_bytes().to_vec(),
        device_id: device_id.as_bytes().to_vec(),
        public_key: key.public_key.to_vec(),
        challenge: nonce.to_vec(),
    };

    payment_engine::verify_with_public(&key.public_key, &challenge, &key.proof).map_err(|_| {
        ApiError::new(
            ErrorCode::SignatureInvalid,
            "device proof signature is invalid",
        )
    })
}

#[derive(Debug, Serialize)]
pub struct DeviceKeyResponse {
    pub key_id: String,
    pub device_id: Uuid,
    /// Standard base64 of the 32-byte Ed25519 public key.
    pub public_key_b64: String,
    pub status: String,
    pub valid_from: String,
    pub valid_to: Option<String>,
}

/// `GET /devices/keys/{key_id}` — a device's registered public key.
///
/// Offline verification needs the sender's 32-byte device key, which a payment
/// QR does not carry (it only has the 8-byte `key_id`). A recipient can fetch it
/// once while online and cache it. Device public keys are not secret; the
/// session requirement only limits anonymous scraping.
pub async fn device_key(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
    Path(key_id_hex): Path<String>,
) -> Result<Response, ApiError> {
    let key_id = decode_hex_exact::<8>(&key_id_hex, KEY_ID_FIELD)?;

    let row = sqlx_core::query::query(
        "SELECT key_id, device_id, public_key, status, valid_from, valid_to \
         FROM device_public_keys WHERE key_id = $1",
    )
    .bind(key_id.as_slice())
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "select device key"))?;

    let Some(row) = row else {
        return Err(ApiError::new(ErrorCode::NotFound, "no such device key"));
    };

    let stored_key_id: Vec<u8> = row
        .try_get("key_id")
        .map_err(|_| ApiError::internal("could not read the device key"))?;
    let device_id: Uuid = row
        .try_get("device_id")
        .map_err(|_| ApiError::internal("could not read the device key"))?;
    let public_key: Vec<u8> = row
        .try_get("public_key")
        .map_err(|_| ApiError::internal("could not read the device key"))?;
    let status: String = row
        .try_get("status")
        .map_err(|_| ApiError::internal("could not read the device key"))?;
    let valid_from: DateTime<Utc> = row
        .try_get("valid_from")
        .map_err(|_| ApiError::internal("could not read the device key"))?;
    let valid_to: Option<DateTime<Utc>> = row
        .try_get("valid_to")
        .map_err(|_| ApiError::internal("could not read the device key"))?;

    Ok(ok(DeviceKeyResponse {
        key_id: hex::encode(stored_key_id),
        device_id,
        public_key_b64: STANDARD.encode(public_key),
        status,
        valid_from: format_time(valid_from),
        valid_to: valid_to.map(format_time),
    }))
}

pub(super) fn parse_device_id(raw: &str) -> Result<Uuid, ApiError> {
    let id =
        Uuid::parse_str(raw.trim()).map_err(|_| malformed(DEVICE_ID_FIELD, "expected a UUID"))?;
    if id.get_version() != Some(Version::Random) {
        return Err(malformed(DEVICE_ID_FIELD, "expected a UUID v4"));
    }
    Ok(id)
}

fn decode_hex_exact<const N: usize>(value: &str, field: &'static str) -> Result<[u8; N], ApiError> {
    let bytes =
        hex::decode(value.trim()).map_err(|_| malformed(field, "expected lower-case hex"))?;
    bytes
        .try_into()
        .map_err(|_| malformed(field, format!("expected {N} bytes")))
}

fn decode_b64_exact<const N: usize>(value: &str, field: &'static str) -> Result<[u8; N], ApiError> {
    let bytes = decode_b64(value.trim()).ok_or_else(|| malformed(field, "expected base64"))?;
    bytes
        .try_into()
        .map_err(|_| malformed(field, format!("expected {N} bytes")))
}

fn decode_b64(value: &str) -> Option<Vec<u8>> {
    STANDARD
        .decode(value)
        .ok()
        .or_else(|| URL_SAFE_NO_PAD.decode(value).ok())
        .or_else(|| URL_SAFE.decode(value).ok())
}

fn challenge_required() -> ApiError {
    ApiError::new(
        ErrorCode::PayloadMalformed,
        "request a device challenge first",
    )
    .with_details(serde_json::json!({ "reason": "challenge_required" }))
}

fn map_device_conflict(error: sqlx_core::Error) -> ApiError {
    if let sqlx_core::Error::Database(ref db) = error {
        if db.constraint() == Some("devices_pkey") {
            return malformed(DEVICE_ID_FIELD, "device is already registered");
        }
    }
    ApiError::from_db(error, "insert device")
}

fn map_key_conflict(error: sqlx_core::Error) -> ApiError {
    if let sqlx_core::Error::Database(ref db) = error {
        match db.constraint() {
            Some("device_public_keys_pkey") => {
                return malformed(KEY_ID_FIELD, "key_id is already registered");
            }
            Some("device_public_keys_public_key_key") => {
                return malformed(PUBLIC_KEY_FIELD, "public key is already registered");
            }
            _ => {}
        }
    }
    ApiError::from_db(error, "insert device key")
}

fn malformed(field: &'static str, reason: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::PayloadMalformed, format!("{field} is invalid"))
        .with_details(serde_json::json!({ "field": field, "reason": reason.into() }))
}

fn format_time(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_key(seed: [u8; 32]) -> ParsedKey {
        let public_key = payment_engine::public_key_from_seed(&seed);
        let key_id = payment_engine::key_id(&public_key);
        ParsedKey {
            key_id,
            public_key,
            proof: [0u8; 64],
        }
    }

    #[test]
    fn parsed_key_requires_a_matching_key_id() {
        let seed = [9u8; 32];
        let public_key = payment_engine::public_key_from_seed(&seed);
        let key_id = payment_engine::key_id(&public_key);
        let encoded = STANDARD.encode(public_key);

        ParsedKey::parse(
            &hex::encode(key_id),
            "Ed25519",
            &encoded,
            &STANDARD.encode([1u8; 64]),
        )
        .expect("valid key");

        let wrong_id = ParsedKey::parse(
            &hex::encode([0u8; 8]),
            "Ed25519",
            &encoded,
            &STANDARD.encode([1u8; 64]),
        )
        .expect_err("mismatched key id");
        assert_eq!(wrong_id.code, ErrorCode::PayloadMalformed);

        let wrong_algorithm = ParsedKey::parse(
            &hex::encode(key_id),
            "Secp256k1",
            &encoded,
            &STANDARD.encode([1u8; 64]),
        )
        .expect_err("unsupported algorithm");
        assert_eq!(wrong_algorithm.code, ErrorCode::PayloadMalformed);
    }

    #[test]
    fn challenge_proof_binds_user_device_key_and_nonce() {
        let seed = [3u8; 32];
        let public_key = payment_engine::public_key_from_seed(&seed);
        let key_id = payment_engine::key_id(&public_key);
        let user_id = Uuid::new_v4();
        let device_id = Uuid::new_v4();
        let nonce = [7u8; 32];

        let challenge = Challenge {
            schema_version: payment_engine::SCHEMA_VERSION,
            user_id: user_id.as_bytes().to_vec(),
            device_id: device_id.as_bytes().to_vec(),
            public_key: public_key.to_vec(),
            challenge: nonce.to_vec(),
        };
        let proof = payment_engine::sign_with_seed(&seed, &challenge).expect("sign challenge");
        let key = ParsedKey {
            key_id,
            public_key,
            proof,
        };

        verify_proof(user_id, device_id, &key, &nonce).expect("valid proof");

        let tampered =
            verify_proof(user_id, device_id, &key, &[8u8; 32]).expect_err("tampered nonce");
        assert_eq!(tampered.code, ErrorCode::SignatureInvalid);

        let other_device = Uuid::new_v4();
        let wrong_device =
            verify_proof(user_id, other_device, &key, &nonce).expect_err("wrong device");
        assert_eq!(wrong_device.code, ErrorCode::SignatureInvalid);
    }

    #[test]
    fn device_ids_must_be_uuid_v4() {
        let v4 = Uuid::new_v4().to_string();
        assert_eq!(
            parse_device_id(&v4).expect("v4"),
            Uuid::parse_str(&v4).unwrap()
        );

        let v1 = "00000000-0000-1000-8000-000000000000";
        let error = parse_device_id(v1).expect_err("v1 rejected");
        assert_eq!(error.code, ErrorCode::PayloadMalformed);

        assert!(parse_device_id("not-a-uuid").is_err());
    }

    #[test]
    fn valid_key_helper_matches_engine_ids() {
        let key = valid_key([5u8; 32]);
        let public_key = payment_engine::public_key_from_seed(&[5u8; 32]);
        assert_eq!(key.public_key, public_key);
        assert_eq!(key.key_id, payment_engine::key_id(&public_key));
    }
}
