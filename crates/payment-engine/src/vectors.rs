//! Deterministic v1 fixtures shared by engine, backend and mobile tests.
//! Regenerate with: cargo run -p payment-engine --bin generate-vectors

use crate::*;
use serde::Serialize;

pub const ISSUER_SEED: [u8; 32] = [0x11; 32];
pub const DEVICE_SEED: [u8; 32] = [0x22; 32];
pub const RECIPIENT_SEED: [u8; 32] = [0x33; 32];

const SERVER_NOW: i64 = 1_700_000_000;

#[derive(Serialize)]
pub struct Vectors {
    pub schema_version: u16,
    pub test_keys: TestKeys,
    pub allowance: Signed,
    pub payment: PaymentFixture,
    pub wallet_id: Signed,
    pub challenge: Signed,
    pub payment_qr: QrFixture,
    pub negative_cases: Vec<NegativeCase>,
}

#[derive(Serialize)]
pub struct TestKeys {
    pub issuer_seed_hex: String,
    pub device_seed_hex: String,
    pub recipient_seed_hex: String,
    pub issuer_public_hex: String,
    pub device_public_hex: String,
}

#[derive(Serialize)]
pub struct Signed {
    pub canonical_hex: String,
    pub signature_hex: String,
}

#[derive(Serialize)]
pub struct PaymentFixture {
    pub canonical_hex: String,
    pub signature_hex: String,
    pub tx_id: String,
}

#[derive(Serialize)]
pub struct QrFixture {
    pub header: String,
    pub bytes: usize,
    pub hex: String,
}

#[derive(Serialize)]
pub struct NegativeCase {
    pub name: &'static str,
    pub expected_api_code: &'static str,
}

pub struct Sample {
    pub allowance: Allowance,
    pub allowance_signature: [u8; 64],
    pub payment: Payment,
    pub payment_signature: [u8; 64],
    pub wallet_id: WalletIdQr,
    pub wallet_id_signature: [u8; 64],
    pub challenge: Challenge,
    pub challenge_signature: [u8; 64],
    pub qr: Vec<u8>,
}

pub fn issuer_public() -> [u8; 32] {
    SigningKey::from_bytes(&ISSUER_SEED)
        .verifying_key()
        .to_bytes()
}

pub fn device_public() -> [u8; 32] {
    SigningKey::from_bytes(&DEVICE_SEED)
        .verifying_key()
        .to_bytes()
}

fn id(byte: u8) -> Vec<u8> {
    vec![byte; 16]
}

/// Representative GH₵30 payment used for the PRD §15 QR-size metric.
fn sample_parts() -> Sample {
    let issuer = SigningKey::from_bytes(&ISSUER_SEED)
        .verifying_key()
        .to_bytes();
    let device = device_public();

    let allowance = Allowance {
        schema_version: SCHEMA_VERSION,
        issuer_key_id: key_id(&issuer).to_vec(),
        allowance_id: id(0xa1),
        nonce: vec![0xb2; 32],
        wallet_id: id(0xc3),
        device_id: id(0xd4),
        key_id: key_id(&device).to_vec(),
        max_amount_minor: 10_000,
        currency: CURRENCY.to_string(),
        not_before: SERVER_NOW - 60,
        expires_at: SERVER_NOW + 3_600,
        mode: AllowanceMode::MultiSpend,
    };
    let allowance_signature = sign_with_seed(&ISSUER_SEED, &allowance).expect("sign allowance");

    let mut payment = Payment {
        schema_version: SCHEMA_VERSION,
        allowance_id: allowance.allowance_id.clone(),
        allowance_nonce: allowance.nonce.clone(),
        allowance_hash: vec![0; 32],
        sender_wallet_id: allowance.wallet_id.clone(),
        sender_device_id: allowance.device_id.clone(),
        sender_key_id: allowance.key_id.clone(),
        recipient_wallet_id: id(0xe5),
        amount_minor: 3_000,
        currency: CURRENCY.to_string(),
        counter: 7,
        created_at_device: SERVER_NOW,
        expires_at: SERVER_NOW + 1_800,
        chain_context: "ofpay-devnet".to_string(),
    };
    payment.allowance_hash = allowance_hash(&allowance).expect("allowance hash").to_vec();
    let payment_signature = sign_with_seed(&DEVICE_SEED, &payment).expect("sign payment");

    let wallet_id = WalletIdQr {
        schema_version: SCHEMA_VERSION,
        wallet_id: id(0xe5),
        device_id: id(0xf6),
        key_id: key_id(
            &SigningKey::from_bytes(&RECIPIENT_SEED)
                .verifying_key()
                .to_bytes(),
        )
        .to_vec(),
        expires_at: SERVER_NOW + 300,
    };
    let wallet_id_signature = sign_with_seed(&RECIPIENT_SEED, &wallet_id).expect("sign wallet id");

    let challenge = Challenge {
        schema_version: SCHEMA_VERSION,
        user_id: id(0x01),
        device_id: id(0xd4),
        public_key: device.to_vec(),
        challenge: vec![0x5a; 32],
    };
    let challenge_signature = sign_with_seed(&DEVICE_SEED, &challenge).expect("sign challenge");

    Sample {
        allowance,
        allowance_signature,
        payment,
        payment_signature,
        wallet_id,
        wallet_id_signature,
        challenge,
        challenge_signature,
        qr: Vec::new(),
    }
}

