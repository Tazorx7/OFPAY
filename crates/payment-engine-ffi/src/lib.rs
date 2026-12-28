//! C ABI for Dart/Flutter. JSON in, JSON out to keep the boundary simple and
//! avoid reimplementing canonical CBOR in Dart.
//!
//! Every fallible entry point returns a freshly allocated JSON string of the form
//! `{"ok":true,"data":{...}}` or `{"ok":false,"error":{"code":"...","message":"..."}}`.
//! The caller must release that string with [`ofpay_string_free`]. Byte fields in
//! input/output JSON are lower-case hex, so Dart never builds canonical CBOR.
//!
//! ABI (`ofpay_abi_version()`, currently 2):
//!
//! - `ofpay_abi_version() -> u32` — ABI guard, call once at load.
//! - `ofpay_string_free(ptr)` — release any string returned here.
//! - `ofpay_tx_id_from_payment_cbor_hex(hex)` — tx_id from raw Payment CBOR.
//! - `ofpay_tx_id_from_payment_json(json)` — tx_id from a Payment object.
//! - `ofpay_payment_signing_bytes(json) -> {signing_bytes_hex}` — bytes to sign.
//! - `ofpay_allowance_signing_bytes(json) -> {signing_bytes_hex}` — bytes to sign.
//! - `ofpay_allowance_hash(json) -> {allowance_hash_hex}` — 32-byte allowance hash.
//! - `ofpay_key_id(json) -> {key_id_hex}` — 8-byte key id from a public key.
//! - `ofpay_challenge_signing_bytes(json) -> {signing_bytes_hex}` — enrolment proof bytes.
//! - `ofpay_encode_qr(json) -> {qr_hex}` — assemble an `OFPAY1` QR.
//! - `ofpay_decode_qr(hex) -> {...}` — inspect an `OFPAY1` QR.
//! - `ofpay_verify_qr(json) -> {...}` — offline signature/structure verification.
//! - `ofpay_check_tx_id(json) -> {valid:true}` — backend-style tx_id preflight.
//! - `ofpay_wallet_id_signing_bytes(json) -> {signing_bytes_hex}` — wallet-card bytes.
//! - `ofpay_encode_wallet_id_qr(json) -> {qr_hex}` — assemble an `OFPAYW1` QR.
//! - `ofpay_decode_wallet_id_qr(hex) -> {...}` — inspect an `OFPAYW1` QR.
//! - `ofpay_verify_wallet_id_qr(json) -> {valid,...}` — verify an `OFPAYW1` card.
//!
//! Additions are backward compatible within ABI 2: existing symbols keep their
//! meaning and `ofpay_abi_version()` stays `2`.

use payment_engine::{self as engine, EngineError};
use serde::{Deserialize, Serialize};
use std::ffi::CString;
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
    // Bound the scan to one byte past the cap so an unterminated or oversized
    // C string is rejected without traversing it without limit.
    let mut len = 0usize;
    while len <= MAX_INPUT_BYTES {
        // SAFETY: the caller guarantees `ptr` is NUL-terminated; each read is
        // within the bounded prefix up to and including the terminator.
        let byte = unsafe { *ptr.add(len) } as u8;
        if byte == 0 {
            // SAFETY: bytes `0..len` are initialized and contain no NUL.
            let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
            return std::str::from_utf8(bytes).map_err(|e| err("PAYLOAD_MALFORMED", e.to_string()));
        }
        len += 1;
    }
    Err(err(
        "PAYLOAD_MALFORMED",
        format!("input exceeds {MAX_INPUT_BYTES} bytes"),
    ))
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
    let mut rest = bytes.as_slice();
    let payment: engine::Payment = match ciborium::de::from_reader(&mut rest) {
        Ok(p) => p,
        Err(e) => return err("PAYLOAD_MALFORMED", e.to_string()),
    };
    if !rest.is_empty() {
        return err("PAYLOAD_MALFORMED", "trailing bytes after payment CBOR");
    }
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
    /// 8-byte hex of the allowance issuer's `key_id`; a receiver uses it to pick
    /// the issuer public key out of `GET /config/keys`.
    issuer_key_id_hex: String,
    /// 8-byte hex of the sender device's `key_id`; a receiver uses it to fetch
    /// the sender key from `GET /devices/keys/{key_id}` before verifying.
    sender_key_id_hex: String,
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
        issuer_key_id_hex: hex::encode(&decoded.allowance.issuer_key_id),
        sender_key_id_hex: hex::encode(&decoded.payment.sender_key_id),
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

