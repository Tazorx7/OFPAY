//! Transaction sync, preflight and read endpoints (`docs/API.md` §3.3).
//!
//! Each item carries the engine's full `OFPAY1` QR in base64. The service only
//! derives the state the engine's pure admission check needs (issuer/device
//! keys, allowance consumption, last counter, prior payload hash), then lets
//! `payment_engine::sync::evaluate_sync` make the decision. Every admitted item
//! commits in its own DB transaction with an outbox row held for the contest
//! window. Conflicts are frozen as reviews (`reviews` + `review_claims`) so app
//! admins can resolve them; the chain worker is a later slice.
//!
//! `POST /transactions/verify` runs the same engine checks without writing, and
//! the history/detail routes only expose transactions where the caller is the
//! sender or recipient.

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine as _;
use chrono::{DateTime, SecondsFormat, Utc};
use payment_engine::{EngineError, QrPayload};
use serde::{Deserialize, Serialize};
use sqlx_core::row::Row;
use uuid::{Uuid, Version};

use crate::auth::AuthenticatedUser;
use crate::envelope::ok;
use crate::error::{ApiError, ErrorCode};
use crate::state::AppState;

use super::{json_body, query_params};

#[derive(Debug, Deserialize)]
pub struct SyncRequest {
    pub batch_id: String,
    pub items: Vec<SyncItem>,
}

#[derive(Debug, Deserialize)]
pub struct SyncItem {
    pub tx_id: String,
    pub qr_b64: String,
}

#[derive(Debug, Serialize)]
pub struct SyncResponse {
    pub batch_id: Uuid,
    pub items: Vec<SyncItemResult>,
}

#[derive(Debug, Serialize)]
pub struct SyncItemResult {
    pub tx_id: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_id: Option<Uuid>,
}

/// `POST /transactions/sync` — one 200 response for a valid batch; per-item
/// outcomes never abort the rest of the batch.
///
/// `Idempotency-Key` is scoped to
/// `(user_id, sender_device_id, "POST /transactions/sync", key)`. The device is
/// the sender of the first item whose QR decodes; a batch with no decodable
/// item is not recorded. Replays re-run the items — the per-item `tx_id`
/// uniqueness is what prevents double effects — so the response reflects
/// current DB state; the stored copy is audit-only.
pub async fn sync(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    headers: HeaderMap,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(body) = json_body(body)?;
    let request: SyncRequest = serde_json::from_value(body.clone()).map_err(|error| {
        tracing::warn!(%error, "invalid sync request body");
        ApiError::new(ErrorCode::PayloadMalformed, "request body is malformed")
    })?;
    let batch_id = parse_batch_id(&request.batch_id)?;

    if request.items.len() > state.config.max_sync_batch {
        return Err(ApiError::new(
            ErrorCode::PayloadTooLarge,
            format!(
                "a sync batch may contain at most {} items",
                state.config.max_sync_batch
            ),
        ));
    }

    let claim = claim_sync_key(&state, &user, &headers, &body, &request.items).await?;

    let mut results = Vec::with_capacity(request.items.len());
    for item in request.items {
        results.push(process_item(&state, &user, batch_id, item).await);
    }

    let response = SyncResponse {
        batch_id,
        items: results,
    };

    // The stored response is audit-only: a replay above still reprocesses the
    // items so the caller sees the real, current per-item state.
    if let Some(claim) = claim {
        let mut transaction = state
            .pool
            .begin()
            .await
            .map_err(|error| ApiError::from_db(error, "begin sync idempotency record"))?;
        let data = serde_json::to_value(&response)
            .map_err(|_| ApiError::internal("could not serialise the sync response"))?;
        crate::idempotency::store_response(&mut transaction, claim.id, StatusCode::OK, &data)
            .await?;
        transaction
            .commit()
            .await
            .map_err(|error| ApiError::from_db(error, "commit sync idempotency record"))?;
    }

    Ok(ok(response))
}

/// Claims the sync `Idempotency-Key`, if present and scoped to a decodable
/// sender device. A reused key with a different body is `IDEMPOTENCY_CONFLICT`.
async fn claim_sync_key(
    state: &AppState,
    user: &AuthenticatedUser,
    headers: &HeaderMap,
    body: &serde_json::Value,
    items: &[SyncItem],
) -> Result<Option<crate::idempotency::Claim>, ApiError> {
    let Some(key) = crate::idempotency::parse_key(headers)? else {
        return Ok(None);
    };
    let Some(device_id) = first_decodable_device(items) else {
        return Ok(None);
    };
    // Only record keys for a device this caller actually owns; otherwise let the
    // per-item checks reject the batch instead of failing an FK on the record.
    let owned = sqlx_core::query::query("SELECT 1 FROM devices WHERE id = $1 AND user_id = $2")
        .bind(device_id)
        .bind(user.user_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|error| ApiError::from_db(error, "check sync idempotency device"))?;
    if owned.is_none() {
        return Ok(None);
    }
    let request_hash = crate::idempotency::request_hash(body);

    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ApiError::from_db(error, "begin sync idempotency claim"))?;
    let claim = crate::idempotency::claim(
        &mut transaction,
        user.user_id,
        device_id,
        SYNC_IDEMPOTENCY_SCOPE,
        &key,
        &request_hash,
    )
    .await?;
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::from_db(error, "commit sync idempotency claim"))?;
    Ok(Some(claim))
}

/// The sender device of the first item whose QR decodes to a UUID, mirroring
/// the decoding `process_item` does. Used only to scope the idempotency record.
fn first_decodable_device(items: &[SyncItem]) -> Option<Uuid> {
    items.iter().find_map(|item| {
        let bytes = decode_qr_b64(&item.qr_b64).ok()?;
        let qr = payment_engine::decode_qr(&bytes).ok()?;
        Uuid::from_slice(&qr.payment.sender_device_id).ok()
    })
}

const SYNC_IDEMPOTENCY_SCOPE: &str = "POST /transactions/sync";

