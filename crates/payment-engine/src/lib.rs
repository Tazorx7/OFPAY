//! OFPAY v1 canonical encoding, hashing and signing.
//! This crate owns the byte contract for Axum and Flutter. It has no HTTP, SQL,
//! clock or chain dependencies. Domain separation is a prefix of every signed
//! byte string; the canonical CBOR map keys are sorted per RFC 8949 §4.2.3.

use ciborium::value::{CanonicalValue, Value};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub mod sync;
pub mod vectors;

pub const SCHEMA_VERSION: u16 = 1;
pub const ALLOWANCE_DOMAIN: &str = "ofpay/allowance/v1";
pub const PAYMENT_DOMAIN: &str = "ofpay/payment/v1";
pub const WALLET_ID_DOMAIN: &str = "ofpay/wallet-id/v1";
pub const CHALLENGE_DOMAIN: &str = "ofpay/challenge/v1";
/// Domain for the periodic on-chain audit checkpoint (`docs/architecture.md` §4.7).
pub const CHECKPOINT_DOMAIN: &str = "ofpay/checkpoint/v1";
/// Schema version written in every [`Checkpoint`]. Bumping it changes every
/// checkpoint hash, so an old anchor can never be reinterpreted.
pub const CHECKPOINT_VERSION: u16 = 1;
pub const CURRENCY: &str = "GHS";
pub const QR_HEADER: &[u8] = b"OFPAY1";
/// Wallet-identification QR header (Stage 2). Distinct from [`QR_HEADER`] so a
/// scanner cannot confuse a wallet card with a payment payload.
pub const WALLET_QR_HEADER: &[u8] = b"OFPAYW1";
pub const QR_TARGET_BYTES: usize = 600;
pub const QR_HARD_CAP: usize = 800;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AllowanceMode {
    MultiSpend,
    SingleUse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allowance {
    #[serde(rename = "v")]
    pub schema_version: u16,
    #[serde(rename = "ik", with = "serde_bytes")]
    pub issuer_key_id: Vec<u8>,
    #[serde(rename = "ai", with = "serde_bytes")]
    pub allowance_id: Vec<u8>,
    #[serde(rename = "n", with = "serde_bytes")]
    pub nonce: Vec<u8>,
    #[serde(rename = "w", with = "serde_bytes")]
    pub wallet_id: Vec<u8>,
    #[serde(rename = "di", with = "serde_bytes")]
    pub device_id: Vec<u8>,
    #[serde(rename = "k", with = "serde_bytes")]
    pub key_id: Vec<u8>,
    #[serde(rename = "am")]
    pub max_amount_minor: u64,
    #[serde(rename = "c")]
    pub currency: String,
    #[serde(rename = "nb")]
    pub not_before: i64,
    #[serde(rename = "ex")]
    pub expires_at: i64,
    #[serde(rename = "m")]
    pub mode: AllowanceMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Payment {
    #[serde(rename = "v")]
    pub schema_version: u16,
    #[serde(rename = "ai", with = "serde_bytes")]
    pub allowance_id: Vec<u8>,
    #[serde(rename = "an", with = "serde_bytes")]
    pub allowance_nonce: Vec<u8>,
    #[serde(rename = "ah", with = "serde_bytes")]
    pub allowance_hash: Vec<u8>,
    #[serde(rename = "sw", with = "serde_bytes")]
    pub sender_wallet_id: Vec<u8>,
    #[serde(rename = "sd", with = "serde_bytes")]
    pub sender_device_id: Vec<u8>,
    #[serde(rename = "sk", with = "serde_bytes")]
    pub sender_key_id: Vec<u8>,
    #[serde(rename = "rw", with = "serde_bytes")]
    pub recipient_wallet_id: Vec<u8>,
    #[serde(rename = "a")]
    pub amount_minor: u64,
    #[serde(rename = "c")]
    pub currency: String,
    #[serde(rename = "co")]
    pub counter: u64,
    #[serde(rename = "ct")]
    pub created_at_device: i64,
    #[serde(rename = "ex")]
    pub expires_at: i64,
    #[serde(rename = "cc")]
    pub chain_context: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalletIdQr {
    #[serde(rename = "v")]
    pub schema_version: u16,
    #[serde(rename = "w", with = "serde_bytes")]
    pub wallet_id: Vec<u8>,
    #[serde(rename = "di", with = "serde_bytes")]
    pub device_id: Vec<u8>,
    #[serde(rename = "k", with = "serde_bytes")]
    pub key_id: Vec<u8>,
    #[serde(rename = "ex")]
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Challenge {
    #[serde(rename = "v")]
    pub schema_version: u16,
    #[serde(rename = "u", with = "serde_bytes")]
    pub user_id: Vec<u8>,
    #[serde(rename = "di", with = "serde_bytes")]
    pub device_id: Vec<u8>,
    #[serde(rename = "pk", with = "serde_bytes")]
    pub public_key: Vec<u8>,
    #[serde(rename = "ch", with = "serde_bytes")]
    pub challenge: Vec<u8>,
}

/// A snapshot of the reconciled transaction set, anchored on the notary.
///
/// `root` commits to the exact set of `tx_id`s (see [`checkpoint_root`]) and
/// `previous` links the snapshot to the one before it, so the on-chain anchors
/// form a hash chain. `from_block`/`to_block` describe the block window the
/// snapshot was taken over; `tx_count` is the number of committed ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    #[serde(rename = "v")]
    pub schema_version: u16,
    #[serde(rename = "ch")]
    pub chain_id: u64,
    #[serde(rename = "e")]
    pub epoch: u64,
    #[serde(rename = "fb")]
    pub from_block: u64,
    #[serde(rename = "tb")]
    pub to_block: u64,
    #[serde(rename = "n")]
    pub tx_count: u64,
    #[serde(rename = "r")]
    pub root: String,
    #[serde(rename = "p")]
    pub previous: Option<String>,
}

/// Reasons the engine can emit. Axum maps these to the API error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineError {
    PayloadMalformed,
    SchemaUnsupported,
    SignatureInvalid,
    TxIdMismatch,
    AmountInvalid,
    AllowanceMismatch,
    RecipientUnknown,
    Expired,
    DuplicateTxDifferentPayload,
    CounterReplay,
    AllowanceExhausted,
    IdempotencyConflict,
    DuplicateTx,
}

impl EngineError {
    pub fn api_code(self) -> &'static str {
        match self {
            Self::PayloadMalformed => "PAYLOAD_MALFORMED",
            Self::SchemaUnsupported => "SCHEMA_UNSUPPORTED",
            Self::SignatureInvalid => "SIGNATURE_INVALID",
            Self::TxIdMismatch => "TX_ID_MISMATCH",
            Self::AmountInvalid => "AMOUNT_INVALID",
            Self::AllowanceMismatch => "ALLOWANCE_MISMATCH",
            Self::RecipientUnknown => "RECIPIENT_UNKNOWN",
            Self::Expired => "EXPIRED",
            Self::DuplicateTxDifferentPayload => "DUPLICATE_TX_DIFFERENT_PAYLOAD",
            Self::CounterReplay => "COUNTER_REPLAY",
            Self::AllowanceExhausted => "ALLOWANCE_EXHAUSTED",
            Self::IdempotencyConflict => "IDEMPOTENCY_CONFLICT",
            Self::DuplicateTx => "DUPLICATE_TX",
        }
    }
}

pub trait Signable: Serialize {
    fn schema_version(&self) -> u16;
    fn domain(&self) -> &'static str;
    /// Validates the fixed-width fields of types with a fixed wire layout.
    fn validate(&self) -> Result<(), EngineError> {
        Ok(())
    }
}

fn require_len(value: &[u8], expected: usize) -> Result<(), EngineError> {
    if value.len() != expected {
        return Err(EngineError::PayloadMalformed);
    }
    Ok(())
}

fn validate_allowance_layout(allowance: &Allowance) -> Result<(), EngineError> {
    require_len(&allowance.issuer_key_id, 8)?;
    require_len(&allowance.allowance_id, 16)?;
    require_len(&allowance.nonce, 32)?;
    require_len(&allowance.wallet_id, 16)?;
    require_len(&allowance.device_id, 16)?;
    require_len(&allowance.key_id, 8)
}

fn validate_payment_layout(payment: &Payment) -> Result<(), EngineError> {
    require_len(&payment.allowance_id, 16)?;
    require_len(&payment.allowance_nonce, 32)?;
    require_len(&payment.allowance_hash, 32)?;
    require_len(&payment.sender_wallet_id, 16)?;
    require_len(&payment.sender_device_id, 16)?;
    require_len(&payment.sender_key_id, 8)?;
    require_len(&payment.recipient_wallet_id, 16)
}

fn validate_wallet_id_layout(wallet: &WalletIdQr) -> Result<(), EngineError> {
    require_len(&wallet.wallet_id, 16)?;
    require_len(&wallet.device_id, 16)?;
    require_len(&wallet.key_id, 8)
}

fn validate_challenge_layout(challenge: &Challenge) -> Result<(), EngineError> {
    require_len(&challenge.user_id, 16)?;
    require_len(&challenge.device_id, 16)?;
    require_len(&challenge.public_key, 32)?;
    require_len(&challenge.challenge, 32)
}

fn validate_checkpoint_layout(checkpoint: &Checkpoint) -> Result<(), EngineError> {
    hex_32(&checkpoint.root)?;
    if let Some(previous) = &checkpoint.previous {
        hex_32(previous)?;
    }
    Ok(())
}

macro_rules! impl_signable {
    ($type:ty, $domain:expr, $validate:path) => {
        impl Signable for $type {
            fn schema_version(&self) -> u16 {
                self.schema_version
            }
            fn domain(&self) -> &'static str {
                $domain
            }
            fn validate(&self) -> Result<(), EngineError> {
                $validate(self)
            }
        }
    };
}

