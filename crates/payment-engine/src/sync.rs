//! Server-side admission decision for POST /transactions/sync items.
//! Pure logic only: the Axum service owns auth, DB transactions and the outbox.

use crate::*;

/// Per-item result. `Rejected` maps to 422, `Conflict` to 409, `Duplicate` to
/// 200 with the stored status, and `Accepted` to BLOCKCHAIN_SUBMISSION(held).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOutcome {
    Accepted { tx_id: String, held_until: i64 },
    Duplicate { tx_id: String },
    Rejected(EngineError),
    Conflict(EngineError),
}

/// Inputs the backend derives from the request and Postgres before calling the engine.
pub struct SyncCheck<'a> {
    pub qr_bytes: &'a [u8],
    pub issuer_public: [u8; 32],
    pub sender_public: [u8; 32],
    pub submitted_tx_id: &'a str,
    pub chain_context: &'a str,
    pub server_now: i64,
    pub last_counter: u64,
    pub consumed_minor: u64,
    /// SHA-256 of the canonical payment bytes of an existing row with this tx_id.
    pub prior_payload_hash: Option<[u8; 32]>,
    pub contest_window_secs: i64,
}

fn classify(err: EngineError) -> SyncOutcome {
    match err {
        EngineError::CounterReplay | EngineError::AllowanceExhausted => SyncOutcome::Conflict(err),
        _ => SyncOutcome::Rejected(err),
    }
}

/// Decide whether one sync item may enter the held chain outbox.
pub fn evaluate_sync(input: &SyncCheck<'_>) -> SyncOutcome {
    let qr = match decode_qr(input.qr_bytes) {
        Ok(qr) => qr,
        Err(err) => return SyncOutcome::Rejected(err),
    };
    let tx_id = match tx_id(&qr.payment) {
        Ok(tx_id) => tx_id,
        Err(err) => return SyncOutcome::Rejected(err),
    };
    if let Err(err) = check_tx_id(&qr.payment, input.submitted_tx_id) {
        return SyncOutcome::Rejected(err);
    }

    let canonical = match signing_bytes(&qr.payment) {
        Ok(bytes) => bytes,
        Err(err) => return SyncOutcome::Rejected(err),
    };
    let payload_hash = sha256(&canonical);

    // Authenticate before revealing any stored status. `0` disables the advisory
    // local-clock expiry check here; validate_payment below is the authority.
    if let Err(err) = verify_qr(
        &qr,
        &input.issuer_public,
        &input.sender_public,
        0,
        input.chain_context,
    ) {
        return classify(err);
    }

    if let Some(prior) = input.prior_payload_hash {
        return if prior == payload_hash {
            // Replays return the stored status even if the payment has since expired.
            SyncOutcome::Duplicate { tx_id }
        } else {
            SyncOutcome::Conflict(EngineError::DuplicateTxDifferentPayload)
        };
    }

    if let Err(err) = validate_payment(
        &qr.payment,
        &qr.allowance,
        input.server_now,
        input.last_counter,
        input.consumed_minor,
    ) {
        return classify(err);
    }

    SyncOutcome::Accepted {
        tx_id,
        held_until: input.server_now.saturating_add(input.contest_window_secs),
    }
}
