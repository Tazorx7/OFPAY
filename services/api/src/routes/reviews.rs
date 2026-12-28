//! Review persistence and 2-of-3 decisions (`docs/API.md` §3.5).
//!
//! Sync freezes a conflicting claim as a review: the accepted transaction is the
//! `first` claim, the incoming payment is stored in `review_claims` as the
//! `other` claim. App admins cast one immutable vote each; the second matching
//! vote resolves the case in the same transaction. An admin who owns a wallet on
//! either side is recused. Once the first claim is `submitted`/`confirming`/
//! `confirmed` on the outbox it is chain-bound: no new review is opened against
//! it (the chain registration is final), and existing reviews on such a claim
//! can only `CONFIRM_FIRST`.
//!
//! Wallet settlement is still deferred: resolving a decision corrects
//! `offline_allowances.consumed_minor`, so the §4.8 release job later returns the
//! right unused reserve. No `reserved_minor` is moved here.

use std::collections::HashMap;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx_core::row::Row;
use uuid::Uuid;

use crate::admin::AppAdmin;
use crate::envelope::ok;
use crate::error::{ApiError, ErrorCode};
use crate::state::AppState;

use super::{json_body, query_params};

/// How many matching admin votes resolve a review (2 of 3 by default).
const DECISION_THRESHOLD: i64 = 2;

/// Outbox states that mean the first claim is already on its way to the chain.
const CHAIN_BOUND: [&str; 3] = ["submitted", "confirming", "confirmed"];

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct DecisionRequest {
    pub decision: String,
}

#[derive(Debug, Serialize)]
pub struct ReviewListResponse {
    pub reviews: Vec<ReviewView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    ConfirmFirst,
    AwardOther,
    RejectBoth,
}

impl Decision {
    fn parse(raw: &str) -> Result<Self, ApiError> {
        match raw.trim() {
            "CONFIRM_FIRST" => Ok(Self::ConfirmFirst),
            "AWARD_OTHER" => Ok(Self::AwardOther),
            "REJECT_BOTH" => Ok(Self::RejectBoth),
            _ => Err(ApiError::new(
                ErrorCode::PayloadMalformed,
                "decision must be CONFIRM_FIRST, AWARD_OTHER or REJECT_BOTH",
            )
            .with_details(json!({ "field": "decision" }))),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::ConfirmFirst => "CONFIRM_FIRST",
            Self::AwardOther => "AWARD_OTHER",
            Self::RejectBoth => "REJECT_BOTH",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ClaimView {
    pub tx_id: String,
    pub amount_minor: i64,
    pub sender_wallet_id: Uuid,
    pub recipient_wallet_id: Uuid,
    pub counter: i64,
    pub state: String,
}

#[derive(Debug, Serialize)]
pub struct VoteView {
    pub admin_user_id: Uuid,
    pub decision: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct ReviewView {
    pub review_id: Uuid,
    pub state: String,
    pub decision: Option<String>,
    pub reason: String,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub first: ClaimView,
    pub other: ClaimView,
    pub votes: Vec<VoteView>,
}

/// `GET /reviews` — open or resolved reviews, newest first.
pub async fn list(
    State(state): State<AppState>,
    _admin: AppAdmin,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(query) = query_params(query)?;
    let filter = match query.state.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(state @ ("open" | "resolved")) => Some(state),
        Some(_) => {
            return Err(ApiError::new(
                ErrorCode::PayloadMalformed,
                "state must be open or resolved",
            )
            .with_details(json!({ "field": "state" })));
        }
    };
    let limit = query.limit.unwrap_or(20);
    if !(1..=100).contains(&limit) {
        return Err(ApiError::new(
            ErrorCode::PayloadMalformed,
            "limit must be between 1 and 100",
        )
        .with_details(json!({ "field": "limit" })));
    }

    let rows = sqlx_core::query::query(
        "SELECT r.review_id \
         FROM reviews r \
         WHERE ($1::text IS NULL OR r.state = $1) \
         ORDER BY r.created_at DESC, r.review_id \
         LIMIT $2",
    )
    .bind(filter)
    .bind(limit)
    .fetch_all(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "list reviews"))?;

    let review_ids = rows
        .iter()
        .map(|row| {
            row.try_get::<Uuid, _>("review_id")
                .map_err(|_| ApiError::internal("could not read a review row"))
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    let reviews = load_reviews(&state, &review_ids).await?;
    Ok(ok(ReviewListResponse { reviews }))
}

/// `GET /reviews/{id}` — one review with both claims and every vote.
pub async fn detail(
    State(state): State<AppState>,
    _admin: AppAdmin,
    Path(raw_review_id): Path<String>,
) -> Result<Response, ApiError> {
    let review_id = parse_uuid(&raw_review_id, "review_id")?;
    let view = load_review(&state, review_id).await?.ok_or_else(|| {
        ApiError::new(ErrorCode::NotFound, "no such review")
            .with_details(json!({ "review_id": review_id }))
    })?;
    Ok(ok(view))
}

/// `POST /reviews/{id}/decisions` — cast one admin vote; two matching votes
/// execute the decision atomically.
pub async fn decide(
    State(state): State<AppState>,
    admin: AppAdmin,
    Path(raw_review_id): Path<String>,
    body: Result<Json<DecisionRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = json_body(body)?;
    let decision = Decision::parse(&request.decision)?;
    let review_id = parse_uuid(&raw_review_id, "review_id")?;

    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ApiError::from_db(error, "begin review decision"))?;

    let review = sqlx_core::query::query(
        "SELECT review_id, state, decision, reason, first_tx_id, other_tx_id \
         FROM reviews WHERE review_id = $1 FOR UPDATE",
    )
    .bind(review_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "read review"))?;

    let Some(review) = review else {
        return Err(ApiError::new(ErrorCode::NotFound, "no such review")
            .with_details(json!({ "review_id": review_id })));
    };
    let review_state: String = review
        .try_get("state")
        .map_err(|_| ApiError::internal("could not read the review"))?;
    let first_tx_id: String = review
        .try_get("first_tx_id")
        .map_err(|_| ApiError::internal("could not read the review"))?;
    let other_tx_id: String = review
        .try_get("other_tx_id")
        .map_err(|_| ApiError::internal("could not read the review"))?;

    if is_recused(&mut transaction, admin.user_id, &first_tx_id, review_id).await? {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "an admin who is party to either claim is recused",
        ));
    }