impl_signable!(Allowance, ALLOWANCE_DOMAIN, validate_allowance_layout);
impl_signable!(Payment, PAYMENT_DOMAIN, validate_payment_layout);
impl_signable!(WalletIdQr, WALLET_ID_DOMAIN, validate_wallet_id_layout);
impl_signable!(Challenge, CHALLENGE_DOMAIN, validate_challenge_layout);
impl_signable!(Checkpoint, CHECKPOINT_DOMAIN, validate_checkpoint_layout);

/// Sorts CBOR map keys by their canonical encoding (RFC 8949 §4.2.3).
fn canonicalize(value: &mut Value) {
    match value {
        Value::Map(entries) => {
            for (_, child) in entries.iter_mut() {
                canonicalize(child);
            }
            entries.sort_by(|(a, _), (b, _)| {
                CanonicalValue::from(a.clone()).cmp(&CanonicalValue::from(b.clone()))
            });
        }
        Value::Array(items) => {
            for item in items {
                canonicalize(item);
            }
        }
        _ => {}
    }
}

/// Domain-prefixed canonical CBOR: the exact byte string that is signed and hashed.
pub fn signing_bytes<T: Signable>(value: &T) -> Result<Vec<u8>, EngineError> {
    if value.schema_version() != SCHEMA_VERSION {
        return Err(EngineError::SchemaUnsupported);
    }
    value.validate()?;
    let mut dynamic = Value::serialized(value).map_err(|_| EngineError::PayloadMalformed)?;
    canonicalize(&mut dynamic);
    let mut bytes = value.domain().as_bytes().to_vec();
    ciborium::ser::into_writer(&dynamic, &mut bytes).map_err(|_| EngineError::PayloadMalformed)?;
    Ok(bytes)
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Canonical transaction id: SHA-256 of the same domain-prefixed bytes that are signed.
pub fn tx_id(payment: &Payment) -> Result<String, EngineError> {
    Ok(hex::encode(sha256(&signing_bytes(payment)?)))
}

/// Hash of the signed allowance, bound into every payment for offline verification.
pub fn allowance_hash(allowance: &Allowance) -> Result<[u8; 32], EngineError> {
    Ok(sha256(&signing_bytes(allowance)?))
}

fn hex_32(value: &str) -> Result<[u8; 32], EngineError> {
    if value.len() != 64 {
        return Err(EngineError::PayloadMalformed);
    }
    let bytes = hex::decode(value).map_err(|_| EngineError::PayloadMalformed)?;
    bytes.try_into().map_err(|_| EngineError::PayloadMalformed)
}

/// Deterministic root over a set of transaction ids, independent of input order.
///
/// This is the value the notary anchor commits to. Each id becomes a
/// domain-separated leaf; the root hashes the leaf count and the sorted leaves.
/// Duplicate ids are rejected so a caller cannot silently inflate the set.
pub fn checkpoint_root(tx_ids: &[String]) -> Result<String, EngineError> {
    let mut ids = Vec::with_capacity(tx_ids.len());
    for tx_id in tx_ids {
        ids.push(hex_32(tx_id)?);
    }
    ids.sort_unstable();
    if ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(EngineError::PayloadMalformed);
    }

    let mut bytes = Vec::with_capacity(CHECKPOINT_DOMAIN.len() + 5 + 8 + ids.len() * 32);
    bytes.extend_from_slice(CHECKPOINT_DOMAIN.as_bytes());
    bytes.extend_from_slice(b"/root");
    bytes.extend_from_slice(&(ids.len() as u64).to_be_bytes());
    for id in &ids {
        let mut leaf = Vec::with_capacity(CHECKPOINT_DOMAIN.len() + 5 + 32);
        leaf.extend_from_slice(CHECKPOINT_DOMAIN.as_bytes());
        leaf.extend_from_slice(b"/leaf");
        leaf.extend_from_slice(id);
        bytes.extend_from_slice(&sha256(&leaf));
    }
    Ok(hex::encode(sha256(&bytes)))
}

