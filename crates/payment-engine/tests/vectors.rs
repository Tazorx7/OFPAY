use payment_engine::{vectors, EngineError, QR_HARD_CAP, QR_TARGET_BYTES};

#[test]
fn checked_in_vectors_match_generator() {
    let committed = std::fs::read_to_string("../../tests/vectors/v1/vectors.json")
        .expect("checked-in v1 vectors; run cargo run -p payment-engine --bin generate-vectors");
    assert_eq!(
        vectors::generate_json(),
        committed,
        "canonical encoding drifted; regenerate vectors"
    );
}

#[test]
fn qr_payload_meets_prd_size_budget() {
    let sample = vectors::sample();
    assert!(
        sample.qr.len() <= QR_TARGET_BYTES,
        "QR payload is {} bytes (target {}, hard cap {})",
        sample.qr.len(),
        QR_TARGET_BYTES,
        QR_HARD_CAP
    );
    assert_eq!(&sample.qr[..6], payment_engine::QR_HEADER);
}

#[test]
fn negative_cases_map_to_api_codes() {
    let sample = vectors::sample();
    let public = vectors::device_public();

    let mut tampered = sample.payment.clone();
    tampered.recipient_wallet_id[0] ^= 0xff;
    assert_eq!(
        payment_engine::verify_with_public(&public, &tampered, &sample.payment_signature)
            .unwrap_err()
            .api_code(),
        "SIGNATURE_INVALID"
    );

    let mut bad_version = sample.payment.clone();
    bad_version.schema_version = 2;
    assert_eq!(
        payment_engine::signing_bytes(&bad_version)
            .unwrap_err()
            .api_code(),
        "SCHEMA_UNSUPPORTED"
    );

    let replay = payment_engine::validate_payment(
        &sample.payment,
        &sample.allowance,
        1_700_000_000,
        sample.payment.counter,
        0,
    )
    .unwrap_err();
    assert_eq!(replay, EngineError::CounterReplay);

    let expired = payment_engine::validate_payment(
        &sample.payment,
        &sample.allowance,
        sample.allowance.expires_at,
        0,
        0,
    )
    .unwrap_err();
    assert_eq!(expired, EngineError::Expired);

    let exhausted = payment_engine::validate_payment(
        &sample.payment,
        &sample.allowance,
        1_700_000_000,
        0,
        sample.allowance.max_amount_minor,
    )
    .unwrap_err();
    assert_eq!(exhausted, EngineError::AllowanceExhausted);

    let mut zero = sample.payment.clone();
    zero.amount_minor = 0;
    assert_eq!(
        payment_engine::validate_payment(&zero, &sample.allowance, 1_700_000_000, 0, 0)
            .unwrap_err()
            .api_code(),
        "AMOUNT_INVALID"
    );
}

#[test]
fn decoded_vector_qr_verifies_offline() {
    let raw = std::fs::read_to_string("../../tests/vectors/v1/vectors.json").unwrap();
    let json: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let hex = json["payment_qr"]["hex"].as_str().unwrap();
    let qr = payment_engine::decode_qr(&hex::decode(hex).unwrap()).unwrap();
    let verified = payment_engine::verify_qr(
        &qr,
        &vectors::issuer_public(),
        &vectors::device_public(),
        1_700_000_000,
        "ofpay-devnet",
    )
    .unwrap();
    assert_eq!(verified.tx_id, json["payment"]["tx_id"].as_str().unwrap());
    assert_eq!(
        payment_engine::check_tx_id(&qr.payment, &verified.tx_id),
        Ok(())
    );
}

#[test]
fn offline_verification_rejects_tampering_and_wrong_context() {
    let sample = vectors::sample();
    let qr = payment_engine::decode_qr(&sample.qr).unwrap();

    let wrong_issuer = payment_engine::verify_qr(
        &qr,
        &vectors::device_public(),
        &vectors::device_public(),
        1_700_000_000,
        "ofpay-devnet",
    )
    .unwrap_err();
    assert_eq!(wrong_issuer.api_code(), "SIGNATURE_INVALID");

    let wrong_chain = payment_engine::verify_qr(
        &qr,
        &vectors::issuer_public(),
        &vectors::device_public(),
        1_700_000_000,
        "another-network",
    )
    .unwrap_err();
    assert_eq!(wrong_chain.api_code(), "PAYLOAD_MALFORMED");

    let mut bytes = sample.qr.clone();
    bytes[3] ^= 0xff; // break the OFPAY1 header
    assert_eq!(
        payment_engine::decode_qr(&bytes).unwrap_err().api_code(),
        "PAYLOAD_MALFORMED"
    );

    assert_eq!(
        payment_engine::check_tx_id(&qr.payment, "wrong-id")
            .unwrap_err()
            .api_code(),
        "TX_ID_MISMATCH"
    );
}