    if review_state == "resolved" {
        transaction
            .commit()
            .await
            .map_err(|error| ApiError::from_db(error, "commit review read"))?;
        let view = load_review(&state, review_id)
            .await?
            .ok_or_else(|| ApiError::internal("review vanished"))?;
        return Ok(ok(view));
    }

    ensure_enough_eligible_admins(&mut transaction, &first_tx_id, review_id).await?;

    let prior_vote = sqlx_core::query::query(
        "SELECT decision FROM review_votes WHERE review_id = $1 AND admin_user_id = $2",
    )
    .bind(review_id)
    .bind(admin.user_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "read prior vote"))?;

    if let Some(prior) = prior_vote {
        let prior: String = prior
            .try_get("decision")
            .map_err(|_| ApiError::internal("could not read the prior vote"))?;
        if prior != decision.as_str() {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "this admin already voted for a different decision",
            )
            .with_details(json!({ "decision": prior })));
        }
    } else {
        sqlx_core::query::query(
            "INSERT INTO review_votes (review_id, admin_user_id, decision) \
             VALUES ($1, $2, $3)",
        )
        .bind(review_id)
        .bind(admin.user_id)
        .bind(decision.as_str())
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "record review vote"))?;
    }

    let matches: i64 = sqlx_core::query::query(
        "SELECT count(*) AS n FROM review_votes WHERE review_id = $1 AND decision = $2",
    )
    .bind(review_id)
    .bind(decision.as_str())
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "count review votes"))?
    .try_get("n")
    .map_err(|_| ApiError::internal("could not count review votes"))?;

    if matches >= DECISION_THRESHOLD {
        execute_decision(
            &state,
            &mut transaction,
            review_id,
            decision,
            &first_tx_id,
            &other_tx_id,
            admin.user_id,
        )
        .await?;
    }

    transaction
        .commit()
        .await
        .map_err(|error| ApiError::from_db(error, "commit review decision"))?;

    let view = load_review(&state, review_id)
        .await?
        .ok_or_else(|| ApiError::internal("review vanished"))?;
    Ok(ok(view))
}