/// Hash of a [`Checkpoint`]: SHA-256 of its domain-prefixed canonical CBOR.
/// This is the value written to `anchorCheckpoint`.
pub fn checkpoint_hash(checkpoint: &Checkpoint) -> Result<String, EngineError> {
    hex_32(&checkpoint.root)?;
    if let Some(previous) = &checkpoint.previous {
        hex_32(previous)?;
    }
    Ok(hex::encode(sha256(&signing_bytes(checkpoint)?)))
}

/// Compact 8-byte key id derived from the Ed25519 public key (P1-3).
pub fn key_id(public_key: &[u8; 32]) -> [u8; 8] {
    let hash = sha256(public_key);
    let mut id = [0u8; 8];
    id.copy_from_slice(&hash[..8]);
    id
}

pub fn sign<T: Signable>(key: &SigningKey, value: &T) -> Result<[u8; 64], EngineError> {
    Ok(key.sign(&signing_bytes(value)?).to_bytes())
}

pub fn verify<T: Signable>(
    key: &VerifyingKey,
    value: &T,
    signature: &[u8; 64],
) -> Result<(), EngineError> {
    key.verify_strict(&signing_bytes(value)?, &Signature::from_bytes(signature))
        .map_err(|_| EngineError::SignatureInvalid)
}