async fn process_item(
    state: &AppState,
    user: &AuthenticatedUser,
    batch_id: Uuid,
    item: SyncItem,
) -> SyncItemResult {
    let submitted = item.tx_id.trim().to_owned();
    let qr_bytes = match decode_qr_b64(&item.qr_b64) {
        Ok(bytes) => bytes,
        Err(code) => return rejected(&submitted, code),
    };
    if qr_bytes.len() > payment_engine::QR_HARD_CAP {
        return rejected(&submitted, "PAYLOAD_MALFORMED");
    }
    let qr = match payment_engine::decode_qr(&qr_bytes) {
        Ok(qr) => qr,
        Err(error) => return rejected(&submitted, error.api_code()),
    };
    if payment_engine::check_tx_id(&qr.payment, &submitted).is_err() {
        return rejected(&submitted, "TX_ID_MISMATCH");
    }

    let payload_hash = match payment_engine::signing_bytes(&qr.payment) {
        Ok(bytes) => payment_engine::sha256(&bytes),
        Err(error) => return rejected(&submitted, error.api_code()),
    };

    let Some(issuer_public) = state.config.issuer_public_key(&qr.allowance.issuer_key_id) else {
        return rejected(&submitted, "ALLOWANCE_SIGNATURE_INVALID");
    };
    if payment_engine::verify_with_public(&issuer_public, &qr.allowance, &qr.allowance_signature)
        .is_err()
    {
        return rejected(&submitted, "ALLOWANCE_SIGNATURE_INVALID");
    }

    match process_item_db(
        state,
        user,
        batch_id,
        &submitted,
        &item.qr_b64,
        &qr_bytes,
        &qr,
        issuer_public,
        payload_hash,
    )
    .await
    {
        Ok(result) => result,
        Err(ItemFailure::Rejected(code)) => rejected(&submitted, code),
        Err(ItemFailure::Conflict { code, review_id }) => conflict(&submitted, code, review_id),
        Err(ItemFailure::ReviewRejected { code, review_id }) => {
            review_rejected(&submitted, code, review_id)
        }
        Err(ItemFailure::Internal(error)) => {
            tracing::error!(
                tx_id = %submitted,
                code = error.code.as_str(),
                message = %error.message,
                "transaction sync item failed"
            );
            rejected(&submitted, "INTERNAL")
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn process_item_db(
    state: &AppState,
    user: &AuthenticatedUser,
    batch_id: Uuid,
    submitted: &str,
    qr_b64: &str,
    qr_bytes: &[u8],
    qr: &QrPayload,
    issuer_public: [u8; 32],
    payload_hash: [u8; 32],
) -> Result<SyncItemResult, ItemFailure> {
    let allowance_id = uuid_bytes(&qr.allowance.allowance_id, "allowance_id")?;
    let sender_wallet_id = uuid_bytes(&qr.payment.sender_wallet_id, "sender_wallet_id")?;
    let recipient_wallet_id = uuid_bytes(&qr.payment.recipient_wallet_id, "recipient_wallet_id")?;
    let sender_device_id = uuid_bytes(&qr.payment.sender_device_id, "sender_device_id")?;
    let sender_key_id = key_bytes(&qr.payment.sender_key_id)?;

    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ItemFailure::Internal(ApiError::from_db(error, "begin sync item")))?;

    // The device row is the CAS target; locking it also serialises counters for
    // one device across concurrent item transactions.
    let device = sqlx_core::query::query(
        "SELECT user_id, status, last_counter FROM devices WHERE id = $1 FOR UPDATE",
    )
    .bind(sender_device_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ItemFailure::Internal(ApiError::from_db(error, "select sync device")))?;

    let Some(device) = device else {
        return Err(ItemFailure::Rejected("DEVICE_NOT_REGISTERED"));
    };
    let owner_id: Uuid = device
        .try_get("user_id")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the device")))?;
    if owner_id != user.user_id {
        return Err(ItemFailure::Rejected("DEVICE_NOT_REGISTERED"));
    }
    let device_status: String = device
        .try_get("status")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the device")))?;
    if device_status != "active" {
        return Err(ItemFailure::Rejected("DEVICE_KEY_REVOKED"));
    }
    let last_counter: i64 = device
        .try_get("last_counter")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the device")))?;

    let key = sqlx_core::query::query(
        "SELECT public_key, status, (valid_to IS NOT NULL AND valid_to <= now()) AS expired \
         FROM device_public_keys WHERE key_id = $1 AND device_id = $2",
    )
    .bind(sender_key_id.as_slice())
    .bind(sender_device_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ItemFailure::Internal(ApiError::from_db(error, "select sync device key")))?;

    let Some(key) = key else {
        return Err(ItemFailure::Rejected("DEVICE_KEY_REVOKED"));
    };
    let key_status: String = key
        .try_get("status")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the device key")))?;
    let key_expired: bool = key
        .try_get("expired")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the device key")))?;
    if key_status == "revoked" || key_expired {
        return Err(ItemFailure::Rejected("DEVICE_KEY_REVOKED"));
    }
    let sender_public: [u8; 32] = key
        .try_get::<Vec<u8>, _>("public_key")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the device key")))?
        .try_into()
        .map_err(|_| ItemFailure::Internal(ApiError::internal("stored device key is malformed")))?;
    if payment_engine::key_id(&sender_public) != sender_key_id {
        return Err(ItemFailure::Internal(ApiError::internal(
            "stored device key id does not match its public key",
        )));
    }

    let allowance = sqlx_core::query::query(
        "SELECT nonce, wallet_id, device_id, key_id, max_amount_minor, consumed_minor, \
                currency, expires_at, status \
         FROM offline_allowances WHERE allowance_id = $1 FOR UPDATE",
    )
    .bind(allowance_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ItemFailure::Internal(ApiError::from_db(error, "select sync allowance")))?;

    let Some(allowance) = allowance else {
        return Err(ItemFailure::Rejected("ALLOWANCE_MISMATCH"));
    };
    let stored_nonce: Vec<u8> = allowance
        .try_get("nonce")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the allowance")))?;
    let stored_wallet: Uuid = allowance
        .try_get("wallet_id")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the allowance")))?;
    let stored_device: Uuid = allowance
        .try_get("device_id")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the allowance")))?;
    let stored_key: Vec<u8> = allowance
        .try_get("key_id")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the allowance")))?;
    let max_amount_minor: i64 = allowance
        .try_get("max_amount_minor")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the allowance")))?;
    let consumed_minor: i64 = allowance
        .try_get("consumed_minor")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the allowance")))?;
    let stored_currency: String = allowance
        .try_get("currency")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the allowance")))?;
    let stored_expires_at: i64 = allowance
        .try_get("expires_at")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the allowance")))?;
    let allowance_status: String = allowance
        .try_get("status")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the allowance")))?;

    let max_minor = u64::try_from(max_amount_minor).map_err(|_| {
        ItemFailure::Internal(ApiError::internal("stored allowance amount is negative"))
    })?;
    let consumed = u64::try_from(consumed_minor).map_err(|_| {
        ItemFailure::Internal(ApiError::internal(
            "stored allowance consumption is negative",
        ))
    })?;
    if stored_nonce != qr.allowance.nonce
        || stored_wallet != sender_wallet_id
        || stored_device != sender_device_id
        || stored_key != sender_key_id
        || max_minor != qr.allowance.max_amount_minor
        || stored_currency != qr.allowance.currency
        || stored_expires_at != qr.allowance.expires_at
    {
        return Err(ItemFailure::Rejected("ALLOWANCE_MISMATCH"));
    }
    if allowance_status == "review" {
        return Err(ItemFailure::Conflict {
            code: "CONFLICT",
            review_id: None,
        });
    }
    if allowance_status == "released" {
        return Err(ItemFailure::Conflict {
            code: "ALLOWANCE_EXHAUSTED",
            review_id: None,
        });
    }
    if allowance_status == "expired" {
        return Err(ItemFailure::Rejected("EXPIRED"));
    }

    let wallet = sqlx_core::query::query("SELECT 1 FROM wallets WHERE id = $1 AND user_id = $2")
        .bind(sender_wallet_id)
        .bind(user.user_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| ItemFailure::Internal(ApiError::from_db(error, "select sender wallet")))?;
    if wallet.is_none() {
        return Err(ItemFailure::Rejected("ALLOWANCE_MISMATCH"));
    }

    let recipient = sqlx_core::query::query("SELECT 1 FROM wallets WHERE id = $1")
        .bind(recipient_wallet_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| {
            ItemFailure::Internal(ApiError::from_db(error, "select recipient wallet"))
        })?;
    if recipient.is_none() {
        return Err(ItemFailure::Rejected("RECIPIENT_UNKNOWN"));
    }

    let server_now: i64 =
        sqlx_core::query::query("SELECT EXTRACT(EPOCH FROM now())::bigint AS server_now")
            .fetch_one(&mut *transaction)
            .await
            .map_err(|error| ItemFailure::Internal(ApiError::from_db(error, "read server time")))?
            .try_get("server_now")
            .map_err(|_| {
                ItemFailure::Internal(ApiError::internal("could not read the server clock"))
            })?;

    let prior = sqlx_core::query::query(
        "SELECT t.payload_hash, t.state, o.status AS outbox_status \
         FROM transactions t LEFT JOIN blockchain_outbox o ON o.tx_id = t.tx_id \
         WHERE t.tx_id = $1 FOR SHARE OF t",
    )
    .bind(submitted)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ItemFailure::Internal(ApiError::from_db(error, "read prior transaction")))?;

    let prior_payload_hash = prior
        .as_ref()
        .map(|row| -> Result<[u8; 32], ItemFailure> {
            row.try_get::<Vec<u8>, _>("payload_hash")
                .map_err(|_| {
                    ItemFailure::Internal(ApiError::internal(
                        "could not read the prior transaction",
                    ))
                })?
                .try_into()
                .map_err(|_| {
                    ItemFailure::Internal(ApiError::internal("stored payload hash is malformed"))
                })
        })
        .transpose()?;
    let prior_state: Option<String> = prior
        .as_ref()
        .map(|row| row.try_get("state"))
        .transpose()
        .map_err(|_| {
            ItemFailure::Internal(ApiError::internal("could not read the prior transaction"))
        })?;
    let prior_chain_status: Option<String> = prior
        .as_ref()
        .map(|row| row.try_get("outbox_status"))
        .transpose()
        .map_err(|_| {
            ItemFailure::Internal(ApiError::internal("could not read the prior transaction"))
        })?;

    let last_counter = u64::try_from(last_counter).map_err(|_| {
        ItemFailure::Internal(ApiError::internal("stored device counter is negative"))
    })?;
    let outcome = payment_engine::sync::evaluate_sync(&payment_engine::sync::SyncCheck {
        qr_bytes,
        issuer_public,
        sender_public,
        submitted_tx_id: submitted,
        chain_context: &state.config.chain_context,
        server_now,
        last_counter,
        consumed_minor: consumed,
        prior_payload_hash,
        contest_window_secs: state.config.contest_window_secs,
    });

    match outcome {
        payment_engine::sync::SyncOutcome::Accepted { tx_id, held_until } => {
            let counter = i64::try_from(qr.payment.counter)
                .map_err(|_| ItemFailure::Rejected("AMOUNT_INVALID"))?;
            let amount = i64::try_from(qr.payment.amount_minor)
                .map_err(|_| ItemFailure::Rejected("AMOUNT_INVALID"))?;
            let created_at_device = qr.payment.created_at_device;
            let payment_expires_at = qr.payment.expires_at;

            let advanced = sqlx_core::query::query(
                "UPDATE devices SET last_counter = $2, updated_at = now() \
                 WHERE id = $1 AND last_counter < $2",
            )
            .bind(sender_device_id)
            .bind(counter)
            .execute(&mut *transaction)
            .await
            .map_err(|error| {
                ItemFailure::Internal(ApiError::from_db(error, "advance device counter"))
            })?;
            if advanced.rows_affected() != 1 {
                return Err(ItemFailure::Conflict {
                    code: "COUNTER_REPLAY",
                    review_id: None,
                });
            }

            let consumed_result = sqlx_core::query::query(
                "UPDATE offline_allowances \
                 SET consumed_minor = consumed_minor + $2, \
                     status = CASE WHEN consumed_minor + $2 >= max_amount_minor \
                                   THEN 'exhausted' ELSE status END \
                 WHERE allowance_id = $1 \
                   AND status IN ('active', 'exhausted') \
                   AND consumed_minor + $2 <= max_amount_minor",
            )
            .bind(allowance_id)
            .bind(amount)
            .execute(&mut *transaction)
            .await
            .map_err(|error| {
                ItemFailure::Internal(ApiError::from_db(error, "consume allowance"))
            })?;
            if consumed_result.rows_affected() != 1 {
                return Err(ItemFailure::Conflict {
                    code: "ALLOWANCE_EXHAUSTED",
                    review_id: None,
                });
            }

            sqlx_core::query::query(
                "INSERT INTO transactions \
                 (tx_id, payload_hash, batch_id, allowance_id, sender_wallet_id, \
                  recipient_wallet_id, sender_device_id, sender_key_id, amount_minor, \
                  currency, counter, created_at_device, payment_expires_at, state) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'GHS', $10, $11, $12, \
                         'BLOCKCHAIN_SUBMISSION')",
            )
            .bind(&tx_id)
            .bind(payload_hash.as_slice())
            .bind(batch_id)
            .bind(allowance_id)
            .bind(sender_wallet_id)
            .bind(recipient_wallet_id)
            .bind(sender_device_id)
            .bind(sender_key_id.as_slice())
            .bind(amount)
            .bind(counter)
            .bind(created_at_device)
            .bind(payment_expires_at)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_insert_error(error, "insert transaction"))?;

            sqlx_core::query::query(
                "INSERT INTO blockchain_outbox (tx_id, status, held_until) \
                 VALUES ($1, 'held', $2)",
            )
            .bind(&tx_id)
            .bind(held_until)
            .execute(&mut *transaction)
            .await
            .map_err(|error| {
                ItemFailure::Internal(ApiError::from_db(error, "insert outbox row"))
            })?;

            sqlx_core::query::query(
                "INSERT INTO reconciliation_events \
                 (id, tx_id, event_type, from_state, to_state, actor_user, detail) \
                 VALUES ($1, $2, 'sync_accepted', NULL, 'BLOCKCHAIN_SUBMISSION', $3, $4)",
            )
            .bind(Uuid::new_v4())
            .bind(&tx_id)
            .bind(user.user_id)
            .bind(serde_json::json!({
                "batch_id": batch_id,
                "counter": counter,
                "held_until": held_until,
            }))
            .execute(&mut *transaction)
            .await
            .map_err(|error| {
                ItemFailure::Internal(ApiError::from_db(error, "append sync event"))
            })?;

            transaction.commit().await.map_err(|error| {
                ItemFailure::Internal(ApiError::from_db(error, "commit sync item"))
            })?;

            Ok(SyncItemResult {
                tx_id: submitted.to_owned(),
                status: "BLOCKCHAIN_SUBMISSION".to_owned(),
                code: None,
                chain_status: Some("held".to_owned()),
                review_id: None,
            })
        }
        payment_engine::sync::SyncOutcome::Duplicate { tx_id } => {
            transaction.rollback().await.map_err(|error| {
                ItemFailure::Internal(ApiError::from_db(error, "rollback duplicate"))
            })?;
            Ok(SyncItemResult {
                tx_id,
                status: prior_state.unwrap_or_else(|| "BLOCKCHAIN_SUBMISSION".to_owned()),
                code: Some("DUPLICATE_TX"),
                chain_status: prior_chain_status,
                review_id: None,
            })
        }
        payment_engine::sync::SyncOutcome::Conflict(error) => {
            let code = engine_code(error);
            let outcome = persist_review(
                &mut transaction,
                qr,
                submitted,
                payload_hash,
                batch_id,
                allowance_id,
                sender_wallet_id,
                recipient_wallet_id,
                sender_device_id,
                sender_key_id,
                code,
                qr_b64,
            )
            .await?;
            transaction.commit().await.map_err(|error| {
                ItemFailure::Internal(ApiError::from_db(error, "commit review"))
            })?;
            match outcome {
                ReviewOutcome::None => Err(ItemFailure::Conflict {
                    code,
                    review_id: None,
                }),
                ReviewOutcome::Open { review_id } => Err(ItemFailure::Conflict {
                    code,
                    review_id: Some(review_id),
                }),
                ReviewOutcome::Rejected { review_id } => Err(ItemFailure::ReviewRejected {
                    code: "CONFLICT",
                    review_id,
                }),
                ReviewOutcome::ChainBound => Err(ItemFailure::Rejected("CHAIN_BOUND")),
            }
        }
        payment_engine::sync::SyncOutcome::Rejected(error) => {
            transaction.rollback().await.map_err(|rollback| {
                ItemFailure::Internal(ApiError::from_db(rollback, "rollback rejection"))
            })?;
            Err(ItemFailure::Rejected(engine_code(error)))
        }
    }
}

