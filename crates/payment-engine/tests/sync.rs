use payment_engine::vectors::sample;
use payment_engine::{
    sha256, signing_bytes,
    sync::{evaluate_sync, SyncCheck, SyncOutcome},
    vectors, EngineError,
};

fn check<'a>(
    sample: &'a vectors::Sample,
    submitted_tx_id: &'a str,
    server_now: i64,
    last_counter: u64,
    consumed_minor: u64,
    prior_payload_hash: Option<[u8; 32]>,
) -> SyncCheck<'a> {
    SyncCheck {
        qr_bytes: &sample.qr,
        issuer_public: vectors::issuer_public(),
        sender_public: vectors::device_public(),
        submitted_tx_id,
        chain_context: "ofpay-devnet",
        server_now,
        last_counter,
        consumed_minor,
        prior_payload_hash,
        contest_window_secs: 300,
    }
}

#[test]
fn accepted_item_is_held_for_the_contest_window() {
    let sample = sample();
    let tx_id = payment_engine::tx_id(&sample.payment).unwrap();
    let outcome = evaluate_sync(&check(&sample, &tx_id, 1_700_000_000, 6, 0, None));
    assert_eq!(
        outcome,
        SyncOutcome::Accepted {
            tx_id,
            held_until: 1_700_000_300,
        }
    );
}

#[test]
fn identical_replay_returns_duplicate_and_different_payload_conflicts() {
    let sample = sample();
    let tx_id = payment_engine::tx_id(&sample.payment).unwrap();
    let payload_hash = sha256(&signing_bytes(&sample.payment).unwrap());

    assert_eq!(
        evaluate_sync(&check(
            &sample,
            &tx_id,
            sample.allowance.expires_at + 1,
            99,
            sample.allowance.max_amount_minor,
            Some(payload_hash)
        )),
        SyncOutcome::Duplicate {
            tx_id: tx_id.clone()
        }
    );

    assert_eq!(
        evaluate_sync(&check(
            &sample,
            &tx_id,
            1_700_000_000,
            6,
            0,
            Some([0xff; 32])
        )),
        SyncOutcome::Conflict(EngineError::DuplicateTxDifferentPayload)
    );
}

#[test]
fn duplicate_shortcut_still_requires_valid_signatures() {
    let sample = sample();
    let tx_id = payment_engine::tx_id(&sample.payment).unwrap();
    let payload_hash = sha256(&signing_bytes(&sample.payment).unwrap());
    let mut input = check(&sample, &tx_id, 1_700_000_000, 6, 0, Some(payload_hash));
    input.sender_public = vectors::issuer_public();
    assert_eq!(
        evaluate_sync(&input),
        SyncOutcome::Rejected(EngineError::SignatureInvalid)
    );
}

#[test]
fn conflicts_are_separate_from_terminal_rejections() {
    let sample = sample();
    let tx_id = payment_engine::tx_id(&sample.payment).unwrap();

    let replay = evaluate_sync(&check(
        &sample,
        &tx_id,
        1_700_000_000,
        sample.payment.counter,
        0,
        None,
    ));
    assert_eq!(replay, SyncOutcome::Conflict(EngineError::CounterReplay));

    let exhausted = evaluate_sync(&check(
        &sample,
        &tx_id,
        1_700_000_000,
        6,
        sample.allowance.max_amount_minor,
        None,
    ));
    assert_eq!(
        exhausted,
        SyncOutcome::Conflict(EngineError::AllowanceExhausted)
    );

    let expired = evaluate_sync(&check(
        &sample,
        &tx_id,
        sample.allowance.expires_at,
        6,
        0,
        None,
    ));
    assert_eq!(expired, SyncOutcome::Rejected(EngineError::Expired));
}

#[test]
fn bad_signatures_and_wrong_context_are_terminal() {
    let sample = sample();
    let tx_id = payment_engine::tx_id(&sample.payment).unwrap();
    let mut input = check(&sample, &tx_id, 1_700_000_000, 6, 0, None);
    input.issuer_public = vectors::device_public();
    assert_eq!(
        evaluate_sync(&input),
        SyncOutcome::Rejected(EngineError::SignatureInvalid)
    );

    let mut input = check(&sample, &tx_id, 1_700_000_000, 6, 0, None);
    input.chain_context = "another-network";
    assert_eq!(
        evaluate_sync(&input),
        SyncOutcome::Rejected(EngineError::PayloadMalformed)
    );
}

#[test]
fn wrong_submitted_tx_id_is_terminal() {
    let sample = sample();
    assert_eq!(
        evaluate_sync(&check(&sample, "wrong-id", 1_700_000_000, 6, 0, None)),
        SyncOutcome::Rejected(EngineError::TxIdMismatch)
    );
}