async fn load_review(state: &AppState, review_id: Uuid) -> Result<Option<ReviewView>, ApiError> {
    Ok(load_reviews(state, &[review_id]).await?.into_iter().next())
}

async fn load_reviews(state: &AppState, review_ids: &[Uuid]) -> Result<Vec<ReviewView>, ApiError> {
    if review_ids.is_empty() {
        return Ok(Vec::new());
    }

    let rows = sqlx_core::query::query(
        "SELECT r.review_id, r.state, r.decision, r.reason, r.created_at, r.resolved_at, \
                t.tx_id AS first_tx_id, t.amount_minor AS first_amount, \
                t.sender_wallet_id AS first_sender, t.recipient_wallet_id AS first_recipient, \
                t.counter AS first_counter, t.state AS first_state, \
                c.tx_id AS other_tx_id, c.amount_minor AS other_amount, \
                c.sender_wallet_id AS other_sender, c.recipient_wallet_id AS other_recipient, \
                c.counter AS other_counter, c.state AS other_state \
         FROM reviews r \
         JOIN transactions t ON t.tx_id = r.first_tx_id \
         JOIN review_claims c ON c.review_id = r.review_id \
         WHERE r.review_id = ANY($1) \
         ORDER BY r.created_at DESC, r.review_id",
    )
    .bind(review_ids)
    .fetch_all(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "read reviews"))?;

    if rows.is_empty() {
        return Ok(Vec::new());
    }

    // One query for every review's votes, then group by review in memory, so
    // listing N reviews stays at a constant number of queries.
    let vote_rows = sqlx_core::query::query(
        "SELECT review_id, admin_user_id, decision, created_at FROM review_votes \
         WHERE review_id = ANY($1) ORDER BY review_id, created_at, admin_user_id",
    )
    .bind(review_ids)
    .fetch_all(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "read review votes"))?;

    let mut votes_by_review: HashMap<Uuid, Vec<VoteView>> = HashMap::new();
    for vote in &vote_rows {
        let review_id: Uuid = vote
            .try_get("review_id")
            .map_err(|_| ApiError::internal("could not read a vote"))?;
        let view = VoteView {
            admin_user_id: vote
                .try_get("admin_user_id")
                .map_err(|_| ApiError::internal("could not read a vote"))?,
            decision: vote
                .try_get("decision")
                .map_err(|_| ApiError::internal("could not read a vote"))?,
            created_at: vote
                .try_get("created_at")
                .map_err(|_| ApiError::internal("could not read a vote"))?,
        };
        votes_by_review.entry(review_id).or_default().push(view);
    }

    let mut reviews = Vec::with_capacity(rows.len());
    for row in &rows {
        let review_id: Uuid = row
            .try_get("review_id")
            .map_err(|_| ApiError::internal("could not read the review"))?;
        let votes = votes_by_review.remove(&review_id).unwrap_or_default();
        reviews.push(ReviewView {
            review_id,
            state: row
                .try_get("state")
                .map_err(|_| ApiError::internal("could not read the review"))?,
            decision: row
                .try_get("decision")
                .map_err(|_| ApiError::internal("could not read the review"))?,
            reason: row
                .try_get("reason")
                .map_err(|_| ApiError::internal("could not read the review"))?,
            created_at: row
                .try_get("created_at")
                .map_err(|_| ApiError::internal("could not read the review"))?,
            resolved_at: row
                .try_get("resolved_at")
                .map_err(|_| ApiError::internal("could not read the review"))?,
            first: ClaimView {
                tx_id: row
                    .try_get("first_tx_id")
                    .map_err(|_| ApiError::internal("could not read the first claim"))?,
                amount_minor: row
                    .try_get("first_amount")
                    .map_err(|_| ApiError::internal("could not read the first claim"))?,
                sender_wallet_id: row
                    .try_get("first_sender")
                    .map_err(|_| ApiError::internal("could not read the first claim"))?,
                recipient_wallet_id: row
                    .try_get("first_recipient")
                    .map_err(|_| ApiError::internal("could not read the first claim"))?,
                counter: row
                    .try_get("first_counter")
                    .map_err(|_| ApiError::internal("could not read the first claim"))?,
                state: row
                    .try_get("first_state")
                    .map_err(|_| ApiError::internal("could not read the first claim"))?,
            },
            other: ClaimView {
                tx_id: row
                    .try_get("other_tx_id")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
                amount_minor: row
                    .try_get("other_amount")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
                sender_wallet_id: row
                    .try_get("other_sender")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
                recipient_wallet_id: row
                    .try_get("other_recipient")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
                counter: row
                    .try_get("other_counter")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
                state: row
                    .try_get("other_state")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
            },
            votes,
        });
    }
    Ok(reviews)
}