/// Freezes a conflicting claim as a review. Returns `None` when there is no
/// accepted transaction to hold it against, or when the conflict is a
/// different-bytes duplicate that is not a legitimate offline race.
#[allow(clippy::too_many_arguments)]
async fn persist_review(
    conn: &mut sqlx_postgres::PgConnection,
    qr: &QrPayload,
    submitted: &str,
    payload_hash: [u8; 32],
    batch_id: Uuid,
    allowance_id: Uuid,
    sender_wallet_id: Uuid,
    recipient_wallet_id: Uuid,
    sender_device_id: Uuid,
    sender_key_id: [u8; 8],
    reason: &'static str,
    qr_b64: &str,
) -> Result<ReviewOutcome, ItemFailure> {
    if reason == "DUPLICATE_TX_DIFFERENT_PAYLOAD" {
        return Ok(ReviewOutcome::None);
    }

    if let Some(existing) = existing_review(conn, submitted).await? {
        return Ok(existing);
    }

    let (Ok(counter), Ok(amount)) = (
        i64::try_from(qr.payment.counter),
        i64::try_from(qr.payment.amount_minor),
    ) else {
        return Ok(ReviewOutcome::None);
    };

    // Candidate first claims are reversible live claims: a claim already
    // submitted to the chain (outbox `submitted`/`confirming`/`confirmed`)
    // cannot be reversed, so a conflict against it is final-rejected rather
    // than frozen as an unresolvable review. Expired claims already returned
    // their consumption and are not reversible either.
    let first_claim = sqlx_core::query::query(
        "SELECT t.tx_id, o.status AS outbox_status \
         FROM transactions t \
         LEFT JOIN blockchain_outbox o ON o.tx_id = t.tx_id \
         WHERE t.state IN ('BLOCKCHAIN_SUBMISSION', 'REVIEW_REQUIRED') \
           AND ((t.sender_device_id = $1 AND t.counter = $2) \
                OR (t.allowance_id = $3 AND t.counter = $2)) \
         ORDER BY t.server_received_at, t.tx_id LIMIT 1",
    )
    .bind(sender_device_id)
    .bind(counter)
    .bind(allowance_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|error| {
        ItemFailure::Internal(ApiError::from_db(error, "select conflicting transaction"))
    })?;

    // Cumulative exhaustion may not share a counter with any single claim;
    // attribute the review to the latest accepted spend on the allowance.
    let first_claim = match first_claim {
        Some(row) => Some(row),
        None => sqlx_core::query::query(
            "SELECT t.tx_id, o.status AS outbox_status \
             FROM transactions t \
             LEFT JOIN blockchain_outbox o ON o.tx_id = t.tx_id \
             WHERE t.allowance_id = $1 \
               AND t.state IN ('BLOCKCHAIN_SUBMISSION', 'REVIEW_REQUIRED') \
             ORDER BY t.server_received_at DESC, t.tx_id LIMIT 1",
        )
        .bind(allowance_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|error| {
            ItemFailure::Internal(ApiError::from_db(error, "select prior allowance claim"))
        })?,
    };

    let Some(first_claim) = first_claim else {
        return Ok(ReviewOutcome::None);
    };
    let first_tx_id: String = first_claim
        .try_get("tx_id")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the prior claim")))?;
    let first_outbox: Option<String> = first_claim
        .try_get("outbox_status")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the prior claim")))?;
    if first_outbox
        .as_deref()
        .is_some_and(|status| matches!(status, "submitted" | "confirming" | "confirmed"))
    {
        return Ok(ReviewOutcome::ChainBound);
    }

    let review_id = Uuid::new_v4();
    let inserted = sqlx_core::query::query(
        "INSERT INTO reviews (review_id, reason, first_tx_id, other_tx_id) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (other_tx_id) DO NOTHING",
    )
    .bind(review_id)
    .bind(reason)
    .bind(&first_tx_id)
    .bind(submitted)
    .execute(&mut *conn)
    .await
    .map_err(|error| ItemFailure::Internal(ApiError::from_db(error, "insert review")))?;

    if inserted.rows_affected() == 0 {
        return existing_review(conn, submitted)
            .await?
            .ok_or_else(|| ItemFailure::Internal(ApiError::internal("review vanished")));
    }

    sqlx_core::query::query(
        "INSERT INTO review_claims \
         (review_id, tx_id, payload_hash, batch_id, allowance_id, sender_wallet_id, \
          recipient_wallet_id, sender_device_id, sender_key_id, amount_minor, counter, \
          created_at_device, payment_expires_at, qr_b64) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(review_id)
    .bind(submitted)
    .bind(payload_hash.as_slice())
    .bind(batch_id)
    .bind(allowance_id)
    .bind(sender_wallet_id)
    .bind(recipient_wallet_id)
    .bind(sender_device_id)
    .bind(sender_key_id.as_slice())
    .bind(amount)
    .bind(counter)
    .bind(qr.payment.created_at_device)
    .bind(qr.payment.expires_at)
    .bind(qr_b64)
    .execute(&mut *conn)
    .await
    .map_err(|error| ItemFailure::Internal(ApiError::from_db(error, "insert review claim")))?;

    Ok(ReviewOutcome::Open { review_id })
}

async fn existing_review(
    conn: &mut sqlx_postgres::PgConnection,
    other_tx_id: &str,
) -> Result<Option<ReviewOutcome>, ItemFailure> {
    let row = sqlx_core::query::query(
        "SELECT review_id, state, decision FROM reviews WHERE other_tx_id = $1",
    )
    .bind(other_tx_id)
    .fetch_optional(conn)
    .await
    .map_err(|error| ItemFailure::Internal(ApiError::from_db(error, "read review")))?;

    let Some(row) = row else {
        return Ok(None);
    };
    let review_id: Uuid = row
        .try_get("review_id")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the review")))?;
    let state: String = row
        .try_get("state")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the review")))?;
    let decision: Option<String> = row
        .try_get("decision")
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the review")))?;

    if state == "resolved" && decision.as_deref() != Some("AWARD_OTHER") {
        Ok(Some(ReviewOutcome::Rejected { review_id }))
    } else {
        Ok(Some(ReviewOutcome::Open { review_id }))
    }
}

#[derive(Debug)]
enum ItemFailure {
    Rejected(&'static str),
    Conflict {
        code: &'static str,
        review_id: Option<Uuid>,
    },
    ReviewRejected {
        code: &'static str,
        review_id: Uuid,
    },
    Internal(ApiError),
}

/// Result of trying to persist a conflict as a review.
enum ReviewOutcome {
    /// No review could be attached (for example a different-payload duplicate).
    None,
    Open {
        review_id: Uuid,
    },
    /// The review already resolved against this claim.
    Rejected {
        review_id: Uuid,
    },
    /// The conflicting accepted claim is already chain-bound, so it cannot be
    /// reversed or reviewed; the incoming claim is final-rejected.
    ChainBound,
}

fn rejected(tx_id: &str, code: &'static str) -> SyncItemResult {
    SyncItemResult {
        tx_id: tx_id.to_owned(),
        status: "REJECTED".to_owned(),
        code: Some(code),
        chain_status: None,
        review_id: None,
    }
}

fn review_rejected(tx_id: &str, code: &'static str, review_id: Uuid) -> SyncItemResult {
    SyncItemResult {
        tx_id: tx_id.to_owned(),
        status: "REJECTED".to_owned(),
        code: Some(code),
        chain_status: None,
        review_id: Some(review_id),
    }
}

fn conflict(tx_id: &str, code: &'static str, review_id: Option<Uuid>) -> SyncItemResult {
    SyncItemResult {
        tx_id: tx_id.to_owned(),
        status: "REVIEW_REQUIRED".to_owned(),
        code: Some(code),
        chain_status: None,
        review_id,
    }
}

fn engine_code(error: EngineError) -> &'static str {
    error.api_code()
}

fn map_insert_error(error: sqlx_core::Error, context: &'static str) -> ItemFailure {
    if let sqlx_core::Error::Database(ref db) = error {
        match db.constraint() {
            Some("transactions_pkey") | Some("transactions_payload_hash_key") => {
                return ItemFailure::Conflict {
                    code: "DUPLICATE_TX_DIFFERENT_PAYLOAD",
                    review_id: None,
                };
            }
            Some("transactions_device_counter_unique")
            | Some("transactions_allowance_counter_unique") => {
                return ItemFailure::Conflict {
                    code: "COUNTER_REPLAY",
                    review_id: None,
                };
            }
            _ => {}
        }
    }
    ItemFailure::Internal(ApiError::from_db(error, context))
}

fn parse_batch_id(raw: &str) -> Result<Uuid, ApiError> {
    let value = Uuid::parse_str(raw.trim()).map_err(|_| {
        ApiError::new(ErrorCode::PayloadMalformed, "batch_id must be a UUID")
            .with_details(serde_json::json!({ "field": "batch_id" }))
    })?;
    if value.get_version() != Some(Version::Random) {
        return Err(
            ApiError::new(ErrorCode::PayloadMalformed, "batch_id must be a UUID v4")
                .with_details(serde_json::json!({ "field": "batch_id" })),
        );
    }
    Ok(value)
}

fn decode_qr_b64(raw: &str) -> Result<Vec<u8>, &'static str> {
    let value = raw.trim();
    if value.is_empty() {
        return Err("PAYLOAD_MALFORMED");
    }
    STANDARD
        .decode(value)
        .or_else(|_| URL_SAFE_NO_PAD.decode(value))
        .or_else(|_| URL_SAFE.decode(value))
        .map_err(|_| "PAYLOAD_MALFORMED")
}

