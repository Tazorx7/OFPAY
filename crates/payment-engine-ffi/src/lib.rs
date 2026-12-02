//! C ABI for Dart/Flutter. JSON in, JSON out to keep the boundary simple and
//! avoid reimplementing canonical CBOR in Dart.

use payment_engine::{self as engine, EngineError};
use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString};
use std::os::raw::c_char;

#[derive(Serialize)]
struct FfiOk<T: Serialize> {
    ok: bool,
    data: T,
}

#[derive(Serialize)]
struct FfiErr {
    ok: bool,
    error: FfiError,
}

#[derive(Serialize)]
struct FfiError {
    code: &'static str,
    message: String,
}

fn ok<T: Serialize>(data: T) -> *mut c_char {
    let s = serde_json::to_string(&FfiOk { ok: true, data })
        .unwrap_or_else(|e| err_json("PAYLOAD_MALFORMED", e.to_string()));
    CString::new(s)
        .unwrap_or_else(|_| {
            CString::new(r#"{"ok":false,"error":{"code":"PAYLOAD_MALFORMED","message":"nul"}}"#)
                .unwrap()
        })
        .into_raw()
}

fn err(code: &'static str, message: impl Into<String>) -> *mut c_char {
    let s = err_json(code, message.into());
    CString::new(s)
        .unwrap_or_else(|_| {
            CString::new(r#"{"ok":false,"error":{"code":"PAYLOAD_MALFORMED","message":"nul"}}"#)
                .unwrap()
        })
        .into_raw()
}

fn err_json(code: &'static str, message: String) -> String {
    serde_json::to_string(&FfiErr {
        ok: false,
        error: FfiError { code, message },
    })
    .unwrap_or_else(|_| {
        format!(
            r#"{{"ok":false,"error":{{"code":"{}","message":"serialization failed"}}}}"#,
            code
        )
    })
}

fn engine_err(e: EngineError) -> *mut c_char {
    err(e.api_code(), format!("{:?}", e))
}

/// Upper bound on any input string accepted over the ABI. A real OFPAY1 QR is
/// capped at `engine::QR_HARD_CAP` bytes and its JSON form is a few KiB, so this
/// only rejects pathological or hostile inputs before they are parsed.
const MAX_INPUT_BYTES: usize = 64 * 1024;

/// # Safety
/// `ptr` must be null or point to a NUL-terminated byte sequence that stays
/// valid for the duration of the call. Non-UTF-8 and oversized inputs are
/// rejected as `PAYLOAD_MALFORMED`.
fn read_cstr<'a>(ptr: *const c_char) -> Result<&'a str, *mut c_char> {
    if ptr.is_null() {
        return Err(err("PAYLOAD_MALFORMED", "null pointer"));
    }
    let s = unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|e| err("PAYLOAD_MALFORMED", e.to_string()))?;
    if s.len() > MAX_INPUT_BYTES {
        return Err(err(
            "PAYLOAD_MALFORMED",
            format!("input exceeds {MAX_INPUT_BYTES} bytes"),
        ));
    }
    Ok(s)
}

/// # Safety
/// `ptr` must be a pointer returned by this library or null.
#[no_mangle]
pub unsafe extern "C" fn ofpay_string_free(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    drop(CString::from_raw(ptr));
}

#[derive(Serialize)]
struct TxIdOut {
    tx_id: String,
}

/// Computes tx_id from raw canonical CBOR bytes of a Payment struct (hex-encoded).
#[no_mangle]
pub extern "C" fn ofpay_tx_id_from_payment_cbor_hex(
    payment_cbor_hex: *const c_char,
) -> *mut c_char {
    let s = match read_cstr(payment_cbor_hex) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let bytes = match hex::decode(s) {
        Ok(b) => b,
        Err(e) => return err("PAYLOAD_MALFORMED", e.to_string()),
    };
    let payment: engine::Payment = match ciborium::de::from_reader(bytes.as_slice()) {
        Ok(p) => p,
        Err(e) => return err("PAYLOAD_MALFORMED", e.to_string()),
    };
    match engine::tx_id(&payment) {
        Ok(tx_id) => ok(TxIdOut { tx_id }),
        Err(e) => engine_err(e),
    }
}

#[derive(Deserialize)]
struct VerifyQrInput {
    qr_hex: String,
    issuer_public_hex: String,
    device_public_hex: String,
    server_now: i64,
    expected_chain_context: String,
}

#[derive(Serialize)]
struct VerifyQrOut {
    tx_id: String,
    amount_minor: u64,
    sender_wallet_id_hex: String,
    recipient_wallet_id_hex: String,
    counter: u64,
}

#[no_mangle]
pub extern "C" fn ofpay_verify_qr(input_json: *const c_char) -> *mut c_char {
    let s = match read_cstr(input_json) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let input: VerifyQrInput = match serde_json::from_str(s) {
        Ok(v) => v,
        Err(e) => return err("PAYLOAD_MALFORMED", e.to_string()),
    };
    let qr = match hex::decode(&input.qr_hex) {
        Ok(b) => b,
        Err(e) => return err("PAYLOAD_MALFORMED", e.to_string()),
    };
    let issuer = match hex32(&input.issuer_public_hex) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let device = match hex32(&input.device_public_hex) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let decoded = match engine::decode_qr(&qr) {
        Ok(d) => d,
        Err(e) => return engine_err(e),
    };
    match engine::verify_qr(
        &decoded,
        &issuer,
        &device,
        input.server_now,
        &input.expected_chain_context,
    ) {
        Ok(v) => ok(VerifyQrOut {
            tx_id: v.tx_id,
            amount_minor: decoded.payment.amount_minor,
            sender_wallet_id_hex: hex::encode(&decoded.payment.sender_wallet_id),
            recipient_wallet_id_hex: hex::encode(&decoded.payment.recipient_wallet_id),
            counter: decoded.payment.counter,
        }),
        Err(e) => engine_err(e),
    }
}

#[derive(Serialize)]
struct DecodeQrOut {
    tx_id: String,
    amount_minor: u64,
    counter: u64,
    currency: String,
    sender_wallet_id_hex: String,
    recipient_wallet_id_hex: String,
    sender_device_id_hex: String,
    allowance_id_hex: String,
    payment_signature_hex: String,
    allowance_signature_hex: String,
}

#[no_mangle]
pub extern "C" fn ofpay_decode_qr(qr_hex: *const c_char) -> *mut c_char {
    let s = match read_cstr(qr_hex) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let qr = match hex::decode(s) {
        Ok(b) => b,
        Err(e) => return err("PAYLOAD_MALFORMED", e.to_string()),
    };
    let decoded = match engine::decode_qr(&qr) {
        Ok(d) => d,
        Err(e) => return engine_err(e),
    };
    let tx_id = match engine::tx_id(&decoded.payment) {
        Ok(t) => t,
        Err(e) => return engine_err(e),
    };
    ok(DecodeQrOut {
        tx_id,
        amount_minor: decoded.payment.amount_minor,
        counter: decoded.payment.counter,
        currency: decoded.payment.currency.clone(),
        sender_wallet_id_hex: hex::encode(&decoded.payment.sender_wallet_id),
        recipient_wallet_id_hex: hex::encode(&decoded.payment.recipient_wallet_id),
        sender_device_id_hex: hex::encode(&decoded.payment.sender_device_id),
        allowance_id_hex: hex::encode(&decoded.payment.allowance_id),
        payment_signature_hex: hex::encode(decoded.payment_signature),
        allowance_signature_hex: hex::encode(decoded.allowance_signature),
    })
}

fn hex32(s: &str) -> Result<[u8; 32], *mut c_char> {
    let bytes = hex::decode(s).map_err(|e| err("PAYLOAD_MALFORMED", e.to_string()))?;
    bytes
        .try_into()
        .map_err(|_| err("PAYLOAD_MALFORMED", "expected 32-byte hex"))
}