#[test]
fn signatures_and_key_ids_are_stable() {
    let sample = vectors::sample();
    assert!(payment_engine::verify_with_public(
        &vectors::issuer_public(),
        &sample.allowance,
        &sample.allowance_signature
    )
    .is_ok());
    assert!(payment_engine::verify_with_public(
        &vectors::device_public(),
        &sample.payment,
        &sample.payment_signature
    )
    .is_ok());
    assert_eq!(payment_engine::key_id(&vectors::device_public()).len(), 8);
    assert_eq!(payment_engine::tx_id(&sample.payment).unwrap().len(), 64);
}

#[test]
fn wallet_id_qr_round_trips_and_binds_the_key() {
    let sample = vectors::sample();
    let recipient_public = payment_engine::public_key_from_seed(&vectors::RECIPIENT_SEED);

    let qr = payment_engine::encode_wallet_id_qr(&sample.wallet_id, &sample.wallet_id_signature)
        .expect("encode wallet id");
    assert!(qr.starts_with(payment_engine::WALLET_QR_HEADER));

    let payload = payment_engine::decode_wallet_id_qr(&qr).expect("decode wallet id");
    assert_eq!(payload.wallet, sample.wallet_id);
    assert_eq!(payload.signature, sample.wallet_id_signature);
    payment_engine::verify_wallet_id_qr(&payload, &recipient_public, 1_700_000_000)
        .expect("verify wallet id");

    let mut tampered = payload.clone();
    tampered.wallet.expires_at += 1;
    assert_eq!(
        payment_engine::verify_wallet_id_qr(&tampered, &recipient_public, 1_700_000_000)
            .unwrap_err()
            .api_code(),
        "SIGNATURE_INVALID"
    );

    let mut wrong_header = qr.clone();
    wrong_header[0] ^= 0xff;
    assert_eq!(
        payment_engine::decode_wallet_id_qr(&wrong_header)
            .unwrap_err()
            .api_code(),
        "PAYLOAD_MALFORMED"
    );
}

#[test]
fn wallet_id_qr_enforces_expiry_boundary() {
    let sample = vectors::sample_without_qr();
    let recipient_public = payment_engine::public_key_from_seed(&vectors::RECIPIENT_SEED);
    let qr = payment_engine::encode_wallet_id_qr(&sample.wallet_id, &sample.wallet_id_signature)
        .expect("encode wallet id");
    let payload = payment_engine::decode_wallet_id_qr(&qr).expect("decode wallet id");
    let expires_at = payload.wallet.expires_at;

    payment_engine::verify_wallet_id_qr(&payload, &recipient_public, expires_at - 1)
        .expect("card valid one second before expiry");
    assert_eq!(
        payment_engine::verify_wallet_id_qr(&payload, &recipient_public, expires_at).unwrap_err(),
        payment_engine::EngineError::Expired
    );
    assert_eq!(
        payment_engine::verify_wallet_id_qr(&payload, &recipient_public, expires_at + 1)
            .unwrap_err(),
        payment_engine::EngineError::Expired
    );
}

#[test]
fn validate_payment_rejects_wrong_sender_bindings() {
    let sample = vectors::sample();
    let mutations: [fn(&mut payment_engine::Payment); 3] = [
        |p| p.sender_wallet_id = vec![0xaa; 16],
        |p| p.sender_device_id = vec![0xaa; 16],
        |p| p.sender_key_id = vec![0xaa; 8],
    ];
    for mutate in mutations {
        let mut payment = sample.payment.clone();
        mutate(&mut payment);
        assert_eq!(
            payment_engine::validate_payment(&payment, &sample.allowance, 1_700_000_000, 0, 0)
                .unwrap_err(),
            payment_engine::EngineError::AllowanceMismatch
        );
    }
}