/// Derives the Ed25519 public key for a 32-byte seed.
pub fn public_key_from_seed(seed: &[u8; 32]) -> [u8; 32] {
    let seed = Zeroizing::new(*seed);
    SigningKey::from_bytes(&seed).verifying_key().to_bytes()
}

/// Raw RFC 8032 Ed25519 signing over `message` verbatim.
///
/// Domain separation lives in [`signing_bytes`], which callers pass as
/// `message`; this primitive lets the mobile layer sign the same bytes with a
/// platform key and be verified by [`verify_raw`]. The temporary seed copy and
/// the derived [`SigningKey`] are both zeroized on drop.
pub fn sign_raw(seed: &[u8; 32], message: &[u8]) -> [u8; 64] {
    let seed = Zeroizing::new(*seed);
    SigningKey::from_bytes(&seed).sign(message).to_bytes()
}

/// Verifies a raw RFC 8032 Ed25519 signature. Signatures are checked strictly.
pub fn verify_raw(
    public_key: &[u8; 32],
    message: &[u8],
    signature: &[u8; 64],
) -> Result<(), EngineError> {
    let key = VerifyingKey::from_bytes(public_key).map_err(|_| EngineError::SignatureInvalid)?;
    key.verify_strict(message, &Signature::from_bytes(signature))
        .map_err(|_| EngineError::SignatureInvalid)
}