async fn is_recused(
    conn: &mut sqlx_postgres::PgConnection,
    admin_user_id: Uuid,
    first_tx_id: &str,
    review_id: Uuid,
) -> Result<bool, ApiError> {
    let row = sqlx_core::query::query(
        "SELECT 1 FROM wallets w WHERE w.user_id = $1 AND w.id IN ( \
             SELECT sender_wallet_id FROM transactions WHERE tx_id = $2 \
             UNION SELECT recipient_wallet_id FROM transactions WHERE tx_id = $2 \
             UNION SELECT sender_wallet_id FROM review_claims WHERE review_id = $3 \
             UNION SELECT recipient_wallet_id FROM review_claims WHERE review_id = $3)",
    )
    .bind(admin_user_id)
    .bind(first_tx_id)
    .bind(review_id)
    .fetch_optional(conn)
    .await
    .map_err(|error| ApiError::from_db(error, "check review recusal"))?;
    Ok(row.is_some())
}

async fn ensure_enough_eligible_admins(
    conn: &mut sqlx_postgres::PgConnection,
    first_tx_id: &str,
    review_id: Uuid,
) -> Result<(), ApiError> {
    let eligible: i64 = sqlx_core::query::query(
        "SELECT count(*) AS n FROM admins a WHERE a.status = 'active' AND NOT EXISTS ( \
             SELECT 1 FROM wallets w WHERE w.user_id = a.user_id AND w.id IN ( \
                 SELECT sender_wallet_id FROM transactions WHERE tx_id = $1 \
                 UNION SELECT recipient_wallet_id FROM transactions WHERE tx_id = $1 \
                 UNION SELECT sender_wallet_id FROM review_claims WHERE review_id = $2 \
                 UNION SELECT recipient_wallet_id FROM review_claims WHERE review_id = $2))",
    )
    .bind(first_tx_id)
    .bind(review_id)
    .fetch_one(conn)
    .await
    .map_err(|error| ApiError::from_db(error, "count eligible admins"))?
    .try_get("n")
    .map_err(|_| ApiError::internal("could not count eligible admins"))?;

    if eligible < DECISION_THRESHOLD {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "not enough eligible app admins to resolve this review",
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn execute_decision(
    state: &AppState,
    conn: &mut sqlx_postgres::PgConnection,
    review_id: Uuid,
    decision: Decision,
    first_tx_id: &str,
    other_tx_id: &str,
    admin_user_id: Uuid,
) -> Result<(), ApiError> {
    // Take every lock in the global order shared with sync and the chain
    // worker: devices → offline_allowances → transactions → blockchain_outbox
    // → review_claims. The immutable ids needed to find the rows are read
    // without a lock first.
    let ids = sqlx_core::query::query(
        "SELECT t.allowance_id AS first_allowance, t.sender_device_id AS first_device, \
                c.allowance_id AS other_allowance, c.sender_device_id AS other_device \
         FROM transactions t \
         JOIN review_claims c ON c.review_id = $2 \
         WHERE t.tx_id = $1",
    )
    .bind(first_tx_id)
    .bind(review_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|error| ApiError::from_db(error, "read claim lock ids"))?;
    let Some(ids) = ids else {
        return Err(ApiError::internal("the first or other claim vanished"));
    };
    let pre_first_allowance: Uuid = ids
        .try_get("first_allowance")
        .map_err(|_| ApiError::internal("could not read the first claim"))?;
    let first_device: Uuid = ids
        .try_get("first_device")
        .map_err(|_| ApiError::internal("could not read the first claim"))?;
    let pre_other_allowance: Uuid = ids
        .try_get("other_allowance")
        .map_err(|_| ApiError::internal("could not read the other claim"))?;
    let other_device: Uuid = ids
        .try_get("other_device")
        .map_err(|_| ApiError::internal("could not read the other claim"))?;

    let mut device_ids = [first_device, other_device];
    device_ids.sort();
    let mut locked_device: Option<Uuid> = None;
    for device_id in device_ids {
        if locked_device == Some(device_id) {
            continue;
        }
        locked_device = Some(device_id);
        sqlx_core::query::query("SELECT 1 FROM devices WHERE id = $1 FOR UPDATE")
            .bind(device_id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(|error| ApiError::from_db(error, "lock claim device"))?;
    }

    let mut allowance_ids = [pre_first_allowance, pre_other_allowance];
    allowance_ids.sort();
    let mut locked_allowance: Option<Uuid> = None;
    let mut other_allowance_expires_at: Option<i64> = None;
    let mut other_allowance_not_before: Option<i64> = None;
    for allowance_id in allowance_ids {
        if locked_allowance == Some(allowance_id) {
            continue;
        }
        locked_allowance = Some(allowance_id);
        let row = sqlx_core::query::query(
            "SELECT expires_at, not_before FROM offline_allowances \
             WHERE allowance_id = $1 FOR UPDATE",
        )
        .bind(allowance_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|error| ApiError::from_db(error, "lock claim allowance"))?;
        if allowance_id == pre_other_allowance {
            if let Some(row) = row {
                other_allowance_expires_at = Some(
                    row.try_get("expires_at")
                        .map_err(|_| ApiError::internal("could not read the other allowance"))?,
                );
                other_allowance_not_before = Some(
                    row.try_get("not_before")
                        .map_err(|_| ApiError::internal("could not read the other allowance"))?,
                );
            }
        }
    }

    let first = sqlx_core::query::query(
        "SELECT allowance_id, amount_minor, state AS tx_state \
         FROM transactions WHERE tx_id = $1 FOR UPDATE",
    )
    .bind(first_tx_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|error| ApiError::from_db(error, "lock first claim"))?;

    let Some(first) = first else {
        return Err(ApiError::internal("the first claim vanished"));
    };
    let first_allowance: Uuid = first
        .try_get("allowance_id")
        .map_err(|_| ApiError::internal("could not read the first claim"))?;
    let first_amount: i64 = first
        .try_get("amount_minor")
        .map_err(|_| ApiError::internal("could not read the first claim"))?;
    let first_state: String = first
        .try_get("tx_state")
        .map_err(|_| ApiError::internal("could not read the first claim"))?;

    // Lock the outbox row too: a concurrent chain worker must not submit
    // mid-decision, and a submission already in flight must not be reversed.
    let outbox = sqlx_core::query::query(
        "SELECT status, \
                (locked_at IS NOT NULL \
                 AND locked_at > now() - make_interval(secs => $2)) AS in_flight \
         FROM blockchain_outbox WHERE tx_id = $1 FOR UPDATE",
    )
    .bind(first_tx_id)
    .bind(crate::chain::LOCK_TIMEOUT_SECS as f64)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|error| ApiError::from_db(error, "lock first outbox row"))?;
    let outbox_status: Option<String> = match &outbox {
        Some(row) => Some(
            row.try_get("status")
                .map_err(|_| ApiError::internal("could not read the outbox row"))?,
        ),
        None => None,
    };
    let submission_in_flight: bool = match &outbox {
        Some(row) => row
            .try_get("in_flight")
            .map_err(|_| ApiError::internal("could not read the outbox row"))?,
        None => false,
    };
    let chain_bound = outbox_status
        .as_deref()
        .filter(|status| CHAIN_BOUND.contains(status));

    let other = sqlx_core::query::query(
        "SELECT allowance_id, amount_minor, batch_id, sender_wallet_id, \
                recipient_wallet_id, sender_device_id, sender_key_id, counter, \
                created_at_device, payment_expires_at, payload_hash \
         FROM review_claims WHERE review_id = $1 FOR UPDATE",
    )
    .bind(review_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|error| ApiError::from_db(error, "lock the other claim"))?;

    let Some(other) = other else {
        return Err(ApiError::internal("the other claim vanished"));
    };

    match decision {
        Decision::ConfirmFirst => {
            if first_state == "CONFLICT" || first_state == "REJECTED" {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "the first claim is already closed",
                )
                .with_details(json!({ "tx_id": first_tx_id, "state": first_state })));
            }
            sqlx_core::query::query(
                "UPDATE review_claims SET state = 'rejected' WHERE review_id = $1",
            )
            .bind(review_id)
            .execute(&mut *conn)
            .await
            .map_err(|error| ApiError::from_db(error, "reject the other claim"))?;
        }
        Decision::AwardOther => {
            if let Some(status) = chain_bound {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "the first claim has already been submitted to the chain",
                )
                .with_details(json!({ "chain_status": status })));
            }
            if submission_in_flight {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "the first claim is being submitted to the chain",
                )
                .with_details(json!({ "tx_id": first_tx_id })));
            }

            // Re-validate the awarded claim's time bounds under lock: a review
            // can sit open well past the payment's expiry.
            let server_now: i64 =
                sqlx_core::query::query("SELECT EXTRACT(EPOCH FROM now())::bigint AS server_now")
                    .fetch_one(&mut *conn)
                    .await
                    .map_err(|error| ApiError::from_db(error, "read server time"))?
                    .try_get("server_now")
                    .map_err(|_| ApiError::internal("could not read the server clock"))?;
            let payment_expires_at: i64 = other
                .try_get("payment_expires_at")
                .map_err(|_| ApiError::internal("could not read the other claim"))?;
            if server_now >= payment_expires_at
                || other_allowance_expires_at.is_some_and(|expires_at| server_now >= expires_at)
            {
                return Err(
                    ApiError::new(ErrorCode::Expired, "the awarded claim has expired")
                        .with_details(json!({ "tx_id": other_tx_id })),
                );
            }
            if other_allowance_not_before.is_some_and(|not_before| server_now < not_before) {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "the awarded claim's allowance is not valid yet",
                )
                .with_details(json!({ "tx_id": other_tx_id })));
            }

            // Only the review that moves the first claim out of a live state
            // returns its consumption; a second review sharing `first_tx_id`
            // must not credit the allowance again.
            if close_first_claim(conn, first_tx_id, "AWARDED_OTHER").await? {
                reverse_consumption(conn, first_allowance, first_amount, first_tx_id).await?;
                sqlx_core::query::query(
                    "UPDATE blockchain_outbox SET status = 'failed', decision = 'AWARD_OTHER', \
                     updated_at = now() WHERE tx_id = $1",
                )
                .bind(first_tx_id)
                .execute(&mut *conn)
                .await
                .map_err(|error| ApiError::from_db(error, "cancel the first outbox row"))?;
            }

            let other_allowance: Uuid = other
                .try_get("allowance_id")
                .map_err(|_| ApiError::internal("could not read the other claim"))?;
            let other_amount: i64 = other
                .try_get("amount_minor")
                .map_err(|_| ApiError::internal("could not read the other claim"))?;
            apply_consumption(conn, other_allowance, other_amount, other_tx_id).await?;

            let held_until: i64 = sqlx_core::query::query(
                "SELECT EXTRACT(EPOCH FROM now())::bigint + $1 AS held_until",
            )
            .bind(state.config.contest_window_secs)
            .fetch_one(&mut *conn)
            .await
            .map_err(|error| ApiError::from_db(error, "compute hold window"))?
            .try_get("held_until")
            .map_err(|_| ApiError::internal("could not compute the hold window"))?;

            sqlx_core::query::query(
                "INSERT INTO transactions \
                 (tx_id, payload_hash, batch_id, allowance_id, sender_wallet_id, \
                  recipient_wallet_id, sender_device_id, sender_key_id, amount_minor, \
                  currency, counter, created_at_device, payment_expires_at, state) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'GHS', $10, $11, $12, \
                         'BLOCKCHAIN_SUBMISSION')",
            )
            .bind(other_tx_id)
            .bind(
                other
                    .try_get::<Vec<u8>, _>("payload_hash")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
            )
            .bind(
                other
                    .try_get::<Uuid, _>("batch_id")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
            )
            .bind(other_allowance)
            .bind(
                other
                    .try_get::<Uuid, _>("sender_wallet_id")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
            )
            .bind(
                other
                    .try_get::<Uuid, _>("recipient_wallet_id")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
            )
            .bind(
                other
                    .try_get::<Uuid, _>("sender_device_id")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
            )
            .bind(
                other
                    .try_get::<Vec<u8>, _>("sender_key_id")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
            )
            .bind(other_amount)
            .bind(
                other
                    .try_get::<i64, _>("counter")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
            )
            .bind(
                other
                    .try_get::<i64, _>("created_at_device")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
            )
            .bind(
                other
                    .try_get::<i64, _>("payment_expires_at")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
            )
            .execute(&mut *conn)
            .await
            .map_err(map_award_insert)?;
            sqlx_core::query::query(
                "INSERT INTO blockchain_outbox (tx_id, status, held_until) \
                 VALUES ($1, 'held', $2)",
            )
            .bind(other_tx_id)
            .bind(held_until)
            .execute(&mut *conn)
            .await
            .map_err(|error| ApiError::from_db(error, "hold the awarded claim"))?;

            sqlx_core::query::query(
                "UPDATE review_claims SET state = 'accepted' WHERE review_id = $1",
            )
            .bind(review_id)
            .execute(&mut *conn)
            .await
            .map_err(|error| ApiError::from_db(error, "accept the other claim"))?;

            // The awarded claim may carry a higher counter than the device's
            // stored `last_counter` (the losing claim owned the previous one).
            sqlx_core::query::query(
                "UPDATE devices SET last_counter = GREATEST(last_counter, $2) WHERE id = $1",
            )
            .bind(other_device)
            .bind(
                other
                    .try_get::<i64, _>("counter")
                    .map_err(|_| ApiError::internal("could not read the other claim"))?,
            )
            .execute(&mut *conn)
            .await
            .map_err(|error| ApiError::from_db(error, "advance device counter"))?;

            append_event(
                conn,
                Some(other_tx_id),
                "review_claim_accepted",
                None,
                "BLOCKCHAIN_SUBMISSION",
                admin_user_id,
                json!({ "review_id": review_id, "decision": decision.as_str() }),
            )
            .await?;
        }
        Decision::RejectBoth => {
            if let Some(status) = chain_bound {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "the first claim has already been submitted to the chain",
                )
                .with_details(json!({ "chain_status": status })));
            }
            if submission_in_flight {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "the first claim is being submitted to the chain",
                )
                .with_details(json!({ "tx_id": first_tx_id })));
            }
            if close_first_claim(conn, first_tx_id, "REJECTED_BOTH").await? {
                reverse_consumption(conn, first_allowance, first_amount, first_tx_id).await?;
                sqlx_core::query::query(
                    "UPDATE blockchain_outbox SET status = 'failed', decision = 'REJECT_BOTH', \
                     updated_at = now() WHERE tx_id = $1",
                )
                .bind(first_tx_id)
                .execute(&mut *conn)
                .await
                .map_err(|error| ApiError::from_db(error, "cancel the first outbox row"))?;
            }

            sqlx_core::query::query(
                "UPDATE review_claims SET state = 'rejected' WHERE review_id = $1",
            )
            .bind(review_id)
            .execute(&mut *conn)
            .await
            .map_err(|error| ApiError::from_db(error, "reject the other claim"))?;

            append_event(
                conn,
                None,
                "review_claim_rejected",
                None,
                "REJECTED",
                admin_user_id,
                json!({ "review_id": review_id, "tx_id": other_tx_id }),
            )
            .await?;
        }
    }

    append_event(
        conn,
        Some(first_tx_id),
        "review_decision",
        Some(&first_state),
        if decision == Decision::ConfirmFirst {
            "BLOCKCHAIN_SUBMISSION"
        } else {
            "CONFLICT"
        },
        admin_user_id,
        json!({ "review_id": review_id, "decision": decision.as_str() }),
    )
    .await?;

    sqlx_core::query::query(
        "UPDATE reviews SET state = 'resolved', decision = $2, resolved_at = now() \
         WHERE review_id = $1",
    )
    .bind(review_id)
    .bind(decision.as_str())
    .execute(&mut *conn)
    .await
    .map_err(|error| ApiError::from_db(error, "resolve the review"))?;

    Ok(())
}