// ---------------------------------------------------------------------------
// ABI version
// ---------------------------------------------------------------------------

/// Bumped whenever this JSON-over-C surface changes incompatibly. Dart can call
/// `ofpay_abi_version()` once at load and refuse to run against a mismatch.
pub const OFPAY_FFI_ABI: u32 = 2;

/// Returns the ABI version. Takes no arguments, allocates nothing, never fails.
#[no_mangle]
pub extern "C" fn ofpay_abi_version() -> u32 {
    OFPAY_FFI_ABI
}

// ---------------------------------------------------------------------------
// Creation / preflight DTOs.
//
// Byte fields are hex strings so Dart never builds canonical CBOR itself: it
// hands over field values, the engine does all canonical encoding.
// ---------------------------------------------------------------------------

fn schema_version_default() -> u16 {
    engine::SCHEMA_VERSION
}

fn hex_vec(s: &str) -> Result<Vec<u8>, *mut c_char> {
    hex::decode(s).map_err(|e| err("PAYLOAD_MALFORMED", e.to_string()))
}

fn hex64(s: &str) -> Result<[u8; 64], *mut c_char> {
    let bytes = hex_vec(s)?;
    bytes
        .try_into()
        .map_err(|_| err("PAYLOAD_MALFORMED", "expected 64-byte hex"))
}

/// Decodes a hex field and rejects anything whose length is not exactly
/// `expected` bytes, naming the field in the error.
fn hex_exact(s: &str, expected: usize, field: &'static str) -> Result<Vec<u8>, *mut c_char> {
    let bytes = hex_vec(s)?;
    if bytes.len() != expected {
        return Err(err(
            "PAYLOAD_MALFORMED",
            format!("{field} must be {expected} bytes"),
        ));
    }
    Ok(bytes)
}

fn parse_json<T: for<'de> Deserialize<'de>>(ptr: *const c_char) -> Result<T, *mut c_char> {
    let s = read_cstr(ptr)?;
    serde_json::from_str(s).map_err(|e| err("PAYLOAD_MALFORMED", e.to_string()))
}

#[derive(Deserialize)]
struct PaymentDto {
    #[serde(default = "schema_version_default")]
    schema_version: u16,
    allowance_id: String,
    allowance_nonce: String,
    allowance_hash: String,
    sender_wallet_id: String,
    sender_device_id: String,
    sender_key_id: String,
    recipient_wallet_id: String,
    amount_minor: u64,
    currency: String,
    counter: u64,
    created_at_device: i64,
    expires_at: i64,
    chain_context: String,
}

impl PaymentDto {
    fn into_payment(self) -> Result<engine::Payment, *mut c_char> {
        Ok(engine::Payment {
            schema_version: self.schema_version,
            allowance_id: hex_exact(&self.allowance_id, 16, "allowance_id")?,
            allowance_nonce: hex_exact(&self.allowance_nonce, 32, "allowance_nonce")?,
            allowance_hash: hex_exact(&self.allowance_hash, 32, "allowance_hash")?,
            sender_wallet_id: hex_exact(&self.sender_wallet_id, 16, "sender_wallet_id")?,
            sender_device_id: hex_exact(&self.sender_device_id, 16, "sender_device_id")?,
            sender_key_id: hex_exact(&self.sender_key_id, 8, "sender_key_id")?,
            recipient_wallet_id: hex_exact(&self.recipient_wallet_id, 16, "recipient_wallet_id")?,
            amount_minor: self.amount_minor,
            currency: self.currency,
            counter: self.counter,
            created_at_device: self.created_at_device,
            expires_at: self.expires_at,
            chain_context: self.chain_context,
        })
    }
}

#[derive(Deserialize)]
struct AllowanceDto {
    #[serde(default = "schema_version_default")]
    schema_version: u16,
    issuer_key_id: String,
    allowance_id: String,
    nonce: String,
    wallet_id: String,
    device_id: String,
    key_id: String,
    max_amount_minor: u64,
    currency: String,
    not_before: i64,
    expires_at: i64,
    /// "multi_spend" (default) or "single_use".
    #[serde(default)]
    mode: Option<String>,
}