#[test]
fn validate_payment_and_verify_qr_enforce_not_before() {
    let sample = vectors::sample();
    let early = sample.allowance.not_before - 1;

    assert_eq!(
        payment_engine::validate_payment(&sample.payment, &sample.allowance, early, 0, 0)
            .unwrap_err(),
        payment_engine::EngineError::Expired
    );
    assert!(payment_engine::validate_payment(
        &sample.payment,
        &sample.allowance,
        sample.allowance.not_before,
        0,
        0
    )
    .is_ok());

    let qr = payment_engine::decode_qr(&sample.qr).unwrap();
    assert_eq!(
        payment_engine::verify_qr(
            &qr,
            &vectors::issuer_public(),
            &vectors::device_public(),
            early,
            "ofpay-devnet",
        )
        .unwrap_err(),
        payment_engine::EngineError::Expired
    );
    assert!(payment_engine::verify_qr(
        &qr,
        &vectors::issuer_public(),
        &vectors::device_public(),
        sample.allowance.not_before,
        "ofpay-devnet",
    )
    .is_ok());
}

#[test]
fn verify_qr_binds_allowance_issuer_key_id() {
    let sample = vectors::sample_without_qr();
    let issuer_public = vectors::issuer_public();
    let device_public = vectors::device_public();

    let mut allowance = sample.allowance.clone();
    allowance.issuer_key_id = payment_engine::key_id(&device_public).to_vec();
    let allowance_signature =
        payment_engine::sign_with_seed(&vectors::ISSUER_SEED, &allowance).unwrap();

    let mut payment = sample.payment.clone();
    payment.allowance_hash = payment_engine::allowance_hash(&allowance).unwrap().to_vec();
    let payment_signature =
        payment_engine::sign_with_seed(&vectors::DEVICE_SEED, &payment).unwrap();

    let encoded = payment_engine::encode_qr(
        &payment,
        &payment_signature,
        &allowance,
        &allowance_signature,
    )
    .unwrap();
    let qr = payment_engine::decode_qr(&encoded).unwrap();
    assert_eq!(
        payment_engine::verify_qr(
            &qr,
            &issuer_public,
            &device_public,
            1_700_000_000,
            "ofpay-devnet",
        )
        .unwrap_err(),
        payment_engine::EngineError::AllowanceMismatch
    );
}

#[test]
fn qr_decoders_reject_trailing_bytes() {
    let sample = vectors::sample();
    let mut payment_qr = sample.qr.clone();
    payment_qr.push(0x00);
    assert_eq!(
        payment_engine::decode_qr(&payment_qr).unwrap_err(),
        payment_engine::EngineError::PayloadMalformed
    );

    let wallet_qr =
        payment_engine::encode_wallet_id_qr(&sample.wallet_id, &sample.wallet_id_signature)
            .expect("encode wallet id");
    let mut trailing = wallet_qr.clone();
    trailing.push(0x00);
    assert_eq!(
        payment_engine::decode_wallet_id_qr(&trailing).unwrap_err(),
        payment_engine::EngineError::PayloadMalformed
    );
}

#[test]
fn wallet_id_qr_encoding_rejects_oversized_cards() {
    let sample = vectors::sample_without_qr();
    let mut oversized = sample.wallet_id.clone();
    oversized.wallet_id = vec![0xaa; payment_engine::QR_HARD_CAP];
    assert_eq!(
        payment_engine::encode_wallet_id_qr(&oversized, &sample.wallet_id_signature).unwrap_err(),
        payment_engine::EngineError::PayloadMalformed
    );
}

#[test]
fn signing_rejects_16_byte_nonces() {
    let sample = vectors::sample_without_qr();

    let mut allowance = sample.allowance.clone();
    allowance.nonce = vec![0xb2; 16];
    assert_eq!(
        payment_engine::signing_bytes(&allowance).unwrap_err(),
        payment_engine::EngineError::PayloadMalformed
    );

    let mut payment = sample.payment.clone();
    payment.allowance_nonce = vec![0xb2; 16];
    assert_eq!(
        payment_engine::signing_bytes(&payment).unwrap_err(),
        payment_engine::EngineError::PayloadMalformed
    );
}
