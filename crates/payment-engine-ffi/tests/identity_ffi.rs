//! Tests for the device-identity and wallet-card additions to the C ABI
//! (`ofpay_key_id`, `ofpay_challenge_signing_bytes`,
//! `ofpay_wallet_id_signing_bytes`, `ofpay_encode_wallet_id_qr`,
//! `ofpay_decode_wallet_id_qr`). They prove Dart can enrol a device and publish
//! a wallet card without ever building canonical CBOR or hashing.

use payment_engine as engine;
use serde_json::json;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;

fn call(f: extern "C" fn(*const c_char) -> *mut c_char, input: &str) -> serde_json::Value {
    let c = CString::new(input).unwrap();
    let ptr = f(c.as_ptr());
    assert!(!ptr.is_null());
    let s = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_string();
    unsafe { payment_engine_ffi::ofpay_string_free(ptr) };
    serde_json::from_str(&s).unwrap()
}

fn call_null(f: extern "C" fn(*const c_char) -> *mut c_char) -> serde_json::Value {
    let ptr = f(std::ptr::null());
    assert!(!ptr.is_null());
    let s = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_string();
    unsafe { payment_engine_ffi::ofpay_string_free(ptr) };
    serde_json::from_str(&s).unwrap()
}

fn vectors() -> serde_json::Value {
    let raw = std::fs::read_to_string("../../tests/vectors/v1/vectors.json").unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn wallet_input(w: &engine::WalletIdQr) -> serde_json::Value {
    json!({
        "schema_version": w.schema_version,
        "wallet_id": hex::encode(&w.wallet_id),
        "device_id": hex::encode(&w.device_id),
        "key_id": hex::encode(&w.key_id),
        "expires_at": w.expires_at,
    })
}

#[test]
fn key_id_matches_engine() {
    let public = engine::vectors::device_public();
    let out = call(
        payment_engine_ffi::ofpay_key_id,
        &json!({ "public_key": hex::encode(public) }).to_string(),
    );
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(
        out["data"]["key_id_hex"],
        hex::encode(engine::key_id(&public))
    );
    // The API stores the 8-byte key id as 16 hex chars.
    assert_eq!(out["data"]["key_id_hex"].as_str().unwrap().len(), 16);
}

#[test]
fn challenge_signing_bytes_match_committed_vector() {
    let v = vectors();
    let s = engine::vectors::sample_without_qr();
    let input = json!({
        "schema_version": s.challenge.schema_version,
        "user_id": hex::encode(&s.challenge.user_id),
        "device_id": hex::encode(&s.challenge.device_id),
        "public_key": hex::encode(&s.challenge.public_key),
        "challenge": hex::encode(&s.challenge.challenge),
    });
    let out = call(
        payment_engine_ffi::ofpay_challenge_signing_bytes,
        &input.to_string(),
    );
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(
        out["data"]["signing_bytes_hex"],
        v["challenge"]["canonical_hex"]
    );
}

#[test]
fn wallet_id_signing_bytes_match_committed_vector() {
    let v = vectors();
    let s = engine::vectors::sample_without_qr();
    let out = call(
        payment_engine_ffi::ofpay_wallet_id_signing_bytes,
        &wallet_input(&s.wallet_id).to_string(),
    );
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(
        out["data"]["signing_bytes_hex"],
        v["wallet_id"]["canonical_hex"]
    );
}

#[test]
fn wallet_id_qr_round_trips_and_verifies() {
    let s = engine::vectors::sample_without_qr();
    let mut input = wallet_input(&s.wallet_id);
    input["signature_hex"] = json!(hex::encode(s.wallet_id_signature));

    let encoded = call(
        payment_engine_ffi::ofpay_encode_wallet_id_qr,
        &input.to_string(),
    );
    assert_eq!(encoded["ok"], true, "{encoded}");
    let qr_hex = encoded["data"]["qr_hex"].as_str().unwrap().to_string();

    // The emitted bytes are a valid wallet card the engine can verify.
    let bytes = hex::decode(&qr_hex).unwrap();
    assert!(bytes.starts_with(engine::WALLET_QR_HEADER));
    let payload = engine::decode_wallet_id_qr(&bytes).unwrap();
    assert_eq!(payload.wallet, s.wallet_id);
    let recipient_public = engine::public_key_from_seed(&engine::vectors::RECIPIENT_SEED);
    engine::verify_wallet_id_qr(&payload, &recipient_public, 1_700_000_000).unwrap();

    // The FFI decode returns the same card fields.
    let decoded = call(payment_engine_ffi::ofpay_decode_wallet_id_qr, &qr_hex);
    assert_eq!(decoded["ok"], true, "{decoded}");
    assert_eq!(
        decoded["data"]["wallet_id_hex"],
        hex::encode(&s.wallet_id.wallet_id)
    );
    assert_eq!(
        decoded["data"]["device_id_hex"],
        hex::encode(&s.wallet_id.device_id)
    );
    assert_eq!(
        decoded["data"]["key_id_hex"],
        hex::encode(&s.wallet_id.key_id)
    );
    assert_eq!(decoded["data"]["expires_at"], s.wallet_id.expires_at);
}

#[test]
fn wallet_id_card_verifies_and_rejects_a_wrong_key() {
    let s = engine::vectors::sample_without_qr();
    let recipient_public = engine::public_key_from_seed(&engine::vectors::RECIPIENT_SEED);
    let mut input = wallet_input(&s.wallet_id);
    input["signature_hex"] = json!(hex::encode(s.wallet_id_signature));
    let encoded = call(
        payment_engine_ffi::ofpay_encode_wallet_id_qr,
        &input.to_string(),
    );
    assert_eq!(encoded["ok"], true, "{encoded}");
    let qr_hex = encoded["data"]["qr_hex"].as_str().unwrap().to_string();

    // The matching recipient key verifies and echoes the card fields.
    let out = call(
        payment_engine_ffi::ofpay_verify_wallet_id_qr,
        &json!({
            "qr_hex": &qr_hex,
            "public_key_hex": hex::encode(recipient_public),
            "server_now": 1_700_000_000i64,
        })
        .to_string(),
    );
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(out["data"]["valid"], true);
    assert_eq!(out["data"]["key_id_hex"], hex::encode(&s.wallet_id.key_id));
    assert_eq!(
        out["data"]["wallet_id_hex"],
        hex::encode(&s.wallet_id.wallet_id)
    );

    // A different device key fails verification with an engine error code.
    let wrong = engine::vectors::device_public();
    let out = call(
        payment_engine_ffi::ofpay_verify_wallet_id_qr,
        &json!({
            "qr_hex": &qr_hex,
            "public_key_hex": hex::encode(wrong),
            "server_now": 1_700_000_000i64,
        })
        .to_string(),
    );
    assert_eq!(out["ok"], false, "{out}");
    assert_eq!(out["error"]["code"], "SIGNATURE_INVALID");

    // At or after expires_at the card is rejected as expired.
    let expired = call(
        payment_engine_ffi::ofpay_verify_wallet_id_qr,
        &json!({
            "qr_hex": &qr_hex,
            "public_key_hex": hex::encode(recipient_public),
            "server_now": s.wallet_id.expires_at,
        })
        .to_string(),
    );
    assert_eq!(expired["ok"], false, "{expired}");
    assert_eq!(expired["error"]["code"], "EXPIRED");
}

#[test]
fn identity_entrypoints_reject_bad_input() {
    for out in [
        call_null(payment_engine_ffi::ofpay_key_id),
        call_null(payment_engine_ffi::ofpay_challenge_signing_bytes),
        call_null(payment_engine_ffi::ofpay_wallet_id_signing_bytes),
        call_null(payment_engine_ffi::ofpay_encode_wallet_id_qr),
        call_null(payment_engine_ffi::ofpay_decode_wallet_id_qr),
        call_null(payment_engine_ffi::ofpay_verify_wallet_id_qr),
    ] {
        assert_eq!(out["ok"], false);
        assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");
    }

    let s = engine::vectors::sample_without_qr();

    // Challenge fields are length-checked: a 1-byte user id is rejected.
    let mut challenge = json!({
        "user_id": hex::encode(&s.challenge.user_id),
        "device_id": hex::encode(&s.challenge.device_id),
        "public_key": hex::encode(&s.challenge.public_key),
        "challenge": hex::encode(&s.challenge.challenge),
    });
    challenge["user_id"] = json!("00");
    let out = call(
        payment_engine_ffi::ofpay_challenge_signing_bytes,
        &challenge.to_string(),
    );
    assert_eq!(out["ok"], false);
    assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");

    // key_id must be 8 bytes.
    let mut wallet = wallet_input(&s.wallet_id);
    wallet["key_id"] = json!("00");
    let out = call(
        payment_engine_ffi::ofpay_wallet_id_signing_bytes,
        &wallet.to_string(),
    );
    assert_eq!(out["ok"], false);
    assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");
}

#[test]
fn wallet_card_verification_requires_server_now() {
    let s = engine::vectors::sample_without_qr();
    let recipient_public = engine::public_key_from_seed(&engine::vectors::RECIPIENT_SEED);
    let mut input = wallet_input(&s.wallet_id);
    input["signature_hex"] = json!(hex::encode(s.wallet_id_signature));
    let encoded = call(
        payment_engine_ffi::ofpay_encode_wallet_id_qr,
        &input.to_string(),
    );
    assert_eq!(encoded["ok"], true, "{encoded}");
    let qr_hex = encoded["data"]["qr_hex"].as_str().unwrap().to_string();

    let out = call(
        payment_engine_ffi::ofpay_verify_wallet_id_qr,
        &json!({
            "qr_hex": qr_hex,
            "public_key_hex": hex::encode(recipient_public),
        })
        .to_string(),
    );
    assert_eq!(out["ok"], false, "{out}");
    assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");
}
