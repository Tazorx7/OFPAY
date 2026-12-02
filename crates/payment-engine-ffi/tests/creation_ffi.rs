//! Tests for the creation/preflight half of the C ABI, driven by the committed
//! v1 vectors. These prove Dart can build a real OFPAY1 QR without ever touching
//! canonical CBOR or domain separation.

use payment_engine as engine;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;

fn call_json(f: extern "C" fn(*const c_char) -> *mut c_char, input: &str) -> serde_json::Value {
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

fn decoded() -> engine::QrPayload {
    let v = vectors();
    let qr = hex::decode(v["payment_qr"]["hex"].as_str().unwrap()).unwrap();
    engine::decode_qr(&qr).unwrap()
}

fn payment_json(p: &engine::Payment) -> serde_json::Value {
    serde_json::json!({
        "schema_version": p.schema_version,
        "allowance_id": hex::encode(&p.allowance_id),
        "allowance_nonce": hex::encode(&p.allowance_nonce),
        "allowance_hash": hex::encode(&p.allowance_hash),
        "sender_wallet_id": hex::encode(&p.sender_wallet_id),
        "sender_device_id": hex::encode(&p.sender_device_id),
        "sender_key_id": hex::encode(&p.sender_key_id),
        "recipient_wallet_id": hex::encode(&p.recipient_wallet_id),
        "amount_minor": p.amount_minor,
        "currency": p.currency,
        "counter": p.counter,
        "created_at_device": p.created_at_device,
        "expires_at": p.expires_at,
        "chain_context": p.chain_context,
    })
}

fn allowance_json(a: &engine::Allowance) -> serde_json::Value {
    let mode = match a.mode {
        engine::AllowanceMode::MultiSpend => "multi_spend",
        engine::AllowanceMode::SingleUse => "single_use",
    };
    serde_json::json!({
        "schema_version": a.schema_version,
        "issuer_key_id": hex::encode(&a.issuer_key_id),
        "allowance_id": hex::encode(&a.allowance_id),
        "nonce": hex::encode(&a.nonce),
        "wallet_id": hex::encode(&a.wallet_id),
        "device_id": hex::encode(&a.device_id),
        "key_id": hex::encode(&a.key_id),
        "max_amount_minor": a.max_amount_minor,
        "currency": a.currency,
        "not_before": a.not_before,
        "expires_at": a.expires_at,
        "mode": mode,
    })
}

#[test]
fn abi_version_is_reported() {
    assert_eq!(payment_engine_ffi::ofpay_abi_version(), 2);
}

#[test]
fn payment_signing_bytes_match_committed_vector() {
    let v = vectors();
    let d = decoded();
    let out = call_json(
        payment_engine_ffi::ofpay_payment_signing_bytes,
        &payment_json(&d.payment).to_string(),
    );
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(
        out["data"]["signing_bytes_hex"],
        v["payment"]["canonical_hex"]
    );
}

#[test]
fn allowance_signing_bytes_match_committed_vector() {
    let v = vectors();
    let d = decoded();
    let out = call_json(
        payment_engine_ffi::ofpay_allowance_signing_bytes,
        &allowance_json(&d.allowance).to_string(),
    );
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(
        out["data"]["signing_bytes_hex"],
        v["allowance"]["canonical_hex"]
    );
}

#[test]
fn allowance_hash_matches_engine_and_payment_binding() {
    let d = decoded();
    let out = call_json(
        payment_engine_ffi::ofpay_allowance_hash,
        &allowance_json(&d.allowance).to_string(),
    );
    assert_eq!(out["ok"], true, "{out}");
    let expected = hex::encode(engine::allowance_hash(&d.allowance).unwrap());
    assert_eq!(out["data"]["allowance_hash_hex"], expected);
    // The payment binds exactly this hash.
    assert_eq!(
        out["data"]["allowance_hash_hex"],
        hex::encode(&d.payment.allowance_hash)
    );
}

#[test]
fn tx_id_from_json_matches_committed_vector() {
    let v = vectors();
    let d = decoded();
    let out = call_json(
        payment_engine_ffi::ofpay_tx_id_from_payment_json,
        &payment_json(&d.payment).to_string(),
    );
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(out["data"]["tx_id"], v["payment"]["tx_id"]);
}

#[test]
fn encode_qr_round_trips_committed_vector() {
    let v = vectors();
    let d = decoded();
    let input = serde_json::json!({
        "payment": payment_json(&d.payment),
        "payment_signature_hex": hex::encode(d.payment_signature),
        "allowance": allowance_json(&d.allowance),
        "allowance_signature_hex": hex::encode(d.allowance_signature),
    });
    let out = call_json(payment_engine_ffi::ofpay_encode_qr, &input.to_string());
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(out["data"]["qr_hex"], v["payment_qr"]["hex"]);
}

#[test]
fn check_tx_id_accepts_match_and_rejects_mismatch() {
    let v = vectors();
    let d = decoded();

    let ok_input = serde_json::json!({
        "payment": payment_json(&d.payment),
        "submitted_tx_id": v["payment"]["tx_id"],
    });
    let ok_out = call_json(payment_engine_ffi::ofpay_check_tx_id, &ok_input.to_string());
    assert_eq!(ok_out["ok"], true, "{ok_out}");
    assert_eq!(ok_out["data"]["valid"], true);

    let bad_input = serde_json::json!({
        "payment": payment_json(&d.payment),
        "submitted_tx_id": "00".repeat(32),
    });
    let bad_out = call_json(
        payment_engine_ffi::ofpay_check_tx_id,
        &bad_input.to_string(),
    );
    assert_eq!(bad_out["ok"], false);
    assert_eq!(bad_out["error"]["code"], "TX_ID_MISMATCH");
}

#[test]
fn creation_entrypoints_reject_null_pointers() {
    for out in [
        call_null(payment_engine_ffi::ofpay_payment_signing_bytes),
        call_null(payment_engine_ffi::ofpay_allowance_signing_bytes),
        call_null(payment_engine_ffi::ofpay_allowance_hash),
        call_null(payment_engine_ffi::ofpay_tx_id_from_payment_json),
        call_null(payment_engine_ffi::ofpay_encode_qr),
        call_null(payment_engine_ffi::ofpay_check_tx_id),
    ] {
        assert_eq!(out["ok"], false);
        assert_eq!(out["error"]["code"], "PAYLOAD_MALFORMED");
    }
}