/// Moves the first claim out of the live states before a decision inserts the
/// awarded claim (the partial unique indexes only cover live claims). Returns
/// `false` when another review already closed the same `first_tx_id`, which
/// must not reverse its consumption again.
async fn close_first_claim(
    conn: &mut sqlx_postgres::PgConnection,
    first_tx_id: &str,
    failure_code: &'static str,
) -> Result<bool, ApiError> {
    let updated = sqlx_core::query::query(
        "UPDATE transactions SET state = 'CONFLICT', failure_code = $2 \
         WHERE tx_id = $1 \
           AND state IN ('BLOCKCHAIN_SUBMISSION', 'REVIEW_REQUIRED')",
    )
    .bind(first_tx_id)
    .bind(failure_code)
    .execute(&mut *conn)
    .await
    .map_err(|error| ApiError::from_db(error, "close the first claim"))?;
    Ok(updated.rows_affected() == 1)
}

/// Returns the claim's amount to the allowance's unused cap. The reserve itself
/// is returned later by the §4.8 job, which recomputes from `consumed_minor`.
async fn reverse_consumption(
    conn: &mut sqlx_postgres::PgConnection,
    allowance_id: Uuid,
    amount: i64,
    tx_id: &str,
) -> Result<(), ApiError> {
    let updated = sqlx_core::query::query(
        "UPDATE offline_allowances \
         SET consumed_minor = consumed_minor - $2, \
             status = CASE WHEN status = 'exhausted' \
                                AND consumed_minor - $2 < max_amount_minor \
                           THEN 'active' ELSE status END \
         WHERE allowance_id = $1 AND consumed_minor >= $2 \
           AND status IN ('active', 'exhausted')",
    )
    .bind(allowance_id)
    .bind(amount)
    .execute(&mut *conn)
    .await
    .map_err(|error| ApiError::from_db(error, "reverse claim consumption"))?;

    if updated.rows_affected() != 1 {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "the first claim's allowance is already closed",
        )
        .with_details(json!({ "tx_id": tx_id })));
    }
    Ok(())
}

