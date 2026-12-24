//! ABI hardening and contract tests: input bounds, malformed input handling,
//! response envelope shape, and a golden map of engine error codes.

use payment_engine as engine;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;

fn take(ptr: *mut c_char) -> serde_json::Value {
    assert!(!ptr.is_null());
    let s = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_string();
    unsafe { payment_engine_ffi::ofpay_string_free(ptr) };
    serde_json::from_str(&s).unwrap()
}

fn call(f: extern "C" fn(*const c_char) -> *mut c_char, input: &str) -> serde_json::Value {
    let c = CString::new(input).unwrap();
    take(f(c.as_ptr()))
}

fn call_bytes(f: extern "C" fn(*const c_char) -> *mut c_char, input: Vec<u8>) -> serde_json::Value {
    let c = CString::new(input).unwrap();
    take(f(c.as_ptr()))
}

fn vectors() -> serde_json::Value {
    let raw = std::fs::read_to_string("../../tests/vectors/v1/vectors.json").unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn string_keys(value: &serde_json::Value) -> Vec<String> {
    let mut k: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
    k.sort();
    k
}

#[test]
fn oversized_input_is_rejected_before_parsing() {
    let huge = "a".repeat(70 * 1024);
    for f in [
        payment_engine_ffi::ofpay_verify_qr as extern "C" fn(*const c_char) -> *mut c_char,
        payment_engine_ffi::ofpay_decode_qr,
        payment_engine_ffi::ofpay_tx_id_from_payment_cbor_hex,
    ] {
        let out = call(f, &huge);
        assert_eq!(out["ok"], false);
        assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");
        let msg = out["error"]["message"].as_str().unwrap();
        assert!(msg.contains("exceeds"), "message was: {msg}");
    }
}

#[test]
fn non_utf8_input_is_rejected() {
    let out = call_bytes(payment_engine_ffi::ofpay_verify_qr, vec![0xff, 0xfe, 0x80]);
    assert_eq!(out["ok"], false);
    assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");
}

#[test]
fn empty_input_is_rejected() {
    for f in [
        payment_engine_ffi::ofpay_verify_qr as extern "C" fn(*const c_char) -> *mut c_char,
        payment_engine_ffi::ofpay_decode_qr,
        payment_engine_ffi::ofpay_tx_id_from_payment_cbor_hex,
    ] {
        let out = call(f, "");
        assert_eq!(out["ok"], false);
        assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");
    }
}

#[test]
fn invalid_or_wrong_length_hex_is_rejected() {
    let not_hex = call(payment_engine_ffi::ofpay_decode_qr, "zz");
    assert_eq!(not_hex["error"]["code"], "PAYLOAD_MALFORMED");

    // Valid hex, but a 31-byte public key where 32 bytes are required.
    let short_key = serde_json::json!({
        "qr_hex": "00",
        "issuer_public_hex": "aa".repeat(31),
        "device_public_hex": "bb".repeat(32),
        "server_now": 0,
        "expected_chain_context": "ofpay-devnet",
    });
    let out = call(payment_engine_ffi::ofpay_verify_qr, &short_key.to_string());
    assert_eq!(out["ok"], false);
    assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");
    assert!(out["error"]["message"]
        .as_str()
        .unwrap()
        .contains("32-byte"));
}

#[test]
fn error_envelope_shape_is_stable() {
    let out = call(payment_engine_ffi::ofpay_verify_qr, "not json");
    assert_eq!(string_keys(&out), vec!["error", "ok"]);
    assert_eq!(out["ok"], false);
    assert_eq!(string_keys(&out["error"]), vec!["code", "message"]);

    let code = out["error"]["code"].as_str().unwrap();
    assert_eq!(code, "PAYLOAD_MALFORMED");
    assert!(!out["error"]["message"].as_str().unwrap().is_empty());
    assert!(
        code.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'),
        "error code is not UPPER_SNAKE: {code}"
    );
}

#[test]
fn success_envelope_has_data_and_no_error() {
    let v = vectors();
    let out = call(
        payment_engine_ffi::ofpay_decode_qr,
        v["payment_qr"]["hex"].as_str().unwrap(),
    );
    assert_eq!(string_keys(&out), vec!["data", "ok"]);
    assert_eq!(out["ok"], true);
    assert!(out["data"].is_object());
}

#[test]
fn cbor_tx_id_entrypoint_matches_vector() {
    let v = vectors();
    let qr = hex::decode(v["payment_qr"]["hex"].as_str().unwrap()).unwrap();
    let payload = engine::decode_qr(&qr).unwrap();

    let mut raw = Vec::new();
    ciborium::ser::into_writer(&payload.payment, &mut raw).unwrap();

    let out = call(
        payment_engine_ffi::ofpay_tx_id_from_payment_cbor_hex,
        &hex::encode(raw),
    );
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(out["data"]["tx_id"], v["payment"]["tx_id"]);
}

#[test]
fn trailing_bytes_after_outer_qr_or_payment_cbor_are_rejected() {
    let v = vectors();

    let mut payment_qr = hex::decode(v["payment_qr"]["hex"].as_str().unwrap()).unwrap();
    payment_qr.push(0x00);
    let out = call(
        payment_engine_ffi::ofpay_decode_qr,
        &hex::encode(&payment_qr),
    );
    assert_eq!(out["ok"], false, "{out}");
    assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");

    let sample = engine::vectors::sample_without_qr();
    let wallet_qr =
        engine::encode_wallet_id_qr(&sample.wallet_id, &sample.wallet_id_signature).unwrap();
    let mut trailing_wallet_qr = wallet_qr.clone();
    trailing_wallet_qr.push(0x00);
    let out = call(
        payment_engine_ffi::ofpay_decode_wallet_id_qr,
        &hex::encode(&trailing_wallet_qr),
    );
    assert_eq!(out["ok"], false, "{out}");
    assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");

    let qr = engine::decode_qr(&payment_qr[..payment_qr.len() - 1]).unwrap();
    let mut raw = Vec::new();
    ciborium::ser::into_writer(&qr.payment, &mut raw).unwrap();
    raw.push(0x00);
    let out = call(
        payment_engine_ffi::ofpay_tx_id_from_payment_cbor_hex,
        &hex::encode(&raw),
    );
    assert_eq!(out["ok"], false, "{out}");
    assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");
}

#[test]
fn short_nonces_are_rejected_by_signing_bytes_entrypoints() {
    let sample = engine::vectors::sample_without_qr();

    let allowance = serde_json::json!({
        "schema_version": sample.allowance.schema_version,
        "issuer_key_id": hex::encode(&sample.allowance.issuer_key_id),
        "allowance_id": hex::encode(&sample.allowance.allowance_id),
        "nonce": "b2".repeat(16),
        "wallet_id": hex::encode(&sample.allowance.wallet_id),
        "device_id": hex::encode(&sample.allowance.device_id),
        "key_id": hex::encode(&sample.allowance.key_id),
        "max_amount_minor": sample.allowance.max_amount_minor,
        "currency": sample.allowance.currency,
        "not_before": sample.allowance.not_before,
        "expires_at": sample.allowance.expires_at,
        "mode": "multi_spend",
    });
    let out = call(
        payment_engine_ffi::ofpay_allowance_signing_bytes,
        &allowance.to_string(),
    );
    assert_eq!(out["ok"], false, "{out}");
    assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");
    assert!(out["error"]["message"]
        .as_str()
        .unwrap()
        .contains("nonce must be 32 bytes"));

    let payment = serde_json::json!({
        "schema_version": sample.payment.schema_version,
        "allowance_id": hex::encode(&sample.payment.allowance_id),
        "allowance_nonce": "b2".repeat(16),
        "allowance_hash": hex::encode(&sample.payment.allowance_hash),
        "sender_wallet_id": hex::encode(&sample.payment.sender_wallet_id),
        "sender_device_id": hex::encode(&sample.payment.sender_device_id),
        "sender_key_id": hex::encode(&sample.payment.sender_key_id),
        "recipient_wallet_id": hex::encode(&sample.payment.recipient_wallet_id),
        "amount_minor": sample.payment.amount_minor,
        "currency": sample.payment.currency,
        "counter": sample.payment.counter,
        "created_at_device": sample.payment.created_at_device,
        "expires_at": sample.payment.expires_at,
        "chain_context": sample.payment.chain_context,
    });
    let out = call(
        payment_engine_ffi::ofpay_payment_signing_bytes,
        &payment.to_string(),
    );
    assert_eq!(out["ok"], false, "{out}");
    assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");
    assert!(out["error"]["message"]
        .as_str()
        .unwrap()
        .contains("allowance_nonce must be 32 bytes"));
}

#[test]
fn engine_error_api_codes_are_stable_and_unique() {
    let expected: &[(engine::EngineError, &str)] = &[
        (engine::EngineError::PayloadMalformed, "PAYLOAD_MALFORMED"),
        (engine::EngineError::SchemaUnsupported, "SCHEMA_UNSUPPORTED"),
        (engine::EngineError::SignatureInvalid, "SIGNATURE_INVALID"),
        (engine::EngineError::TxIdMismatch, "TX_ID_MISMATCH"),
        (engine::EngineError::AmountInvalid, "AMOUNT_INVALID"),
        (engine::EngineError::AllowanceMismatch, "ALLOWANCE_MISMATCH"),
        (engine::EngineError::RecipientUnknown, "RECIPIENT_UNKNOWN"),
        (engine::EngineError::Expired, "EXPIRED"),
        (
            engine::EngineError::DuplicateTxDifferentPayload,
            "DUPLICATE_TX_DIFFERENT_PAYLOAD",
        ),
        (engine::EngineError::CounterReplay, "COUNTER_REPLAY"),
        (
            engine::EngineError::AllowanceExhausted,
            "ALLOWANCE_EXHAUSTED",
        ),
        (
            engine::EngineError::IdempotencyConflict,
            "IDEMPOTENCY_CONFLICT",
        ),
        (engine::EngineError::DuplicateTx, "DUPLICATE_TX"),
    ];

    let mut seen = std::collections::HashSet::new();
    for (error, code) in expected {
        assert_eq!(error.api_code(), *code);
        assert!(seen.insert(*code), "duplicate API code: {code}");
    }
}