pub fn sign_with_seed<T: Signable>(seed: &[u8; 32], value: &T) -> Result<[u8; 64], EngineError> {
    Ok(sign_raw(seed, &signing_bytes(value)?))
}

pub fn verify_with_public<T: Signable>(
    public_key: &[u8; 32],
    value: &T,
    signature: &[u8; 64],
) -> Result<(), EngineError> {
    verify_raw(public_key, &signing_bytes(value)?, signature)
}

/// Backend-side structural and business checks. State and balance checks stay in Postgres.
pub fn validate_payment(
    payment: &Payment,
    allowance: &Allowance,
    server_now: i64,
    last_counter: u64,
    consumed_minor: u64,
) -> Result<(), EngineError> {
    signing_bytes(payment)?;
    signing_bytes(allowance)?;
    if payment.amount_minor == 0 || payment.currency != CURRENCY || allowance.currency != CURRENCY {
        return Err(EngineError::AmountInvalid);
    }
    if payment.allowance_id != allowance.allowance_id
        || payment.allowance_nonce != allowance.nonce
        || payment.sender_wallet_id != allowance.wallet_id
        || payment.sender_device_id != allowance.device_id
        || payment.sender_key_id != allowance.key_id
        || payment.allowance_hash != allowance_hash(allowance)?.to_vec()
    {
        return Err(EngineError::AllowanceMismatch);
    }
    if payment.counter <= last_counter {
        return Err(EngineError::CounterReplay);
    }
    if server_now < allowance.not_before
        || server_now >= payment.expires_at
        || server_now >= allowance.expires_at
    {
        return Err(EngineError::Expired);
    }
    let remaining = allowance
        .max_amount_minor
        .checked_sub(consumed_minor)
        .ok_or(EngineError::AllowanceExhausted)?;
    if payment.amount_minor > remaining
        || (allowance.mode == AllowanceMode::SingleUse && consumed_minor > 0)
    {
        return Err(EngineError::AllowanceExhausted);
    }
    Ok(())
}

/// Full offline payment QR: header + canonical payment, allowance and both signatures.
pub fn encode_qr(
    payment: &Payment,
    payment_signature: &[u8; 64],
    allowance: &Allowance,
    allowance_signature: &[u8; 64],
) -> Result<Vec<u8>, EngineError> {
    let envelope = Value::Array(vec![
        Value::Bytes(signing_bytes(payment)?),
        Value::Bytes(payment_signature.to_vec()),
        Value::Bytes(signing_bytes(allowance)?),
        Value::Bytes(allowance_signature.to_vec()),
    ]);
    let mut bytes = QR_HEADER.to_vec();
    ciborium::ser::into_writer(&envelope, &mut bytes).map_err(|_| EngineError::PayloadMalformed)?;
    if bytes.len() > QR_HARD_CAP {
        return Err(EngineError::PayloadMalformed);
    }
    Ok(bytes)
}

/// A decoded OFPAY1 QR: both signed objects and their signatures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrPayload {
    pub payment: Payment,
    pub payment_signature: [u8; 64],
    pub allowance: Allowance,
    pub allowance_signature: [u8; 64],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verification {
    pub tx_id: String,
    pub allowance_hash: [u8; 32],
}

fn signature_from_bytes(bytes: &[u8]) -> Result<[u8; 64], EngineError> {
    bytes.try_into().map_err(|_| EngineError::PayloadMalformed)
}

