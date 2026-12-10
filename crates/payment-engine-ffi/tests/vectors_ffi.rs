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

#[test]
fn ffi_verify_qr_matches_committed_vector() {
    let raw = std::fs::read_to_string("../../tests/vectors/v1/vectors.json").unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let input = serde_json::json!({
        "qr_hex": v["payment_qr"]["hex"],
        "issuer_public_hex": v["test_keys"]["issuer_public_hex"],
        "device_public_hex": v["test_keys"]["device_public_hex"],
        "server_now": 1_700_000_000i64,
        "expected_chain_context": "ofpay-devnet"
    });
    let out = call_json(payment_engine_ffi::ofpay_verify_qr, &input.to_string());
    assert_eq!(out["ok"], true, "{}", out);
    assert_eq!(out["data"]["tx_id"], v["payment"]["tx_id"]);
    assert_eq!(out["data"]["amount_minor"], 3000);
    assert_eq!(out["data"]["counter"], 7);
}

#[test]
fn ffi_decode_qr_matches_committed_vector() {
    let raw = std::fs::read_to_string("../../tests/vectors/v1/vectors.json").unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let out = call_json(
        payment_engine_ffi::ofpay_decode_qr,
        v["payment_qr"]["hex"].as_str().unwrap(),
    );
    assert_eq!(out["ok"], true, "{}", out);
    assert_eq!(out["data"]["tx_id"], v["payment"]["tx_id"]);
    assert_eq!(out["data"]["amount_minor"], 3000);
    // The receiver needs both key ids to pick the issuer key from /config/keys
    // and to fetch the sender key from /devices/keys/{key_id}.
    let qr = hex::decode(v["payment_qr"]["hex"].as_str().unwrap()).unwrap();
    let decoded = payment_engine::decode_qr(&qr).unwrap();
    assert_eq!(
        out["data"]["issuer_key_id_hex"],
        hex::encode(&decoded.allowance.issuer_key_id)
    );
    assert_eq!(
        out["data"]["sender_key_id_hex"],
        hex::encode(&decoded.payment.sender_key_id)
    );
}

#[test]
fn ffi_rejects_tampered_qr() {
    let raw = std::fs::read_to_string("../../tests/vectors/v1/vectors.json").unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let mut qr = hex::decode(v["payment_qr"]["hex"].as_str().unwrap()).unwrap();
    let last = qr.len() - 1;
    qr[last] ^= 0x01;
    let input = serde_json::json!({
        "qr_hex": hex::encode(qr),
        "issuer_public_hex": v["test_keys"]["issuer_public_hex"],
        "device_public_hex": v["test_keys"]["device_public_hex"],
        "server_now": 1_700_000_000i64,
        "expected_chain_context": "ofpay-devnet"
    });
    let out = call_json(payment_engine_ffi::ofpay_verify_qr, &input.to_string());
    assert_eq!(out["ok"], false);
    assert_eq!(out["error"]["code"], "SIGNATURE_INVALID");
}