impl AllowanceDto {
    fn into_allowance(self) -> Result<engine::Allowance, *mut c_char> {
        let mode = match self.mode.as_deref() {
            None | Some("multi_spend") | Some("multi") => engine::AllowanceMode::MultiSpend,
            Some("single_use") | Some("single") => engine::AllowanceMode::SingleUse,
            Some(other) => {
                return Err(err(
                    "PAYLOAD_MALFORMED",
                    format!("unknown allowance mode: {other}"),
                ))
            }
        };
        Ok(engine::Allowance {
            schema_version: self.schema_version,
            issuer_key_id: hex_exact(&self.issuer_key_id, 8, "issuer_key_id")?,
            allowance_id: hex_exact(&self.allowance_id, 16, "allowance_id")?,
            nonce: hex_exact(&self.nonce, 32, "nonce")?,
            wallet_id: hex_exact(&self.wallet_id, 16, "wallet_id")?,
            device_id: hex_exact(&self.device_id, 16, "device_id")?,
            key_id: hex_exact(&self.key_id, 8, "key_id")?,
            max_amount_minor: self.max_amount_minor,
            currency: self.currency,
            not_before: self.not_before,
            expires_at: self.expires_at,
            mode,
        })
    }
}

#[derive(Serialize)]
struct SigningBytesOut {
    signing_bytes_hex: String,
}

/// Returns the exact domain-prefixed bytes the sender must sign for a payment,
/// hex-encoded. Dart signs these bytes with the device key, then passes the
/// signature to `ofpay_encode_qr`.
#[no_mangle]
pub extern "C" fn ofpay_payment_signing_bytes(input_json: *const c_char) -> *mut c_char {
    let dto: PaymentDto = match parse_json(input_json) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let payment = match dto.into_payment() {
        Ok(p) => p,
        Err(e) => return e,
    };
    match engine::signing_bytes(&payment) {
        Ok(bytes) => ok(SigningBytesOut {
            signing_bytes_hex: hex::encode(bytes),
        }),
        Err(e) => engine_err(e),
    }
}

/// Same as `ofpay_payment_signing_bytes`, but for an allowance (issuer signs it).
#[no_mangle]
pub extern "C" fn ofpay_allowance_signing_bytes(input_json: *const c_char) -> *mut c_char {
    let dto: AllowanceDto = match parse_json(input_json) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let allowance = match dto.into_allowance() {
        Ok(a) => a,
        Err(e) => return e,
    };
    match engine::signing_bytes(&allowance) {
        Ok(bytes) => ok(SigningBytesOut {
            signing_bytes_hex: hex::encode(bytes),
        }),
        Err(e) => engine_err(e),
    }
}

#[derive(Serialize)]
struct AllowanceHashOut {
    allowance_hash_hex: String,
}

/// SHA-256 of the allowance's domain-prefixed signing bytes, hex-encoded. A
/// payment binds this value, so the sender needs it without hashing anything
/// itself. The engine stays the only owner of hashing.
#[no_mangle]
pub extern "C" fn ofpay_allowance_hash(input_json: *const c_char) -> *mut c_char {
    let dto: AllowanceDto = match parse_json(input_json) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let allowance = match dto.into_allowance() {
        Ok(a) => a,
        Err(e) => return e,
    };
    match engine::allowance_hash(&allowance) {
        Ok(hash) => ok(AllowanceHashOut {
            allowance_hash_hex: hex::encode(hash),
        }),
        Err(e) => engine_err(e),
    }
}

/// tx_id from a JSON payment object (hex byte fields).
#[no_mangle]
pub extern "C" fn ofpay_tx_id_from_payment_json(input_json: *const c_char) -> *mut c_char {
    let dto: PaymentDto = match parse_json(input_json) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let payment = match dto.into_payment() {
        Ok(p) => p,
        Err(e) => return e,
    };
    match engine::tx_id(&payment) {
        Ok(tx_id) => ok(TxIdOut { tx_id }),
        Err(e) => engine_err(e),
    }
}

#[derive(Deserialize)]
struct EncodeQrInput {
    payment: PaymentDto,
    payment_signature_hex: String,
    allowance: AllowanceDto,
    allowance_signature_hex: String,
}

#[derive(Serialize)]
struct EncodeQrOut {
    qr_hex: String,
}