pub fn sample_without_qr() -> Sample {
    sample_parts()
}

pub fn sample() -> Sample {
    let mut s = sample_parts();
    s.qr = encode_qr(
        &s.payment,
        &s.payment_signature,
        &s.allowance,
        &s.allowance_signature,
    )
    .expect("encode qr");
    s
}

pub fn generate() -> Vectors {
    let s = sample();
    Vectors {
        schema_version: SCHEMA_VERSION,
        test_keys: TestKeys {
            issuer_seed_hex: hex::encode(ISSUER_SEED),
            device_seed_hex: hex::encode(DEVICE_SEED),
            recipient_seed_hex: hex::encode(RECIPIENT_SEED),
            issuer_public_hex: hex::encode(issuer_public()),
            device_public_hex: hex::encode(device_public()),
        },
        allowance: Signed {
            canonical_hex: hex::encode(signing_bytes(&s.allowance).unwrap()),
            signature_hex: hex::encode(s.allowance_signature),
        },
        payment: PaymentFixture {
            canonical_hex: hex::encode(signing_bytes(&s.payment).unwrap()),
            signature_hex: hex::encode(s.payment_signature),
            tx_id: tx_id(&s.payment).unwrap(),
        },
        wallet_id: Signed {
            canonical_hex: hex::encode(signing_bytes(&s.wallet_id).unwrap()),
            signature_hex: hex::encode(s.wallet_id_signature),
        },
        challenge: Signed {
            canonical_hex: hex::encode(signing_bytes(&s.challenge).unwrap()),
            signature_hex: hex::encode(s.challenge_signature),
        },
        payment_qr: QrFixture {
            header: String::from_utf8(QR_HEADER.to_vec()).unwrap(),
            bytes: s.qr.len(),
            hex: hex::encode(&s.qr),
        },
        negative_cases: vec![
            NegativeCase {
                name: "tampered_recipient",
                expected_api_code: "SIGNATURE_INVALID",
            },
            NegativeCase {
                name: "unknown_schema_version",
                expected_api_code: "SCHEMA_UNSUPPORTED",
            },
            NegativeCase {
                name: "counter_replay",
                expected_api_code: "COUNTER_REPLAY",
            },
            NegativeCase {
                name: "expired_allowance",
                expected_api_code: "EXPIRED",
            },
            NegativeCase {
                name: "allowance_exhausted",
                expected_api_code: "ALLOWANCE_EXHAUSTED",
            },
            NegativeCase {
                name: "zero_amount",
                expected_api_code: "AMOUNT_INVALID",
            },
        ],
    }
}

pub fn generate_json() -> String {
    format!("{}\n", serde_json::to_string_pretty(&generate()).unwrap())
}
