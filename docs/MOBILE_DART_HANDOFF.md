# Mobile (Dart) handoff — wire the engine + API surface

Status: **Rust/API side is done, tested and exported** (see `docs/FFI.md` §5.5–§5.7, §7
and `docs/API.md` §3.1). This file is the Dart work list so the Flutter side can finish.
When every box below is checked, Axiom does the one deferred Rust item in
[§F](#f-deferred-rust-item-do-after-dart-is-done).

Ground rules:

- The engine is the **only** owner of canonical CBOR, domain separation, hashing and
  signing. Do not reimplement any of that in Dart — call the symbols below.
- Money is integer **pesewas** (`amount_minor` / `max_amount_minor`), never floats.
- RFC 3339 in JSON envelopes; `int64` Unix **seconds** inside signed payloads.
- ABI stays **2**; `supportedAbi == 2` and the `ofpay_abi_version()` check already pass.
- The private seed stays in native storage. It is never passed over FFI.

---

## A. Bind the 5 engine symbols (missing in `lib/engine/bindings.dart` + `pay_engine.dart`)

`bindings.dart` currently binds 10 `ofpay_*` functions and omits all of these. Add a
`lookupFunction` for each and a typed wrapper in `pay_engine.dart`.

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

## B. Native signer (§2.3) — `lib/services/device_signer.dart`

Currently placeholder and **not real crypto**:
- `_generateSeed()` = `(i*7+13)%256` — not random.
- `publicKeyHex` = `seed.substring(0,64)` — not a real Ed25519 public key.
- `sign()` returns an `allowanceHash(...)` result — not a signature.

Replace with a native Ed25519 signer plugin (Keychain/Keystore-backed, per §2.3). It must
expose, to Dart: the **32-byte public key**, and `sign(bytes) -> 64-byte signature`. The
seed never leaves native code. That public key feeds `ofpay_key_id`; `sign` signs the
bytes from `ofpay_challenge_signing_bytes` / `ofpay_payment_signing_bytes` /
`ofpay_wallet_id_signing_bytes`.

---

## C. Enrolment — `lib/state/wallet_state.dart` `enrolDevice()`

Current code calls the **wrong** engine functions and sends a fake key. Fix:

- [ ] `ofpay_challenge_signing_bytes(challenge)` — **not** `paymentSigningBytes(...)`.
- [ ] `key_id = ofpay_key_id({public_key: <signer pubkey hex>})` — **not**
      `allowanceHash(...)` with fabricated fields.
- [ ] `public_key_b64` = base64 of the **signer's real** 32-byte public key — **not**
      `List.generate(32,(i)=>(i*7+13)%256)`.
- [ ] `proof_b64` = base64 of the real Ed25519 signature over the challenge bytes.
- [ ] `user_id` (from auth response) and `device_id` (client UUID v4) must be
      **UUID → 16-byte hex** before going into the Challenge JSON. `Challenge` uses
      `hex_exact(…,16)`, so a dashed UUID string will be rejected.
- [ ] `challenge` from `GET /devices/challenge` is **standard base64 of 32 bytes** →
      decode to bytes → hex for the JSON.

---

## D. Payment + allowance build — `lib/state/wallet_state.dart`

The maps already use the correct field names (`PaymentDto` / `AllowanceDto` in
`docs/FFI.md` §7), but the values are placeholders. Populate real values:

- [ ] `chain_context` — read from `GET /config/keys` `.chain_context` (do **not**
      hardcode `"ofpay-devnet"`, here or in `verifyIncomingPayment`).
- [ ] `issuer_key_id` (hex 8 B) — from the allowance response.
- [ ] `allowance_id`, `wallet_id`, `device_id` (hex 16 B) — hex of the real UUIDs
      (**not** `.padRight(32,'0').substring(0,32)` string hacks).
- [ ] `nonce` (hex 32 B) — allowance `nonce` is **base64** in the API → decode → hex.
- [ ] `key_id` / `sender_key_id` (hex 8 B) — from `ofpay_key_id`.
- [ ] `allowance_hash` (hex 32 B) — from `ofpay_allowance_hash` (or as returned), computed
      over the **same** allowance fields the server signed.
- [ ] allowance signature — use the real `signature_b64` from the allowance response
      (base64 → 64 bytes → hex) as `allowance_signature_hex` in `ofpay_encode_qr`; drop
      `"issuer_sig_placeholder"`.
- [ ] payment signature — native `sign(ofpay_payment_signing_bytes(...))`, then feed the
      64-byte hex to `ofpay_encode_qr(payment, payment_signature_hex, allowance,
      allowance_signature_hex)`.
- [ ] Byte lengths: `allowance_id 16`, `allowance_nonce 32`, `allowance_hash 32`,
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
  `{ allowance_id (uuid), nonce (b64 32B), max_amount_minor, mode, not_before,
  expires_at, signature_b64, issuer_key_id (hex 8B) }`.
- `GET /devices/keys/{key_id}` (**new**) → `data = { key_id, device_id,
  public_key_b64, status, valid_from, valid_to }`; `404` when unknown. Add a service
  method + model; cache the 32-byte key for offline verify. This is how a recipient gets
  a sender's device key it has never met.

---

## F. Deferred Rust item (do after Dart is done)

`OFPAYW1` cards carry the recipient device's signature, but there is **no FFI symbol to
verify it** yet — `ofpay_decode_wallet_id_qr` is preview-only and `ofpay_verify_qr` is for
payment QRs. When the Dart side is complete, Axiom adds an additive ABI-2 symbol:

- `ofpay_verify_wallet_id_qr({ "qr_hex", "public_key_hex" }) -> { "valid", "key_id_hex",
  "expires_at", … }` wrapping the existing engine `verify_wallet_id_qr`.

Until then, a scanned card can be decoded (fields) and the sender device key fetched from
`/devices/keys/{key_id}`, but its signature binding is not verified offline. If you don't
need offline card auth for this milestone, item F can stay deferred.

---

## G. Receive / verify — `lib/state/wallet_state.dart` `verifyIncomingPayment()`

- [ ] Stop passing empty `issuerPublicHex` / `devicePublicHex`. Fill:
      `issuer_public_hex` = hex of `/config/keys` key `public_key_b64` (base64→hex);
      `device_public_hex` = hex of `/devices/keys/{key_id}` `public_key_b64`
      (base64→hex).
- [ ] `expectedChainContext` = `/config/keys` `chain_context` (not hardcoded).
- [ ] `server_now` stays Unix seconds.
- [ ] Wallet card QR: replace the custom unsigned `OFPAY_RECV:wallet:device:name` string in
      `lib/models/qr_payload.dart` and the receive/scan screens with
      `ofpay_wallet_id_signing_bytes` → native sign → `ofpay_encode_wallet_id_qr`
      (`OFPAYW1`), and `ofpay_decode_wallet_id_qr` to read.

---

## H. How to verify

- `flutter pub get && flutter analyze && flutter test` must pass (CI `flutter` job).
- Desktop/native test without a device: `cargo build -p payment-engine-ffi` produces
  `target/debug/libpayment_engine_ffi.so`; set `OFPAY_ENGINE_LIB` to its absolute path so
  `openEngineLibrary()` loads it.
- End-to-end against the API (`DATABASE_URL=… cargo run -p ofpay-api`): enrolment returns
  `201` with a `key_id` that matches `ofpay_key_id`; a payment's `ofpay_verify_qr` returns
  the `tx_id`; `POST /transactions/sync` accepts the signed payment.

---

## Coordination

- Branch: `feature/a/mobile-integration`. The Rust surface commit is `0d8e1e8` (on top of
  `576f4c9`). **Do not force-push over it**; push Dart commits on top, then open the PR.
- When Dart is done, ping Axiom for item F (and re-run the Rust audit on the merged tree).