/// Decodes a domain-prefixed canonical object and rejects any non-canonical re-encoding.
pub fn decode_signed<T: DeserializeOwned + Signable>(
    bytes: &[u8],
    domain: &str,
) -> Result<T, EngineError> {
    if !bytes.starts_with(domain.as_bytes()) {
        return Err(EngineError::PayloadMalformed);
    }
    let body = &bytes[domain.len()..];
    let mut value: Value =
        ciborium::de::from_reader(&mut &body[..]).map_err(|_| EngineError::PayloadMalformed)?;
    canonicalize(&mut value);
    let decoded: T = value
        .deserialized()
        .map_err(|_| EngineError::PayloadMalformed)?;
    if decoded.schema_version() != SCHEMA_VERSION {
        return Err(EngineError::SchemaUnsupported);
    }
    if signing_bytes(&decoded)? != bytes {
        return Err(EngineError::PayloadMalformed);
    }
    Ok(decoded)
}

pub fn decode_qr(bytes: &[u8]) -> Result<QrPayload, EngineError> {
    if !bytes.starts_with(QR_HEADER) {
        return Err(EngineError::PayloadMalformed);
    }
    let mut rest = &bytes[QR_HEADER.len()..];
    let value: Value =
        ciborium::de::from_reader(&mut rest).map_err(|_| EngineError::PayloadMalformed)?;
    if !rest.is_empty() {
        return Err(EngineError::PayloadMalformed);
    }
    let items = value.as_array().ok_or(EngineError::PayloadMalformed)?;
    if items.len() != 4 {
        return Err(EngineError::PayloadMalformed);
    }
    let payment_bytes = items[0].as_bytes().ok_or(EngineError::PayloadMalformed)?;
    let payment_signature =
        signature_from_bytes(items[1].as_bytes().ok_or(EngineError::PayloadMalformed)?)?;
    let allowance_bytes = items[2].as_bytes().ok_or(EngineError::PayloadMalformed)?;
    let allowance_signature =
        signature_from_bytes(items[3].as_bytes().ok_or(EngineError::PayloadMalformed)?)?;
    Ok(QrPayload {
        payment: decode_signed(payment_bytes, PAYMENT_DOMAIN)?,
        payment_signature,
        allowance: decode_signed(allowance_bytes, ALLOWANCE_DOMAIN)?,
        allowance_signature,
    })
}

/// A decoded wallet-identification QR: the signed [`WalletIdQr`] and the
/// recipient device's signature over it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletIdPayload {
    pub wallet: WalletIdQr,
    pub signature: [u8; 64],
}

/// Wallet-identification QR: header + canonical wallet object and its signature.
/// The signature binds the wallet, device, key id and expiry so a raw UUID card
/// cannot be forged or replayed past `expires_at`.
pub fn encode_wallet_id_qr(
    wallet: &WalletIdQr,
    signature: &[u8; 64],
) -> Result<Vec<u8>, EngineError> {
    let envelope = Value::Array(vec![
        Value::Bytes(signing_bytes(wallet)?),
        Value::Bytes(signature.to_vec()),
    ]);
    let mut bytes = WALLET_QR_HEADER.to_vec();
    ciborium::ser::into_writer(&envelope, &mut bytes).map_err(|_| EngineError::PayloadMalformed)?;
    if bytes.len() > QR_HARD_CAP {
        return Err(EngineError::PayloadMalformed);
    }
    Ok(bytes)
}

