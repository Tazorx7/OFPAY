//! RFC 8032 §7.1 known-answer tests plus key-lifecycle guarantees.
//!
//! The mobile app signs `signing_bytes` with the platform's Ed25519 key, so the
//! engine must be bit-for-bit RFC 8032 compatible for those signatures to
//! verify. These vectors pin `sign_raw`/`verify_raw`/`public_key_from_seed` to
//! the standard, independent of the engine's domain/CBOR layer.

use payment_engine as engine;

struct Kat {
    name: &'static str,
    seed: &'static str,
    public: &'static str,
    message: &'static str,
    signature: &'static str,
}

const KATS: &[Kat] = &[
    Kat {
        name: "TEST 1 (empty message)",
        seed: "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
        public: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
        message: "",
        signature: "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
    },
    Kat {
        name: "TEST 2 (one byte)",
        seed: "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
        public: "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
        message: "72",
        signature: "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
    },
    Kat {
        name: "TEST 3 (two bytes)",
        seed: "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
        public: "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
        message: "af82",
        signature: "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
    },
];

fn h32(s: &str) -> [u8; 32] {
    hex::decode(s).unwrap().try_into().unwrap()
}

fn h64(s: &str) -> [u8; 64] {
    hex::decode(s).unwrap().try_into().unwrap()
}

#[test]
fn rfc8032_public_key_and_signature_vectors() {
    for k in KATS {
        let seed = h32(k.seed);
        let public = h32(k.public);
        let message = hex::decode(k.message).unwrap();
        let signature = h64(k.signature);

        assert_eq!(
            engine::public_key_from_seed(&seed),
            public,
            "{}: derived public key",
            k.name
        );
        assert_eq!(
            engine::sign_raw(&seed, &message),
            signature,
            "{}: signature",
            k.name
        );
        engine::verify_raw(&public, &message, &signature)
            .unwrap_or_else(|e| panic!("{}: verify failed: {e:?}", k.name));
    }
}

#[test]
fn rfc8032_verification_rejects_tampering_and_wrong_key() {
    let k = &KATS[0];
    let public = h32(k.public);
    let message = hex::decode(k.message).unwrap();
    let signature = h64(k.signature);

    let mut tampered = signature;
    tampered[0] ^= 0x01;
    assert_eq!(
        engine::verify_raw(&public, &message, &tampered),
        Err(engine::EngineError::SignatureInvalid)
    );

    // A different (but valid) public key must not verify another key's signature.
    let other_public = h32(KATS[1].public);
    assert_eq!(
        engine::verify_raw(&other_public, &message, &signature),
        Err(engine::EngineError::SignatureInvalid)
    );
}

#[test]
fn domain_signing_matches_raw_signing_over_signing_bytes() {
    // Connects the RFC-pinned primitive to the production path: seed + domain
    // bytes must equal the existing signed fixture.
    let sample = engine::vectors::sample();
    let bytes = engine::signing_bytes(&sample.payment).unwrap();
    let via_domain =
        engine::sign_with_seed(&engine::vectors::DEVICE_SEED, &sample.payment).unwrap();

    assert_eq!(
        via_domain,
        engine::sign_raw(&engine::vectors::DEVICE_SEED, &bytes)
    );
    assert_eq!(via_domain, sample.payment_signature);
    engine::verify_with_public(
        &engine::vectors::device_public(),
        &sample.payment,
        &sample.payment_signature,
    )
    .expect("committed payment signature verifies");
}

#[test]
fn signing_key_zeroizes_on_drop() {
    // Compile-time guarantee that the secret key material is wiped when the
    // engine drops a SigningKey (ed25519-dalek default `zeroize` feature).
    fn assert_zeroize_on_drop<T: zeroize::ZeroizeOnDrop>() {}
    assert_zeroize_on_drop::<ed25519_dalek::SigningKey>();
}