/// Assembles an `OFPAY1` QR from a payment, its signature, an allowance and its
/// signature. All canonical encoding happens here, in the engine.
#[no_mangle]
pub extern "C" fn ofpay_encode_qr(input_json: *const c_char) -> *mut c_char {
    let input: EncodeQrInput = match parse_json(input_json) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let payment = match input.payment.into_payment() {
        Ok(p) => p,
        Err(e) => return e,
    };
    let allowance = match input.allowance.into_allowance() {
        Ok(a) => a,
        Err(e) => return e,
    };
    let payment_signature = match hex64(&input.payment_signature_hex) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let allowance_signature = match hex64(&input.allowance_signature_hex) {
        Ok(s) => s,
        Err(e) => return e,
    };
    match engine::encode_qr(
        &payment,
        &payment_signature,
        &allowance,
        &allowance_signature,
    ) {
        Ok(bytes) => ok(EncodeQrOut {
            qr_hex: hex::encode(bytes),
        }),
        Err(e) => engine_err(e),
    }
}

#[derive(Deserialize)]
struct CheckTxIdInput {
    payment: PaymentDto,
    submitted_tx_id: String,
}

#[derive(Serialize)]
struct CheckTxIdOut {
    valid: bool,
}

/// Backend-style preflight: confirms the submitted tx_id matches the payment.
#[no_mangle]
pub extern "C" fn ofpay_check_tx_id(input_json: *const c_char) -> *mut c_char {
    let input: CheckTxIdInput = match parse_json(input_json) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let payment = match input.payment.into_payment() {
        Ok(p) => p,
        Err(e) => return e,
    };
    match engine::check_tx_id(&payment, &input.submitted_tx_id) {
        Ok(()) => ok(CheckTxIdOut { valid: true }),
        Err(e) => engine_err(e),
    }
}

// ---------------------------------------------------------------------------
// Device identity and wallet cards (ABI 2 additions).
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct KeyIdInput {
    public_key: String,
}

#[derive(Serialize)]
struct KeyIdOut {
    key_id_hex: String,
}

/// 8-byte key id derived from a 32-byte Ed25519 public key. This is the exact
/// value the server stores and checks on device enrolment, computed by the
/// engine so Dart never hashes.
#[no_mangle]
pub extern "C" fn ofpay_key_id(input_json: *const c_char) -> *mut c_char {
    let input: KeyIdInput = match parse_json(input_json) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let public_key = match hex32(&input.public_key) {
        Ok(v) => v,
        Err(e) => return e,
    };
    ok(KeyIdOut {
        key_id_hex: hex::encode(engine::key_id(&public_key)),
    })
}

#[derive(Deserialize)]
struct ChallengeDto {
    #[serde(default = "schema_version_default")]
    schema_version: u16,
    user_id: String,
    device_id: String,
    public_key: String,
    challenge: String,
}

impl ChallengeDto {
    fn into_challenge(self) -> Result<engine::Challenge, *mut c_char> {
        Ok(engine::Challenge {
            schema_version: self.schema_version,
            user_id: hex_exact(&self.user_id, 16, "user_id")?,
            device_id: hex_exact(&self.device_id, 16, "device_id")?,
            public_key: hex_exact(&self.public_key, 32, "public_key")?,
            challenge: hex_exact(&self.challenge, 32, "challenge")?,
        })
    }
}

/// The exact `ofpay/challenge/v1` bytes a device signs to prove possession
/// during enrolment or key rotation. The server rebuilds the same `Challenge`
/// and verifies against `public_key`.
#[no_mangle]
pub extern "C" fn ofpay_challenge_signing_bytes(input_json: *const c_char) -> *mut c_char {
    let dto: ChallengeDto = match parse_json(input_json) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let challenge = match dto.into_challenge() {
        Ok(v) => v,
        Err(e) => return e,
    };
    match engine::signing_bytes(&challenge) {
        Ok(bytes) => ok(SigningBytesOut {
            signing_bytes_hex: hex::encode(bytes),
        }),
        Err(e) => engine_err(e),
    }
}

#[derive(Deserialize)]
struct WalletIdDto {
    #[serde(default = "schema_version_default")]
    schema_version: u16,
    wallet_id: String,
    device_id: String,
    key_id: String,
    expires_at: i64,
}

impl WalletIdDto {
    fn into_wallet(self) -> Result<engine::WalletIdQr, *mut c_char> {
        Ok(engine::WalletIdQr {
            schema_version: self.schema_version,
            wallet_id: hex_exact(&self.wallet_id, 16, "wallet_id")?,
            device_id: hex_exact(&self.device_id, 16, "device_id")?,
            key_id: hex_exact(&self.key_id, 8, "key_id")?,
            expires_at: self.expires_at,
        })
    }
}

