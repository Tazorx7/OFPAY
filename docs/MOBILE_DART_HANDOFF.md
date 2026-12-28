# Mobile (Dart) handoff — wire the engine + API surface

Status: **Done.** Rust/API surface, Dart wiring and the device signer's Ed25519
primitive are all in place (see `docs/FFI.md` §5.5–§5.7, §7 and `docs/API.md` §3.1).
Everything below is `[x]`; nothing in this document is open. Verified with a real
toolchain (Flutter 3.50.2 stable / Dart 3.14.2 locally; CI pins **Flutter 3.47.5** in
`.github/workflows/ci.yml`, which is the team baseline):

```
dart format --output=none --set-exit-if-changed .   # clean
flutter analyze                                     # No issues found
flutter test                                        # Dart suite (FFI tests run with OFPAY_ENGINE_LIB)
```

The deferred Rust symbol in §F is implemented (`ofpay_verify_wallet_id_qr`), and §B now
uses a real Ed25519 primitive whose output is byte-identical to the Rust engine's
signatures over the engine's own canonical signing bytes.

Ground rules:

- The engine is the **only** owner of canonical CBOR, domain separation, hashing and
  signing. Do not reimplement any of that in Dart — call the symbols below.
- Money is integer **pesewas** (`amount_minor` / `max_amount_minor`), never floats.
- RFC 3339 in JSON envelopes; `int64` Unix **seconds** inside signed payloads.
- ABI stays **2**; `supportedAbi == 2` and the `ofpay_abi_version()` check already pass.
- The private seed stays in device secure storage (`flutter_secure_storage`, app-process
  signer). It is never passed over FFI or logged.

---

## A. Bind the 5 engine symbols (missing in `lib/engine/bindings.dart` + `pay_engine.dart`)

Done: `bindings.dart` binds all of these (17 symbols total) and `pay_engine.dart` has a
typed wrapper for each (`keyId`, `challengeSigningBytesHex`, `walletIdSigningBytesHex`,
`encodeWalletIdQrHex`, `decodeWalletIdQr`, `verifyWalletIdQr`).

| Symbol | Input | Output | Notes |
| --- | --- | --- | --- |
| `ofpay_key_id` | JSON `{ "public_key": "<hex 32 B>" }` | `{ "key_id_hex": "<hex 8 B>" }` | Same `key_id` the API stores/checks on enrolment. |
| `ofpay_challenge_signing_bytes` | JSON `<Challenge>` (below) | `{ "signing_bytes_hex": "…" }` | The `ofpay/challenge/v1` bytes to sign for enrolment/rotation. |
| `ofpay_wallet_id_signing_bytes` | JSON `<WalletId>` (below) | `{ "signing_bytes_hex": "…" }` | The `ofpay/wallet-id/v1` bytes the recipient signs for a wallet card. |
| `ofpay_encode_wallet_id_qr` | JSON `<WalletId>` + `"signature_hex": "<hex 64 B>"` | `{ "qr_hex": "…" }` | Produces an `OFPAYW1` card (hex of the QR bytes). |
| `ofpay_decode_wallet_id_qr` | **raw hex string** (not JSON) | `{ "wallet_id_hex","device_id_hex","key_id_hex","expires_at" }` | Preview only — no signature check. See §F for verification. |

`Challenge` JSON:
```json
{ "schema_version": 1, "user_id": "<hex 16 B>", "device_id": "<hex 16 B>",
  "public_key": "<hex 32 B>", "challenge": "<hex 32 B>" }
```
`WalletId` JSON:
```json
{ "schema_version": 1, "wallet_id": "<hex 16 B>", "device_id": "<hex 16 B>",
  "key_id": "<hex 8 B>", "expires_at": 1700000300 }
```
Reference for all input shapes/lengths: `docs/FFI.md` §5.6, §7. `decode_qr`,
`decode_wallet_id_qr` take a **plain string**; everything else takes a JSON object
(use the existing `_json` vs `_plainJson` helpers).

---

## B. Native signer (§2.3) — `lib/core/ed25519.dart` + `lib/services/device_signer.dart`

**Done.** The primitive is real Ed25519, implemented with `package:cryptography`
(`Ed25519()`, pure Dart — no platform channels), isolated in `lib/core/ed25519.dart`:

- `generateEd25519Seed()` — 32 bytes from `Random.secure()`;
- `ed25519PublicKeyFromSeed(seed)` — the real 32-byte public key;
- `ed25519Sign(seed, message)` — the real 64-byte signature over exactly `message`.