/// Charges the awarded claim to its allowance.
async fn apply_consumption(
    conn: &mut sqlx_postgres::PgConnection,
    allowance_id: Uuid,
    amount: i64,
    tx_id: &str,
) -> Result<(), ApiError> {
    let updated = sqlx_core::query::query(
        "UPDATE offline_allowances \
         SET consumed_minor = consumed_minor + $2, \
             status = CASE WHEN consumed_minor + $2 >= max_amount_minor \
                           THEN 'exhausted' ELSE status END \
         WHERE allowance_id = $1 AND status IN ('active', 'exhausted') \
           AND consumed_minor + $2 <= max_amount_minor",
    )
    .bind(allowance_id)
    .bind(amount)
    .execute(&mut *conn)
    .await
    .map_err(|error| ApiError::from_db(error, "apply awarded consumption"))?;

    if updated.rows_affected() != 1 {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "the other claim no longer fits its allowance",
        )
        .with_details(json!({ "tx_id": tx_id })));
    }
    Ok(())
}

async fn append_event(
    conn: &mut sqlx_postgres::PgConnection,
    tx_id: Option<&str>,
    event_type: &'static str,
    from_state: Option<&str>,
    to_state: &'static str,
    actor_user: Uuid,
    detail: serde_json::Value,
) -> Result<(), ApiError> {
    sqlx_core::query::query(
        "INSERT INTO reconciliation_events \
         (id, tx_id, event_type, from_state, to_state, actor_user, detail) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(Uuid::new_v4())
    .bind(tx_id)
    .bind(event_type)
    .bind(from_state)
    .bind(to_state)
    .bind(actor_user)
    .bind(detail)
    .execute(&mut *conn)
    .await
    .map_err(|error| ApiError::from_db(error, "append reconciliation event"))?;
    Ok(())
}

fn map_award_insert(error: sqlx_core::Error) -> ApiError {
    if let sqlx_core::Error::Database(ref db) = error {
        if matches!(
            db.constraint(),
            Some(
                "transactions_pkey"
                    | "transactions_payload_hash_key"
                    | "transactions_device_counter_unique"
                    | "transactions_allowance_counter_unique"
            )
        ) {
            return ApiError::new(
                ErrorCode::Conflict,
                "the awarded claim collides with an existing transaction",
            );
        }
    }
    ApiError::from_db(error, "insert the awarded claim")
}

fn parse_uuid(raw: &str, field: &'static str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw.trim()).map_err(|_| {
        ApiError::new(
            ErrorCode::PayloadMalformed,
            format!("{field} must be a UUID"),
        )
        .with_details(json!({ "field": field }))
    })
}