/// The exact `ofpay/wallet-id/v1` bytes the recipient device signs to publish a
/// wallet card.
#[no_mangle]
pub extern "C" fn ofpay_wallet_id_signing_bytes(input_json: *const c_char) -> *mut c_char {
    let dto: WalletIdDto = match parse_json(input_json) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let wallet = match dto.into_wallet() {
        Ok(v) => v,
        Err(e) => return e,
    };
    match engine::signing_bytes(&wallet) {
        Ok(bytes) => ok(SigningBytesOut {
            signing_bytes_hex: hex::encode(bytes),
        }),
        Err(e) => engine_err(e),
    }
}

#[derive(Deserialize)]
struct EncodeWalletIdInput {
    #[serde(flatten)]
    wallet: WalletIdDto,
    signature_hex: String,
}

/// Assembles an `OFPAYW1` wallet-identification QR from the card fields and the
/// recipient device's 64-byte signature.
#[no_mangle]
pub extern "C" fn ofpay_encode_wallet_id_qr(input_json: *const c_char) -> *mut c_char {
    let input: EncodeWalletIdInput = match parse_json(input_json) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let wallet = match input.wallet.into_wallet() {
        Ok(v) => v,
        Err(e) => return e,
    };
    let signature = match hex64(&input.signature_hex) {
        Ok(v) => v,
        Err(e) => return e,
    };
    match engine::encode_wallet_id_qr(&wallet, &signature) {
        Ok(bytes) => ok(EncodeQrOut {
            qr_hex: hex::encode(bytes),
        }),
        Err(e) => engine_err(e),
    }
}

#[derive(Serialize)]
struct DecodeWalletIdOut {
    wallet_id_hex: String,
    device_id_hex: String,
    key_id_hex: String,
    expires_at: i64,
}

/// Inspects an `OFPAYW1` wallet card. This is a preview only; a sender that has
/// the recipient's device key should verify the signature separately.
#[no_mangle]
pub extern "C" fn ofpay_decode_wallet_id_qr(qr_hex: *const c_char) -> *mut c_char {
    let s = match read_cstr(qr_hex) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let bytes = match hex::decode(s) {
        Ok(b) => b,
        Err(e) => return err("PAYLOAD_MALFORMED", e.to_string()),
    };
    let payload = match engine::decode_wallet_id_qr(&bytes) {
        Ok(v) => v,
        Err(e) => return engine_err(e),
    };
    ok(DecodeWalletIdOut {
        wallet_id_hex: hex::encode(&payload.wallet.wallet_id),
        device_id_hex: hex::encode(&payload.wallet.device_id),
        key_id_hex: hex::encode(&payload.wallet.key_id),
        expires_at: payload.wallet.expires_at,
    })
}

#[derive(Deserialize)]
struct VerifyWalletIdInput {
    qr_hex: String,
    public_key_hex: String,
    server_now: i64,
}

#[derive(Serialize)]
struct VerifyWalletIdOut {
    valid: bool,
    wallet_id_hex: String,
    device_id_hex: String,
    key_id_hex: String,
    expires_at: i64,
}

/// Verifies an `OFPAYW1` wallet card against the recipient device's Ed25519 key,
/// including the `key_id` binding and `expires_at > server_now`. Returns the
/// decoded card fields on success so a sender can trust the wallet/device/key it
/// just scanned. A sender fetches the 32-byte device key from
/// `GET /devices/keys/{key_id}` while online.
#[no_mangle]
pub extern "C" fn ofpay_verify_wallet_id_qr(input_json: *const c_char) -> *mut c_char {
    let s = match read_cstr(input_json) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let input: VerifyWalletIdInput = match serde_json::from_str(s) {
        Ok(v) => v,
        Err(e) => return err("PAYLOAD_MALFORMED", e.to_string()),
    };
    let qr = match hex::decode(&input.qr_hex) {
        Ok(b) => b,
        Err(e) => return err("PAYLOAD_MALFORMED", e.to_string()),
    };
    let public_key = match hex32(&input.public_key_hex) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let payload = match engine::decode_wallet_id_qr(&qr) {
        Ok(p) => p,
        Err(e) => return engine_err(e),
    };
    match engine::verify_wallet_id_qr(&payload, &public_key, input.server_now) {
        Ok(()) => ok(VerifyWalletIdOut {
            valid: true,
            wallet_id_hex: hex::encode(&payload.wallet.wallet_id),
            device_id_hex: hex::encode(&payload.wallet.device_id),
            key_id_hex: hex::encode(&payload.wallet.key_id),
            expires_at: payload.wallet.expires_at,
        }),
        Err(e) => engine_err(e),
    }
}