fn uuid_bytes(_bytes: &[u8], _field: &'static str) -> Result<Uuid, ItemFailure> {
    Uuid::from_slice(_bytes).map_err(|_| ItemFailure::Rejected("PAYLOAD_MALFORMED"))
}

fn key_bytes(bytes: &[u8]) -> Result<[u8; 8], ItemFailure> {
    bytes
        .try_into()
        .map_err(|_| ItemFailure::Rejected("PAYLOAD_MALFORMED"))
}

// ---------------------------------------------------------------------------
// Read-only preflight and history.
// ---------------------------------------------------------------------------

const TRANSACTION_STATES: [&str; 6] = [
    "BLOCKCHAIN_SUBMISSION",
    "REVIEW_REQUIRED",
    "REJECTED",
    "EXPIRED",
    "CONFLICT",
    "RECONCILED",
];

#[derive(Debug, Deserialize)]
pub struct VerifyRequest {
    pub tx_id: String,
    pub qr_b64: String,
}

#[derive(Debug, Serialize)]
pub struct VerifyResponse {
    pub valid: bool,
    pub tx_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
}

/// `POST /transactions/verify` — authenticated preflight with no DB writes.
/// Invalid payments return `200` with `data.valid = false` and an engine code.
pub async fn verify(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    body: Result<Json<VerifyRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = json_body(body)?;
    enforce_verify_rate_limit(&state, &user)?;
    Ok(ok(verify_preflight(&state, &user, request).await?))
}

