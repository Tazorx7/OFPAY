//! Transaction sync (`docs/API.md` §3.3).
//!
//! Each item carries the engine's full `OFPAY1` QR in base64. The service only
//! derives the state the engine's pure admission check needs (issuer/device
//! keys, allowance consumption, last counter, prior payload hash), then lets
//! `payment_engine::sync::evaluate_sync` make the decision. Every admitted item
//! commits in its own DB transaction with an outbox row held for the contest
//! window. Conflicts are frozen as reviews (`reviews` + `review_claims`) so app
//! admins can resolve them; the chain worker is a later slice.

use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::response::Response;
use axum::Json;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine as _;
use payment_engine::{EngineError, QrPayload};
use serde::{Deserialize, Serialize};
use sqlx_core::row::Row;
use uuid::{Uuid, Version};

use crate::auth::AuthenticatedUser;
use crate::envelope::ok;
use crate::error::{ApiError, ErrorCode};
use crate::state::AppState;

use super::json_body;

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
pub async fn sync(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    body: Result<Json<SyncRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = json_body(body)?;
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

    let mut results = Vec::with_capacity(request.items.len());
    for item in request.items {
        results.push(process_item(&state, &user, batch_id, item).await);
    }

    Ok(ok(SyncResponse {
        batch_id,
        items: results,
    }))
}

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

    let first_tx_id: Option<String> = sqlx_core::query::query(
        "SELECT tx_id FROM transactions \
         WHERE state NOT IN ('CONFLICT', 'REJECTED') \
           AND ((sender_device_id = $1 AND counter = $2) OR (allowance_id = $3 AND counter = $2)) \
         ORDER BY server_received_at, tx_id LIMIT 1",
    )
    .bind(sender_device_id)
    .bind(counter)
    .bind(allowance_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|error| {
        ItemFailure::Internal(ApiError::from_db(error, "select conflicting transaction"))
    })?
    .map(|row| row.try_get("tx_id"))
    .transpose()
    .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the prior claim")))?;

    // Cumulative exhaustion may not share a counter with any single claim;
    // attribute the review to the latest accepted spend on the allowance.
    let first_tx_id = match first_tx_id {
        Some(tx_id) => Some(tx_id),
        None => sqlx_core::query::query(
            "SELECT tx_id FROM transactions \
             WHERE allowance_id = $1 AND state NOT IN ('CONFLICT', 'REJECTED') \
             ORDER BY server_received_at DESC, tx_id LIMIT 1",
        )
        .bind(allowance_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|error| {
            ItemFailure::Internal(ApiError::from_db(error, "select prior allowance claim"))
        })?
        .map(|row| row.try_get("tx_id"))
        .transpose()
        .map_err(|_| ItemFailure::Internal(ApiError::internal("could not read the prior claim")))?,
    };

    let Some(first_tx_id) = first_tx_id else {
        return Ok(ReviewOutcome::None);
    };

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