`DeviceSigner` keeps the same seam (`isEnrolled` / `markEnrolled(keyIdHex)`,
32-byte `publicKeyHex`, `sign(Uint8List bytes) -> 64-byte hex`) and the same call
sites, which already hand it the exact bytes from
`ofpay_challenge_signing_bytes` / `ofpay_payment_signing_bytes` /
`ofpay_wallet_id_signing_bytes`. The 32-byte seed lives only in
`flutter_secure_storage` (`ofpay_device_seed`) and is never passed over FFI; a
stored seed of the wrong length is discarded rather than used. The old
deterministic placeholders (`_generateSeed` = `(i*7+13)%256`, FNV-ish fake
signature) are gone.

Correctness is pinned twice:

- `test/ed25519_test.dart` — the three RFC 8032 §7.1 vectors (the same vectors
  `crates/payment-engine/tests/rfc8032.rs` uses for the Rust side).
- `test/engine_vector_signature_test.dart` — replays the committed
  `tests/vectors/v1/vectors.json`: it derives the committed device/issuer public
  keys from the committed seeds, then reproduces the engine's own
  `signature_hex` for allowance (issuer key), payment (device key), wallet card
  (recipient key) and enrolment challenge, over the engine's
  `canonical_hex`. Same seeds + same bytes ⇒ same 64 bytes as Rust, so a device
  key generated in Dart verifies in the engine.

If key isolation later needs to move into the platform (Android Keystore /
iOS Secure Enclave), only `lib/core/ed25519.dart` changes; the seam, storage keys
and call sites stay put. Note the trade-off of the current choice: the seed is
readable by the app process while signing (as it must be for any in-process
signer), which is weaker than a hardware-backed key that never leaves the
Keystore.

---

## C. Enrolment — `lib/state/wallet_state.dart` `enrolDevice()`

Current code calls the **wrong** engine functions and sends a fake key. Fix:

- [x] `ofpay_challenge_signing_bytes(challenge)` — **not** `paymentSigningBytes(...)`.
- [x] `key_id = ofpay_key_id({public_key: <signer pubkey hex>})` — **not**
      `allowanceHash(...)` with fabricated fields.
- [x] `public_key_b64` = base64 of the signer's real 32-byte public key
      (`hexToBase64(signer.publicKeyHex)`), now backed by the real Ed25519 key (§B).
- [x] `proof_b64` = base64 of the real Ed25519 signature over the challenge bytes
      (signs `hexToBytes(signing_bytes_hex)` with the §B primitive).
- [x] `user_id` (from auth response) and `device_id` (client UUID v4) must be
      **UUID → 16-byte hex** before going into the Challenge JSON. `Challenge` uses
      `hex_exact(…,16)`, so a dashed UUID string will be rejected.
- [x] `challenge` from `GET /devices/challenge` is **standard base64 of 32 bytes** →
      decode to bytes → hex for the JSON.

---

## D. Payment + allowance build — `lib/state/wallet_state.dart`

The maps already use the correct field names (`PaymentDto` / `AllowanceDto` in
`docs/FFI.md` §7), but the values are placeholders. Populate real values:

- [x] `chain_context` — read from `GET /config/keys` `.chain_context` (do **not**
      hardcode `"ofpay-devnet"`, here or in `verifyIncomingPayment`).
- [x] `issuer_key_id` (hex 8 B) — from the allowance response.
- [x] `allowance_id`, `wallet_id`, `device_id` (hex 16 B) — hex of the real UUIDs
      (**not** `.padRight(32,'0').substring(0,32)` string hacks).
- [x] `nonce` (hex 32 B) — allowance `nonce` is **base64** in the API → decode → hex.
- [x] `key_id` / `sender_key_id` (hex 8 B) — from `ofpay_key_id`.
- [x] `allowance_hash` (hex 32 B) — from `ofpay_allowance_hash` (or as returned), computed
      over the **same** allowance fields the server signed.
- [x] allowance signature — use the real `signature_b64` from the allowance response
      (base64 → 64 bytes → hex) as `allowance_signature_hex` in `ofpay_encode_qr`; drop
      `"issuer_sig_placeholder"`.
- [x] payment signature — native `sign(ofpay_payment_signing_bytes(...))`, then feed the
      64-byte hex to `ofpay_encode_qr(payment, payment_signature_hex, allowance,
      allowance_signature_hex)`.
- [x] Byte lengths: `allowance_id 16`, `allowance_nonce 32`, `allowance_hash 32`,
      `sender_wallet_id 16`, `sender_device_id 16`, `sender_key_id 8`,
      `recipient_wallet_id 16` (all hex). See `docs/FFI.md` §7 tables.

---

## E. API response shapes to consume