fn enforce_verify_rate_limit(state: &AppState, user: &AuthenticatedUser) -> Result<(), ApiError> {
    match state
        .verify_limiter
        .check_and_record(&format!("verify:{}", user.user_id))
    {
        Ok(()) => Ok(()),
        Err(retry_after) => Err(ApiError::new(
            ErrorCode::RateLimited,
            "too many verification preflight requests; try again later",
        )
        .with_details(serde_json::json!({
            "retry_after_secs": retry_after.as_secs().max(1),
        }))),
    }
}

async fn verify_preflight(
    state: &AppState,
    user: &AuthenticatedUser,
    request: VerifyRequest,
) -> Result<VerifyResponse, ApiError> {
    let submitted = request.tx_id.trim().to_owned();
    let qr_bytes = match decode_qr_b64(&request.qr_b64) {
        Ok(bytes) => bytes,
        Err(code) => return Ok(invalid(&submitted, code)),
    };
    if qr_bytes.len() > payment_engine::QR_HARD_CAP {
        return Ok(invalid(&submitted, "PAYLOAD_MALFORMED"));
    }
    let qr = match payment_engine::decode_qr(&qr_bytes) {
        Ok(qr) => qr,
        Err(error) => return Ok(invalid(&submitted, error.api_code())),
    };
    if payment_engine::check_tx_id(&qr.payment, &submitted).is_err() {
        return Ok(invalid(&submitted, "TX_ID_MISMATCH"));
    }

    let Some(issuer_public) = state.config.issuer_public_key(&qr.allowance.issuer_key_id) else {
        return Ok(invalid(&submitted, "ALLOWANCE_SIGNATURE_INVALID"));
    };

    let sender_device_id = match Uuid::from_slice(&qr.payment.sender_device_id) {
        Ok(value) => value,
        Err(_) => return Ok(invalid(&submitted, "PAYLOAD_MALFORMED")),
    };
    let sender_key_id: [u8; 8] = match qr.payment.sender_key_id.as_slice().try_into() {
        Ok(value) => value,
        Err(_) => return Ok(invalid(&submitted, "PAYLOAD_MALFORMED")),
    };
    let allowance_id = match Uuid::from_slice(&qr.allowance.allowance_id) {
        Ok(value) => value,
        Err(_) => return Ok(invalid(&submitted, "PAYLOAD_MALFORMED")),
    };
    let sender_wallet_id = match Uuid::from_slice(&qr.payment.sender_wallet_id) {
        Ok(value) => value,
        Err(_) => return Ok(invalid(&submitted, "PAYLOAD_MALFORMED")),
    };
    let recipient_wallet_id = match Uuid::from_slice(&qr.payment.recipient_wallet_id) {
        Ok(value) => value,
        Err(_) => return Ok(invalid(&submitted, "PAYLOAD_MALFORMED")),
    };

    let server_now: i64 =
        sqlx_core::query::query("SELECT EXTRACT(EPOCH FROM now())::bigint AS server_now")
            .fetch_one(&state.pool)
            .await
            .map_err(|error| ApiError::from_db(error, "read server time"))?
            .try_get("server_now")
            .map_err(|_| ApiError::internal("could not read the server clock"))?;

    // Scope the preflight to the caller's own sender device and allowance so
    // the endpoint cannot be used as a cross-account validity oracle.
    let device = sqlx_core::query::query(
        "SELECT status, last_counter FROM devices WHERE id = $1 AND user_id = $2",
    )
    .bind(sender_device_id)
    .bind(user.user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "select verify device"))?;

    let Some(device) = device else {
        return Ok(invalid(&submitted, "DEVICE_NOT_REGISTERED"));
    };
    let device_status: String = device
        .try_get("status")
        .map_err(|_| ApiError::internal("could not read the device"))?;
    if device_status != "active" {
        return Ok(invalid(&submitted, "DEVICE_KEY_REVOKED"));
    }
    let last_counter: i64 = device
        .try_get("last_counter")
        .map_err(|_| ApiError::internal("could not read the device"))?;

    let key = sqlx_core::query::query(
        "SELECT public_key, status, (valid_to IS NOT NULL AND valid_to <= now()) AS expired \
         FROM device_public_keys WHERE key_id = $1 AND device_id = $2",
    )
    .bind(sender_key_id.as_slice())
    .bind(sender_device_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "select verify device key"))?;

    let Some(key) = key else {
        return Ok(invalid(&submitted, "DEVICE_KEY_REVOKED"));
    };
    let key_status: String = key
        .try_get("status")
        .map_err(|_| ApiError::internal("could not read the device key"))?;
    let key_expired: bool = key
        .try_get("expired")
        .map_err(|_| ApiError::internal("could not read the device key"))?;
    if key_status == "revoked" || key_expired {
        return Ok(invalid(&submitted, "DEVICE_KEY_REVOKED"));
    }
    let sender_public: [u8; 32] = key
        .try_get::<Vec<u8>, _>("public_key")
        .map_err(|_| ApiError::internal("could not read the device key"))?
        .try_into()
        .map_err(|_| ApiError::internal("stored device key is malformed"))?;
    if payment_engine::key_id(&sender_public) != sender_key_id {
        return Ok(invalid(&submitted, "DEVICE_KEY_REVOKED"));
    }

    let allowance = sqlx_core::query::query(
        "SELECT a.nonce, a.wallet_id, a.device_id, a.key_id, a.max_amount_minor, \
                a.consumed_minor, a.currency, a.expires_at, a.status \
         FROM offline_allowances a \
         JOIN wallets w ON w.id = a.wallet_id \
         WHERE a.allowance_id = $1 AND w.user_id = $2",
    )
    .bind(allowance_id)
    .bind(user.user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "select verify allowance"))?;

    let Some(allowance) = allowance else {
        return Ok(invalid(&submitted, "ALLOWANCE_MISMATCH"));
    };
    let stored_nonce: Vec<u8> = allowance
        .try_get("nonce")
        .map_err(|_| ApiError::internal("could not read the allowance"))?;
    let stored_wallet: Uuid = allowance
        .try_get("wallet_id")
        .map_err(|_| ApiError::internal("could not read the allowance"))?;
    let stored_device: Uuid = allowance
        .try_get("device_id")
        .map_err(|_| ApiError::internal("could not read the allowance"))?;
    let stored_key: Vec<u8> = allowance
        .try_get("key_id")
        .map_err(|_| ApiError::internal("could not read the allowance"))?;
    let max_amount_minor: i64 = allowance
        .try_get("max_amount_minor")
        .map_err(|_| ApiError::internal("could not read the allowance"))?;
    let consumed_minor: i64 = allowance
        .try_get("consumed_minor")
        .map_err(|_| ApiError::internal("could not read the allowance"))?;
    let stored_currency: String = allowance
        .try_get("currency")
        .map_err(|_| ApiError::internal("could not read the allowance"))?;
    let stored_expires_at: i64 = allowance
        .try_get("expires_at")
        .map_err(|_| ApiError::internal("could not read the allowance"))?;
    let allowance_status: String = allowance
        .try_get("status")
        .map_err(|_| ApiError::internal("could not read the allowance"))?;

    let max_minor = u64::try_from(max_amount_minor)
        .map_err(|_| ApiError::internal("stored allowance amount is negative"))?;
    let consumed = u64::try_from(consumed_minor)
        .map_err(|_| ApiError::internal("stored allowance consumption is negative"))?;
    if stored_nonce != qr.allowance.nonce
        || stored_wallet != sender_wallet_id
        || stored_device != sender_device_id
        || stored_key != sender_key_id
        || max_minor != qr.allowance.max_amount_minor
        || stored_currency != qr.allowance.currency
        || stored_expires_at != qr.allowance.expires_at
    {
        return Ok(invalid(&submitted, "ALLOWANCE_MISMATCH"));
    }
    if allowance_status == "review" {
        return Ok(invalid(&submitted, "CONFLICT"));
    }
    if allowance_status == "released" {
        return Ok(invalid(&submitted, "ALLOWANCE_EXHAUSTED"));
    }
    if allowance_status == "expired" {
        return Ok(invalid(&submitted, "EXPIRED"));
    }

    let recipient = sqlx_core::query::query("SELECT 1 FROM wallets WHERE id = $1")
        .bind(recipient_wallet_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|error| ApiError::from_db(error, "select verify recipient"))?;
    if recipient.is_none() {
        return Ok(invalid(&submitted, "RECIPIENT_UNKNOWN"));
    }

    if let Err(error) = payment_engine::verify_qr(
        &qr,
        &issuer_public,
        &sender_public,
        server_now,
        &state.config.chain_context,
    ) {
        return Ok(invalid(&submitted, error.api_code()));
    }
    let last_counter = u64::try_from(last_counter)
        .map_err(|_| ApiError::internal("stored device counter is negative"))?;
    if let Err(error) = payment_engine::validate_payment(
        &qr.payment,
        &qr.allowance,
        server_now,
        last_counter,
        consumed,
    ) {
        return Ok(invalid(&submitted, error.api_code()));
    }

    Ok(VerifyResponse {
        valid: true,
        tx_id: submitted,
        code: None,
    })
}