/// Decodes a wallet-identification QR without verifying it. A sender may use the
/// preview to fill the recipient field while online; use [`verify_wallet_id_qr`]
/// with the recipient's device key before trusting it offline.
pub fn decode_wallet_id_qr(bytes: &[u8]) -> Result<WalletIdPayload, EngineError> {
    if !bytes.starts_with(WALLET_QR_HEADER) {
        return Err(EngineError::PayloadMalformed);
    }
    let mut rest = &bytes[WALLET_QR_HEADER.len()..];
    let value: Value =
        ciborium::de::from_reader(&mut rest).map_err(|_| EngineError::PayloadMalformed)?;
    if !rest.is_empty() {
        return Err(EngineError::PayloadMalformed);
    }
    let items = value.as_array().ok_or(EngineError::PayloadMalformed)?;
    if items.len() != 2 {
        return Err(EngineError::PayloadMalformed);
    }
    let wallet_bytes = items[0].as_bytes().ok_or(EngineError::PayloadMalformed)?;
    let signature =
        signature_from_bytes(items[1].as_bytes().ok_or(EngineError::PayloadMalformed)?)?;
    Ok(WalletIdPayload {
        wallet: decode_signed(wallet_bytes, WALLET_ID_DOMAIN)?,
        signature,
    })
}

/// Verifies a wallet-identification QR against the recipient device's Ed25519
/// key, including the `key_id` binding, and rejects cards at or past
/// `expires_at` (`expires_at <= server_now`).
pub fn verify_wallet_id_qr(
    payload: &WalletIdPayload,
    device_public: &[u8; 32],
    server_now: i64,
) -> Result<(), EngineError> {
    verify_with_public(device_public, &payload.wallet, &payload.signature)?;
    if payload.wallet.key_id != key_id(device_public).to_vec() {
        return Err(EngineError::AllowanceMismatch);
    }
    if payload.wallet.expires_at <= server_now {
        return Err(EngineError::Expired);
    }
    Ok(())
}

/// Offline verification performed by the recipient before showing LOCALLY_VERIFIED.
/// `local_now` is advisory: the backend is the only authority for expiry.
pub fn verify_qr(
    qr: &QrPayload,
    issuer_public: &[u8; 32],
    sender_public: &[u8; 32],
    local_now: i64,
    chain_context: &str,
) -> Result<Verification, EngineError> {
    verify_with_public(issuer_public, &qr.allowance, &qr.allowance_signature)?;
    verify_with_public(sender_public, &qr.payment, &qr.payment_signature)?;

    let expected_key = key_id(sender_public).to_vec();
    if qr.allowance.issuer_key_id != key_id(issuer_public).to_vec()
        || qr.allowance.key_id != expected_key
        || qr.payment.sender_key_id != expected_key
    {
        return Err(EngineError::AllowanceMismatch);
    }
    if qr.payment.sender_device_id != qr.allowance.device_id
        || qr.payment.sender_wallet_id != qr.allowance.wallet_id
        || qr.payment.allowance_id != qr.allowance.allowance_id
        || qr.payment.allowance_nonce != qr.allowance.nonce
    {
        return Err(EngineError::AllowanceMismatch);
    }
    let hash = allowance_hash(&qr.allowance)?;
    if qr.payment.allowance_hash != hash.to_vec() {
        return Err(EngineError::AllowanceMismatch);
    }
    if qr.payment.amount_minor == 0
        || qr.payment.amount_minor > qr.allowance.max_amount_minor
        || qr.payment.currency != CURRENCY
        || qr.allowance.currency != CURRENCY
    {
        return Err(EngineError::AmountInvalid);
    }
    if qr.payment.chain_context != chain_context {
        return Err(EngineError::PayloadMalformed);
    }
    // `local_now == 0` disables the advisory local-clock window check for
    // callers that authenticate before consulting server state (`sync.rs`).
    if local_now != 0 && local_now < qr.allowance.not_before {
        return Err(EngineError::Expired);
    }
    if local_now >= qr.payment.expires_at || local_now >= qr.allowance.expires_at {
        return Err(EngineError::Expired);
    }
    Ok(Verification {
        tx_id: tx_id(&qr.payment)?,
        allowance_hash: hash,
    })
}

/// Backend preflight check for a submitted transaction id (POST /transactions/verify).
pub fn check_tx_id(payment: &Payment, submitted: &str) -> Result<(), EngineError> {
    if tx_id(payment)? != submitted {
        return Err(EngineError::TxIdMismatch);
    }
    Ok(())
}