- `GET /config/keys` → `data = { "keys": [ { "key_id", "public_key_b64", "algorithm" } ],
  "chain_context": "…" }`. **Current `ConfigKeysResponse` is wrong** — it expects
  `keys: List<String>` and a `key_ids` field that does not exist. Fix the model:
  `keys` is a list of objects (`key_id` + `public_key_b64`, base64 Ed25519 key), and add
  `chainContext`. `wallet_service.getIssuerKeys()` must return the objects, not strings.
- `POST /allowances` / `GET /allowances/active` → `AllowanceResponse`:
  `{ allowance_id (uuid), nonce (b64 32B), max_amount_minor, consumed_minor, mode,
  not_before, expires_at, signature_b64, issuer_key_id (hex 8B) }`.
- `GET /devices/keys/{key_id}` (**new**) → `data = { key_id, device_id,
  public_key_b64, status, valid_from, valid_to }`; `404` when unknown. Add a service
  method + model; cache the 32-byte key for offline verify. This is how a recipient gets
  a sender's device key it has never met.

---

## F. Wallet-card verification symbol — **done**

`ofpay_verify_wallet_id_qr({ "qr_hex", "public_key_hex", "server_now" }) -> { "valid",
"wallet_id_hex", "device_id_hex", "key_id_hex", "expires_at" }` wraps the engine
`verify_wallet_id_qr` and is exported under ABI 2 (additive). It checks the card
signature, the `key_id` binding and `expires_at <= server_now` (`EXPIRED`), so a card
cannot be replayed under another device's identity or past its expiry. The Dart side
uses it from `WalletState.readWalletCard()`.

Also added (additive, same reason): `ofpay_decode_qr` now returns `issuer_key_id_hex` and
`sender_key_id_hex`, because a receiver has to choose the issuer key out of
`/config/keys` and fetch the sender key from `/devices/keys/{key_id}` — without those two
ids the payment could not be verified offline.

---

## G. Receive / verify — `lib/state/wallet_state.dart` `verifyIncomingPayment()`

- [x] Stop passing empty `issuerPublicHex` / `devicePublicHex`. Fill:
      `issuer_public_hex` = hex of `/config/keys` key `public_key_b64` (base64→hex);
      `device_public_hex` = hex of `/devices/keys/{key_id}` `public_key_b64`
      (base64→hex).
- [x] `expectedChainContext` = `/config/keys` `chain_context` (not hardcoded).
- [x] `server_now` stays Unix seconds.
- [x] Wallet card QR: replace the custom unsigned `OFPAY_RECV:wallet:device:name` string in
      `lib/models/qr_payload.dart` and the receive/scan screens with
      `ofpay_wallet_id_signing_bytes` → native sign → `ofpay_encode_wallet_id_qr`
      (`OFPAYW1`), and `ofpay_decode_wallet_id_qr` to read.

---

## H. How to verify

- `flutter pub get && dart format --output=none --set-exit-if-changed . && flutter analyze
  && flutter test` — this is what the CI `flutter` job runs (the job also builds the host
  engine first), and all four pass on this tree. `flutter test` needs no device; the
  FFI-backed cases in `test/engine_ffi_test.dart` skip unless `OFPAY_ENGINE_LIB` points at a
  host build, which CI sets so they execute.
- `flutter test test/engine_vector_signature_test.dart` on its own is the cheap
  interoperability check: it fails if the Dart signer ever stops agreeing with the Rust
  engine's committed signatures.
- Desktop/native test without a device: `cargo build -p payment-engine-ffi` produces
  `target/debug/libpayment_engine_ffi.so`; set `OFPAY_ENGINE_LIB` to its absolute path so
  `openEngineLibrary()` loads it.
- End-to-end against the API (`DATABASE_URL=… cargo run -p ofpay-api`): enrolment returns
  `201` with a `key_id` that matches `ofpay_key_id`; a payment's `ofpay_verify_qr` returns
  the `tx_id`; `POST /transactions/sync` accepts the signed payment.

---

## Coordination

- Branch: `feature/a/mobile-integration` (merged in PR #56). The Rust surface commit is
  `0d8e1e8` (on top of `576f4c9`). **Do not force-push over it.**
- Item F (the Rust verification symbol) is done — see §F.
- One new pub dependency at the time: `cryptography: ^2.9.0` (pure Dart, no platform code) for
  the Ed25519 primitive in §B. Since then the app also takes `mobile_scanner` and `qr`
  directly (PR #57). `pubspec.lock` also moved `test_api` / `vector_math` / two transitive
  entries because the Flutter SDK pins them (3.50.2 on the machine that produced the lock,
  3.47.5 in CI) — `flutter pub get` does this on any machine, so the lock travels with the
  change.
- Formatting: `dart format .` at Flutter stable also re-wrapped two files that were
  already drifting at `HEAD` (`lib/screens/check_payment_screen.dart`,
  `test/check_payment_test.dart`). Whitespace only — the CI format step is red without it.