fn invalid(tx_id: &str, code: &'static str) -> VerifyResponse {
    VerifyResponse {
        valid: false,
        tx_id: tx_id.to_owned(),
        code: Some(code),
    }
}

#[derive(Debug, Deserialize)]
pub struct HistoryQuery {
    pub status: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct TransactionSummary {
    pub tx_id: String,
    pub direction: String,
    pub amount_minor: i64,
    pub currency: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain_status: Option<String>,
    pub counterparty_wallet_id: Uuid,
    pub created_at_device: i64,
    pub payment_expires_at: i64,
    pub server_received_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_code: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct HistoryResponse {
    pub transactions: Vec<TransactionSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct TransactionDetail {
    pub tx_id: String,
    pub direction: String,
    pub batch_id: Uuid,
    pub allowance_id: Uuid,
    pub sender_wallet_id: Uuid,
    pub recipient_wallet_id: Uuid,
    pub counterparty_wallet_id: Uuid,
    pub sender_device_id: Uuid,
    pub sender_key_id: String,
    pub amount_minor: i64,
    pub currency: String,
    pub counter: i64,
    pub created_at_device: i64,
    pub payment_expires_at: i64,
    pub server_received_at: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain_status: Option<String>,
}

/// `GET /transactions` — newest-first history for wallets owned by the caller.
pub async fn history(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    query: Result<Query<HistoryQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(query) = query_params(query)?;
    let status = parse_status(query.status.as_deref())?;
    let limit = parse_limit(query.limit)?;
    let (cursor_time, cursor_tx) = match query.cursor.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let (time, tx_id) = parse_cursor(raw)?;
            (Some(time), Some(tx_id))
        }
        _ => (None, None),
    };

    let rows = sqlx_core::query::query(
        "SELECT t.tx_id, t.amount_minor, t.currency, t.state, t.created_at_device, \
                t.payment_expires_at, t.server_received_at, t.failure_code, \
                o.status AS outbox_status, \
                CASE WHEN sw.user_id = $1 AND rw.user_id = $1 THEN 'self' \
                     WHEN sw.user_id = $1 THEN 'sent' ELSE 'received' END AS direction, \
                CASE WHEN sw.user_id = $1 THEN t.recipient_wallet_id \
                     ELSE t.sender_wallet_id END AS counterparty_wallet_id \
         FROM transactions t \
         JOIN wallets sw ON sw.id = t.sender_wallet_id \
         JOIN wallets rw ON rw.id = t.recipient_wallet_id \
         LEFT JOIN blockchain_outbox o ON o.tx_id = t.tx_id \
         WHERE (sw.user_id = $1 OR rw.user_id = $1) \
           AND ($2::text IS NULL OR t.state = $2) \
           AND ($3::timestamptz IS NULL OR (t.server_received_at, t.tx_id) < ($3, $4::text)) \
         ORDER BY t.server_received_at DESC, t.tx_id DESC \
         LIMIT $5",
    )
    .bind(user.user_id)
    .bind(status.as_deref())
    .bind(cursor_time)
    .bind(cursor_tx.as_deref())
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "select transaction history"))?;

    let has_more = rows.len() > limit as usize;
    let mut transactions = Vec::with_capacity(rows.len().min(limit as usize));
    for row in rows.iter().take(limit as usize) {
        transactions.push(summary_from_row(row)?);
    }
    let next_cursor = if has_more {
        let row = &rows[limit as usize - 1];
        let time: DateTime<Utc> = row
            .try_get("server_received_at")
            .map_err(|_| ApiError::internal("could not read a transaction"))?;
        let tx_id: String = row
            .try_get("tx_id")
            .map_err(|_| ApiError::internal("could not read a transaction"))?;
        Some(encode_cursor(time, &tx_id))
    } else {
        None
    };

    Ok(ok(HistoryResponse {
        transactions,
        next_cursor,
    }))
}

/// `GET /transactions/{tx_id}` — detail for a transaction the caller is party to.
pub async fn detail(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Path(raw_tx_id): Path<String>,
) -> Result<Response, ApiError> {
    let tx_id = raw_tx_id.trim().to_owned();
    if !is_tx_id(&tx_id) {
        return Err(ApiError::new(
            ErrorCode::PayloadMalformed,
            "tx_id must be a lower-case 64-character hex SHA-256",
        )
        .with_details(serde_json::json!({ "field": "tx_id" })));
    }

    let row = sqlx_core::query::query(
        "SELECT t.tx_id, t.batch_id, t.allowance_id, t.sender_wallet_id, \
                t.recipient_wallet_id, t.sender_device_id, t.sender_key_id, \
                t.amount_minor, t.currency, t.counter, t.created_at_device, \
                t.payment_expires_at, t.server_received_at, t.state, t.failure_code, \
                o.status AS outbox_status, \
                CASE WHEN sw.user_id = $2 AND rw.user_id = $2 THEN 'self' \
                     WHEN sw.user_id = $2 THEN 'sent' ELSE 'received' END AS direction, \
                CASE WHEN sw.user_id = $2 THEN t.recipient_wallet_id \
                     ELSE t.sender_wallet_id END AS counterparty_wallet_id \
         FROM transactions t \
         JOIN wallets sw ON sw.id = t.sender_wallet_id \
         JOIN wallets rw ON rw.id = t.recipient_wallet_id \
         LEFT JOIN blockchain_outbox o ON o.tx_id = t.tx_id \
         WHERE t.tx_id = $1 AND (sw.user_id = $2 OR rw.user_id = $2)",
    )
    .bind(&tx_id)
    .bind(user.user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "select transaction detail"))?;

    let Some(row) = row else {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            "transaction not found for this account",
        ));
    };

    let server_received_at: DateTime<Utc> = row
        .try_get("server_received_at")
        .map_err(|_| ApiError::internal("could not read the transaction"))?;
    let sender_key_id: Vec<u8> = row
        .try_get("sender_key_id")
        .map_err(|_| ApiError::internal("could not read the transaction"))?;

    Ok(ok(TransactionDetail {
        tx_id: row
            .try_get("tx_id")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        direction: row
            .try_get("direction")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        batch_id: row
            .try_get("batch_id")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        allowance_id: row
            .try_get("allowance_id")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        sender_wallet_id: row
            .try_get("sender_wallet_id")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        recipient_wallet_id: row
            .try_get("recipient_wallet_id")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        counterparty_wallet_id: row
            .try_get("counterparty_wallet_id")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        sender_device_id: row
            .try_get("sender_device_id")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        sender_key_id: hex::encode(sender_key_id),
        amount_minor: row
            .try_get("amount_minor")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        currency: row
            .try_get("currency")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        counter: row
            .try_get("counter")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        created_at_device: row
            .try_get("created_at_device")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        payment_expires_at: row
            .try_get("payment_expires_at")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        server_received_at: server_received_at.to_rfc3339_opts(SecondsFormat::Secs, true),
        status: row
            .try_get("state")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        failure_code: row
            .try_get("failure_code")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
        chain_status: row
            .try_get("outbox_status")
            .map_err(|_| ApiError::internal("could not read the transaction"))?,
    }))
}

#[derive(Debug, Serialize)]
pub struct ReconciliationResponse {
    pub tx_id: String,
    pub events: Vec<ReconciliationEvent>,
}

#[derive(Debug, Serialize)]
pub struct ReconciliationEvent {
    pub id: Uuid,
    pub event_type: String,
    pub from_state: Option<String>,
    pub to_state: Option<String>,
    pub actor_user: Option<Uuid>,
    pub detail: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

/// `GET /transactions/{tx_id}/reconciliation` — append-only audit trail for a
/// transaction the caller is party to, oldest first.
pub async fn reconciliation(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Path(raw_tx_id): Path<String>,
) -> Result<Response, ApiError> {
    let tx_id = raw_tx_id.trim().to_owned();
    if !is_tx_id(&tx_id) {
        return Err(ApiError::new(
            ErrorCode::PayloadMalformed,
            "tx_id must be a lower-case 64-character hex SHA-256",
        )
        .with_details(serde_json::json!({ "field": "tx_id" })));
    }

    let exists = sqlx_core::query::query(
        "SELECT 1 FROM transactions t \
         JOIN wallets sw ON sw.id = t.sender_wallet_id \
         JOIN wallets rw ON rw.id = t.recipient_wallet_id \
         WHERE t.tx_id = $1 AND (sw.user_id = $2 OR rw.user_id = $2)",
    )
    .bind(&tx_id)
    .bind(user.user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "check reconciliation visibility"))?;

    if exists.is_none() {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            "transaction not found for this account",
        ));
    }

    let rows = sqlx_core::query::query(
        "SELECT id, event_type, from_state, to_state, actor_user, detail, created_at \
         FROM reconciliation_events WHERE tx_id = $1 \
         ORDER BY created_at ASC, id ASC",
    )
    .bind(&tx_id)
    .fetch_all(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "select reconciliation events"))?;

    let mut events = Vec::with_capacity(rows.len());
    for row in &rows {
        events.push(ReconciliationEvent {
            id: row
                .try_get("id")
                .map_err(|_| ApiError::internal("could not read a reconciliation event"))?,
            event_type: row
                .try_get("event_type")
                .map_err(|_| ApiError::internal("could not read a reconciliation event"))?,
            from_state: row
                .try_get("from_state")
                .map_err(|_| ApiError::internal("could not read a reconciliation event"))?,
            to_state: row
                .try_get("to_state")
                .map_err(|_| ApiError::internal("could not read a reconciliation event"))?,
            actor_user: row
                .try_get("actor_user")
                .map_err(|_| ApiError::internal("could not read a reconciliation event"))?,
            detail: row
                .try_get("detail")
                .map_err(|_| ApiError::internal("could not read a reconciliation event"))?,
            created_at: row
                .try_get("created_at")
                .map_err(|_| ApiError::internal("could not read a reconciliation event"))?,
        });
    }

    Ok(ok(ReconciliationResponse { tx_id, events }))
}

fn summary_from_row(row: &sqlx_postgres::PgRow) -> Result<TransactionSummary, ApiError> {
    let server_received_at: DateTime<Utc> = row
        .try_get("server_received_at")
        .map_err(|_| ApiError::internal("could not read a transaction"))?;
    Ok(TransactionSummary {
        tx_id: row
            .try_get("tx_id")
            .map_err(|_| ApiError::internal("could not read a transaction"))?,
        direction: row
            .try_get("direction")
            .map_err(|_| ApiError::internal("could not read a transaction"))?,
        amount_minor: row
            .try_get("amount_minor")
            .map_err(|_| ApiError::internal("could not read a transaction"))?,
        currency: row
            .try_get("currency")
            .map_err(|_| ApiError::internal("could not read a transaction"))?,
        status: row
            .try_get("state")
            .map_err(|_| ApiError::internal("could not read a transaction"))?,
        chain_status: row
            .try_get("outbox_status")
            .map_err(|_| ApiError::internal("could not read a transaction"))?,
        counterparty_wallet_id: row
            .try_get("counterparty_wallet_id")
            .map_err(|_| ApiError::internal("could not read a transaction"))?,
        created_at_device: row
            .try_get("created_at_device")
            .map_err(|_| ApiError::internal("could not read a transaction"))?,
        payment_expires_at: row
            .try_get("payment_expires_at")
            .map_err(|_| ApiError::internal("could not read a transaction"))?,
        server_received_at: server_received_at.to_rfc3339_opts(SecondsFormat::Secs, true),
        failure_code: row
            .try_get("failure_code")
            .map_err(|_| ApiError::internal("could not read a transaction"))?,
    })
}

fn parse_status(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let value = raw.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if !TRANSACTION_STATES.contains(&value) {
        return Err(ApiError::new(
            ErrorCode::PayloadMalformed,
            "unknown transaction status filter",
        )
        .with_details(serde_json::json!({ "field": "status" })));
    }
    Ok(Some(value.to_owned()))
}

fn parse_limit(raw: Option<i64>) -> Result<i64, ApiError> {
    let limit = raw.unwrap_or(20);
    if !(1..=100).contains(&limit) {
        return Err(ApiError::new(
            ErrorCode::PayloadMalformed,
            "limit must be between 1 and 100",
        )
        .with_details(serde_json::json!({ "field": "limit" })));
    }
    Ok(limit)
}

fn parse_cursor(raw: &str) -> Result<(DateTime<Utc>, String), ApiError> {
    let bytes = URL_SAFE_NO_PAD
        .decode(raw.trim())
        .or_else(|_| URL_SAFE.decode(raw.trim()))
        .or_else(|_| STANDARD.decode(raw.trim()))
        .map_err(|_| {
            ApiError::new(ErrorCode::PayloadMalformed, "cursor is not valid base64")
                .with_details(serde_json::json!({ "field": "cursor" }))
        })?;
    let text = String::from_utf8(bytes).map_err(|_| {
        ApiError::new(ErrorCode::PayloadMalformed, "cursor is not valid UTF-8")
            .with_details(serde_json::json!({ "field": "cursor" }))
    })?;
    let (micros, tx_id) = text.split_once('|').ok_or_else(|| {
        ApiError::new(ErrorCode::PayloadMalformed, "cursor is malformed")
            .with_details(serde_json::json!({ "field": "cursor" }))
    })?;
    let micros: i64 = micros.parse().map_err(|_| {
        ApiError::new(ErrorCode::PayloadMalformed, "cursor timestamp is malformed")
            .with_details(serde_json::json!({ "field": "cursor" }))
    })?;
    let time = DateTime::<Utc>::from_timestamp_micros(micros).ok_or_else(|| {
        ApiError::new(
            ErrorCode::PayloadMalformed,
            "cursor timestamp is out of range",
        )
        .with_details(serde_json::json!({ "field": "cursor" }))
    })?;
    if !is_tx_id(tx_id) {
        return Err(ApiError::new(
            ErrorCode::PayloadMalformed,
            "cursor transaction id is malformed",
        )
        .with_details(serde_json::json!({ "field": "cursor" })));
    }
    Ok((time, tx_id.to_owned()))
}

fn encode_cursor(time: DateTime<Utc>, tx_id: &str) -> String {
    URL_SAFE_NO_PAD.encode(format!("{}|{}", time.timestamp_micros(), tx_id))
}

fn is_tx_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}
