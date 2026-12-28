# OFPAY engine FFI (C ABI) reference

**Status:** describes `crates/payment-engine-ffi` as implemented on `master`, including
the ABI v2 creation/preflight surface (PR #19) and the input/error hardening (PR #21).
Every symbol below is exported and covered by tests.

The engine is the **only** owner of canonical CBOR, domain separation, hashing and
Ed25519. Dart/Flutter calls this ABI and never builds or hashes signed bytes itself.
The sibling rule and component boundaries are in [`architecture.md`](architecture.md).
The Dart-side build, loader and binding recipe is in
[`MOBILE_INTEGRATION.md`](MOBILE_INTEGRATION.md) §3.

## 1. Build and load

`payment-engine-ffi` builds as both `cdylib` and `rlib` (`crates/payment-engine-ffi/Cargo.toml`):

```bash
cargo build -p payment-engine-ffi --release
# target/release/libpayment_engine_ffi.so   (Linux/Android)
# target/release/libpayment_engine_ffi.dylib (macOS/iOS)
# target/release/payment_engine_ffi.dll     (Windows)
```

The host build is offline-reproducible: `Cargo.lock` is committed, so
`cargo build -p payment-engine-ffi --release --locked --offline` succeeds against a
warm registry with no network. Android cross-builds use the same crate and
`crate-type`; they need `cargo ndk` and an NDK, so CI's `android-build` job proves
the three ABIs (`arm64-v8a`, `armeabi-v7a`, `x86_64`) from a clean checkout
(`.github/workflows/ci.yml`).

All symbols are `extern "C"` and `#[no_mangle]`. From Dart:

```dart
final lib = DynamicLibrary.open('libpayment_engine_ffi.so');
final free = lib.lookupFunction<Void Function(Pointer<Utf8>), void Function(Pointer<Utf8>)>(
  'ofpay_string_free',
);
```

Functions are stateless and reentrant: they take no locks, keep no globals and may be
called from any thread. Malformed input is returned as an error value; a Rust panic
aborts rather than unwinding into the caller.

## 2. Memory and string ownership

Every fallible entry point returns a **freshly allocated, NUL-terminated UTF-8 JSON
string** owned by Rust. Release it exactly once with `ofpay_string_free(ptr)` — never
with `libc::free`, and never read it after freeing. `ofpay_string_free(null)` is a no-op.

Input pointers must be null or point to a NUL-terminated UTF-8 string valid for the
duration of the call. A null or non-UTF-8 input never crashes; it returns a
`PAYLOAD_MALFORMED` error envelope.

> Input-size cap: every entry point enforces a **64 KiB** limit on parsed input, rejected
> before JSON/CBOR work. Real QRs are ≤ 800 bytes (`QR_HARD_CAP`); keep inputs small.

## 3. Response envelope

Every string-returning function uses one of exactly two shapes:

```json
{"ok": true,  "data": { }}
```

```json
{"ok": false, "error": { "code": "PAYLOAD_MALFORMED", "message": "expected 32-byte hex" } }
```

- `ok` is always present; `data` and `error` are mutually exclusive.
- Branch on `error.code` (stable UPPER_SNAKE); treat `message` as human-readable only.
- No exception or panic crosses the boundary for malformed input; errors are values.

## 4. Conventions

- **Byte fields in JSON are hex** (lower-case in output; decoding accepts either case), never base64.
- `schema_version` is `u16`; when omitted it defaults to the engine's current
  `SCHEMA_VERSION` (`1`).
- Money is integer **pesewas** (`u64`); `currency` is `"GHS"`.
- Timestamps are **Unix seconds** (`i64`) inside signed payloads.
- Expected raw lengths: ids **16 B**, nonce **32 B**, `key_id` **8 B**, hashes/public keys
  **32 B**, signatures **64 B**. The FFI `Payment`/`Allowance` DTOs and the engine enforce
  these fixed lengths and return `PAYLOAD_MALFORMED` otherwise.
- QR payloads are raw binary CBOR with an `OFPAY1` header; hex is only the transport
  across this ABI. Budget is 600 B target / 800 B hard cap at ECC M.

## 5. Function reference

| Function | Status | Input | Output (`data`) |
| --- | --- | --- | --- |
| `ofpay_string_free(ptr)` | stable | pointer | — |
| `ofpay_tx_id_from_payment_cbor_hex(hex)` | stable | hex string | `{tx_id}` |
| `ofpay_decode_qr(qr_hex)` | stable | hex string | decoded payment summary |
| `ofpay_verify_qr(json)` | stable | JSON | `{tx_id, amount_minor, …}` |
| `ofpay_abi_version()` | stable | — | `u32` (not JSON) |
| `ofpay_payment_signing_bytes(json)` | stable | JSON | `{signing_bytes_hex}` |
| `ofpay_allowance_signing_bytes(json)` | stable | JSON | `{signing_bytes_hex}` |
| `ofpay_allowance_hash(json)` | stable | JSON | `{allowance_hash_hex}` |
| `ofpay_tx_id_from_payment_json(json)` | stable | JSON | `{tx_id}` |
| `ofpay_encode_qr(json)` | stable | JSON | `{qr_hex}` (hex of the raw QR bytes) |
| `ofpay_check_tx_id(json)` | stable | JSON | `{valid: true}` |
| `ofpay_key_id(json)` | stable (ABI 2 addition) | JSON | `{key_id_hex}` |
| `ofpay_challenge_signing_bytes(json)` | stable (ABI 2 addition) | JSON | `{signing_bytes_hex}` |
| `ofpay_wallet_id_signing_bytes(json)` | stable (ABI 2 addition) | JSON | `{signing_bytes_hex}` |
| `ofpay_encode_wallet_id_qr(json)` | stable (ABI 2 addition) | JSON | `{qr_hex}` |
| `ofpay_decode_wallet_id_qr(qr_hex)` | stable (ABI 2 addition) | hex string | wallet-card fields |
| `ofpay_verify_wallet_id_qr(json)` | stable (ABI 2 addition) | JSON | verified wallet-card fields |

### 5.1 `ofpay_decode_qr(qr_hex)` — stable

Decodes an `OFPAY1` QR without verifying signatures. Use it for previews only; never
treat its output as trusted.

```json
// data
{
  "tx_id": "42308c6b…",
  "amount_minor": 3000,
  "counter": 7,
  "currency": "GHS",
  "sender_wallet_id_hex": "c3c3…",
  "recipient_wallet_id_hex": "e5e5…",
  "sender_device_id_hex": "d4d4…",
  "allowance_id_hex": "a1a1…",
  "issuer_key_id_hex": "10ba682c8ad13513",
  "sender_key_id_hex": "1325b850c2871916",
  "payment_signature_hex": "81d3…",
  "allowance_signature_hex": "cc45…"
}
```

`issuer_key_id_hex` / `sender_key_id_hex` are the 8-byte `key_id`s carried inside the
signed allowance and payment. A receiver uses them to select the issuer key from
`GET /config/keys` and to fetch the sender device key from
`GET /devices/keys/{key_id}` before calling `ofpay_verify_qr`.

`tx_id` is recomputed as `hex(SHA-256(domain ‖ canonical_payment_bytes))`; it is not a
signed field. Malformed CBOR, wrong header, wrong array length, trailing bytes after
the CBOR envelope, non-canonical bytes or an unsupported `schema_version` return
`PAYLOAD_MALFORMED` / `SCHEMA_UNSUPPORTED`.

### 5.2 `ofpay_verify_qr(json)` — stable

Offline verification performed by the recipient before showing `LOCALLY_VERIFIED`.

```json
{
  "qr_hex": "4f4650415931…",
  "issuer_public_hex": "d04ab2…",        // pinned backend issuer key (32 B)
  "device_public_hex": "a09aa5…",        // sender's registered device key (32 B)
  "server_now": 1700000000,              // last-known server time; 0 skips not_before check
  "expected_chain_context": "ofpay-devnet"
}
```

```json
// data
{
  "tx_id": "42308c6b…",
  "amount_minor": 3000,
  "sender_wallet_id_hex": "c3c3…",
  "recipient_wallet_id_hex": "e5e5…",
  "counter": 7
}
```

Checks, in order: issuer signature over the allowance; sender signature over the
payment; `allowance.issuer_key_id == key_id(issuer_public)`; both sender `key_id`s equal
`key_id(device_public)`; payment↔allowance binding (ids, nonce, wallet/device);
`allowance_hash`; amount/currency/cap; `chain_context`; validity window
(`not_before <= server_now < expires_at`, no grace). Failures map to `SIGNATURE_INVALID`,
`ALLOWANCE_MISMATCH`, `AMOUNT_INVALID`, `PAYLOAD_MALFORMED` (chain context) or `EXPIRED`.
`server_now` is advisory — the backend remains the authority on expiry.

`server_now` is required in the JSON input; omitting it or passing a non-integer fails
parsing with `PAYLOAD_MALFORMED`. Passing `server_now: 0` is a sentinel that skips the
`not_before` lower-bound check (the expiry comparison still runs against the supplied
value); the API sync path uses it to check signatures before revealing stored status,
then enforces expiry with `validate_payment` against server time.

### 5.3 `ofpay_tx_id_from_payment_cbor_hex(hex)` — stable

Takes the **plain struct CBOR** of a `Payment` (short keys such as `v`/`ai`/`a`), not the
domain-prefixed signed bytes, with no trailing bytes after the CBOR map. The engine
re-encodes it canonically and hashes `domain ‖ canonical_bytes`. Prefer
`ofpay_tx_id_from_payment_json` when you have field values rather than CBOR.

### 5.4 Creation/preflight functions

These let the sender produce a real QR. Byte fields are hex; the engine converts the
JSON to engine structs, so Dart never touches CBOR.

**`ofpay_payment_signing_bytes(json)`** → `{ "signing_bytes_hex": "6f66706179…" }`
returns the exact domain-prefixed bytes (`ofpay/payment/v1` + canonical CBOR) the
device key signs. The output equals `payment.canonical_hex` in the golden vectors.

**`ofpay_allowance_signing_bytes(json)`** → `{ "signing_bytes_hex": "…" }` — the same for
an allowance (issuer-signed). Equals `allowance.canonical_hex`.

**`ofpay_allowance_hash(json)`** → `{ "allowance_hash_hex": "…" }` — `SHA-256` of the
allowance signing bytes. A payment binds this value, so the sender can fill
`allowance_hash` without hashing anything itself.

**`ofpay_tx_id_from_payment_json(json)`** → `{ "tx_id": "…" }` — tx_id from a payment
object, no CBOR in Dart.

**`ofpay_check_tx_id(json)`** — backend-style preflight:

```json
{ "payment": { /* Payment */ }, "submitted_tx_id": "42308c6b…" }
```

Matching id → `{ "valid": true }`; mismatch → `TX_ID_MISMATCH`.

**`ofpay_encode_qr(json)`** assembles the `OFPAY1` QR:

```json
{
  "payment": { /* Payment */ },
  "payment_signature_hex": "81d3…",   // 64 B, device key over payment signing bytes
  "allowance": { /* Allowance */ },
  "allowance_signature_hex": "cc45…"  // 64 B, issuer key over allowance signing bytes
}
```

Returns `{ "qr_hex": "4f4650415931…" }`. Re-encoding the committed vector reproduces the
exact `payment_qr.hex` bytes, so this path is byte-identical to the reference encoder.

**Carrier decision (C5): the QR carries the raw bytes, not the hex spelling.**
`qr_hex` is the *transport* encoding across the FFI; `hexDecode(qr_hex)` — starting with the
ASCII header `OFPAY1` — is what belongs on screen. Render it in QR **byte mode** and scan with
a raw-bytes API. Never `String.fromCharCodes(bytes)` on the render side and never
`String(data:encoding:)`→re-`utf8.encode` on the scan side: both corrupt bytes ≥ `0x80`.
Scanned bytes must equal `hexDecode(qr_hex)` exactly. `OFPAYW1` wallet cards behave the same
way through `ofpay_encode_wallet_id_qr`. This is a rendering rule, not an ABI change.
App-side implementation: `lib/widgets/ofpay_qr_view.dart` (`QrCode.fromUint8List`) and
`lib/screens/scanner_screen.dart` (`Barcode.rawDecodedBytes`).

**`ofpay_abi_version()`** returns `2` and takes no arguments. Call it once at load and
refuse to run against a mismatch.

### 5.5 Payment and Allowance JSON

Used by every creation/preflight function. Field names are the Rust struct names; the CBOR short key is
shown for reference only — Dart sends the long names.

`Payment`:

| JSON field | Type | CBOR | Notes |
| --- | --- | --- | --- |
| `schema_version` | u16 | `v` | defaults to `1` |
| `allowance_id` | hex 16 B | `ai` | |
| `allowance_nonce` | hex 32 B | `an` | |
| `allowance_hash` | hex 32 B | `ah` | from `ofpay_allowance_hash` |
| `sender_wallet_id` | hex 16 B | `sw` | |
| `sender_device_id` | hex 16 B | `sd` | |
| `sender_key_id` | hex 8 B | `sk` | `key_id(device_public)` |
| `recipient_wallet_id` | hex 16 B | `rw` | |
| `amount_minor` | u64 | `a` | pesewas, `> 0` |
| `currency` | string | `c` | `"GHS"` |
| `counter` | u64 | `co` | device-wide, monotonic |
| `created_at_device` | i64 | `ct` | Unix seconds, advisory |
| `expires_at` | i64 | `ex` | Unix seconds |
| `chain_context` | string | `cc` | e.g. `"ofpay-devnet"` |

`Allowance`:

| JSON field | Type | CBOR | Notes |
| --- | --- | --- | --- |
| `schema_version` | u16 | `v` | defaults to `1` |
| `issuer_key_id` | hex 8 B | `ik` | |
| `allowance_id` | hex 16 B | `ai` | |
| `nonce` | hex 32 B | `n` | |
| `wallet_id` | hex 16 B | `w` | |
| `device_id` | hex 16 B | `di` | |
| `key_id` | hex 8 B | `k` | |
| `max_amount_minor` | u64 | `am` | allowance cap |
| `currency` | string | `c` | `"GHS"` |
| `not_before` | i64 | `nb` | Unix seconds |
| `expires_at` | i64 | `ex` | Unix seconds |
| `mode` | string | `m` | `"multi_spend"` (default) or `"single_use"` |

Caps (allowance 10,000 pesewas, wallet 500,000, 5-minute contest window) are enforced
by the API/database layer, not by this structural ABI.

### 5.6 Device identity and wallet cards (ABI 2 additions)

These are additive symbols: existing callers are unaffected and `ofpay_abi_version()`
stays `2`. They exist so Dart can enrol a device and publish a wallet card without
hashing, building canonical CBOR, or duplicating domain separation.

**`ofpay_key_id(json)`** → `{ "key_id_hex": "…" }` — the 8-byte `key_id` for a 32-byte
Ed25519 public key. This is exactly what the API stores and re-checks on enrolment.

```json
{ "public_key": "<hex 32 B>" }
```

**`ofpay_challenge_signing_bytes(json)`** → `{ "signing_bytes_hex": "…" }` — the
`ofpay/challenge/v1` bytes the device signs to prove possession during enrolment and
rotation. Equals `challenge.canonical_hex` in the golden vectors. The server rebuilds
the same `Challenge` and verifies the signature with `public_key`.

```json
{
  "schema_version": 1,
  "user_id":    "<hex 16 B>",
  "device_id":  "<hex 16 B>",
  "public_key": "<hex 32 B>",
  "challenge":  "<hex 32 B>"
}
```

**`ofpay_wallet_id_signing_bytes(json)`** → `{ "signing_bytes_hex": "…" }` — the
`ofpay/wallet-id/v1` bytes the recipient device signs for its wallet card. Equals
`wallet_id.canonical_hex` in the golden vectors.

```json
{
  "schema_version": 1,
  "wallet_id":  "<hex 16 B>",
  "device_id":  "<hex 16 B>",
  "key_id":     "<hex 8 B>",
  "expires_at": 1700000300
}
```

**`ofpay_encode_wallet_id_qr(json)`** takes the same fields plus the 64-byte
`signature_hex` and returns `{ "qr_hex": "…" }`. The bytes are an `OFPAYW1` header
followed by canonical CBOR `[wallet_signing_bytes, signature]`. `OFPAYW1` is distinct
from the payment `OFPAY1` header so a scanner cannot confuse the two.

**`ofpay_decode_wallet_id_qr(qr_hex)`** → wallet-card fields (preview only):

```json
{
  "wallet_id_hex": "c3c3…",
  "device_id_hex": "d4d4…",
  "key_id_hex": "6c8f8607dbe87077",
  "expires_at": 1700000300
}
```

It rejects a non-`OFPAYW1` header, trailing bytes after the CBOR envelope, non-canonical
bytes and an unsupported `schema_version` with `PAYLOAD_MALFORMED` / `SCHEMA_UNSUPPORTED`.

**`ofpay_verify_wallet_id_qr(json)`** verifies the card signature and expiry offline:

```json
// input
{
  "qr_hex": "4f465041595731…",
  "public_key_hex": "<hex 32 B>",
  "server_now": 1700000000             // required Unix seconds; rejects expires_at <= server_now
}
// data on success
{
  "valid": true,
  "wallet_id_hex": "c3c3…",
  "device_id_hex": "d4d4…",
  "key_id_hex": "6c8f8607dbe87077",
  "expires_at": 1700000300
}
```

`public_key_hex` is the recipient device key fetched from
`GET /devices/keys/{key_id}` while online, then cached. A wrong key returns
`SIGNATURE_INVALID`; the `key_id` carried in the card is checked against the key, so a
card cannot be replayed under another device's identity. A card at or past `expires_at`
(`expires_at <= server_now`) returns `EXPIRED`.

`server_now` is required here: omitting it or passing a non-integer fails JSON parsing
with `PAYLOAD_MALFORMED`. There is no `0` sentinel — `server_now` is compared directly
with `expires_at`.

## 6. Error codes

The FFI reuses `EngineError::api_code()` and adds `PAYLOAD_MALFORMED` for parse,
hex-length and pointer failures. Codes seen at this boundary:

| Code | Meaning |
| --- | --- |
| `PAYLOAD_MALFORMED` | Null/non-UTF-8 input, bad hex, bad CBOR/JSON, non-canonical bytes, chain-context mismatch |
| `SCHEMA_UNSUPPORTED` | `schema_version` ≠ engine `SCHEMA_VERSION` |
| `SIGNATURE_INVALID` | Ed25519 verification failed (`verify_strict`) |
| `TX_ID_MISMATCH` | Recomputed `tx_id` ≠ submitted |
| `AMOUNT_INVALID` | Zero amount, wrong currency, or exceeds allowance cap |
| `ALLOWANCE_MISMATCH` | Field binding / `key_id` / `allowance_hash` mismatch |
| `EXPIRED` | Payment or allowance outside its validity window (before `not_before` or at/past `expires_at`; strict, no grace) |
| `RECIPIENT_UNKNOWN` | Reserved; recipient resolution is a server concern |
| `DUPLICATE_TX`, `DUPLICATE_TX_DIFFERENT_PAYLOAD` | Stateful; server/DB layer |
| `COUNTER_REPLAY`, `ALLOWANCE_EXHAUSTED` | Stateful; `validate_payment`/server layer |
| `IDEMPOTENCY_CONFLICT` | Stateful; server layer |

Stateful codes share the enum so the backend and FFI speak one vocabulary, but this ABI
does not itself track counters or balances.

## 7. Flows

### 7.1 Recipient: verify a scanned QR (stable)

1. `ofpay_decode_qr(qr_hex)` for an optional preview.
2. `ofpay_verify_qr({qr_hex, issuer_public_hex, device_public_hex, server_now, expected_chain_context})`.
3. On `ok: true`, show the amount and store the item as `PENDING_SYNC`. Never imply settlement.

### 7.2 Sender: build a QR

1. Call `ofpay_allowance_hash(allowance)` → `allowance_hash_hex`.
2. Build the `Payment` JSON (recipient wallet, amount, counter, expiry, `allowance_hash`).
3. `ofpay_payment_signing_bytes(payment)` → sign those bytes with the device Ed25519 key → 64-byte signature.
4. `ofpay_encode_qr({payment, payment_signature_hex, allowance, allowance_signature_hex})` → `qr_hex`.
5. Render `qr_hex` as bytes in the QR. The engine has done all canonical encoding.

`ofpay_allowance_signing_bytes` is for the issuer side (backend) or for tests; the device
only ever signs payment bytes.

## 8. Tests and golden vectors

- `crates/payment-engine-ffi/tests/vectors_ffi.rs` — decode/verify against `tests/vectors/v1/vectors.json`.
- `crates/payment-engine-ffi/tests/creation_ffi.rs` — signing bytes equal
  `canonical_hex`, `allowance_hash` equals the payment binding, `encode_qr` reproduces
  `payment_qr.hex`, `tx_id` matches, `check_tx_id` accepts/rejects, null inputs rejected.
- `crates/payment-engine-ffi/tests/hardening_ffi.rs` — oversized/non-UTF-8/empty
  input, envelope shape, and a stable `EngineError → code` map.
- `crates/payment-engine-ffi/tests/identity_ffi.rs` — `ofpay_key_id`,
  `ofpay_challenge_signing_bytes` and the wallet-card symbols against the golden
  vectors, plus encode/decode round-trip, signature verification and input-length
  rejection.

```bash
cargo test -p payment-engine -p payment-engine-ffi
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

CI (`.github/workflows/ci.yml`) runs the same on every PR; `ci-gate` is required on
`main` and `master`. The `flutter` job also builds the host `payment-engine-ffi` library
(`cargo build -p payment-engine-ffi --locked`) and sets `OFPAY_ENGINE_LIB` so
`apps/mobile/test/engine_ffi_test.dart` executes instead of skipping. `tests/vectors/v1/`
is frozen — only the engine generator writes it, and a schema bump creates `v2/`.

## 9. Versioning

The ABI is additive where possible. Breaking changes (renamed fields, changed envelope,
different signing bytes) bump `OFPAY_FFI_ABI`. ABI v2 added `ofpay_abi_version()` so Dart
can call it once at load and refuse an incompatible library, and added the
creation/preflight surface described in §5.4. ABI 2 also gained the additive device
identity and wallet-card symbols in §5.6 (existing symbols and the version number are
unchanged). The current version is `2`.

## 10. Merged engine changes

| PR | Adds | Doc impact |
| --- | --- | --- |
| #19 (merged) | v2 creation/preflight symbols, `ofpay_abi_version()`, Payment/Allowance DTOs | this document now documents them as stable |
| #21 (merged) | 64 KiB input cap, envelope/error-contract tests | §2 cap note applies to every entry point |
| #20 (merged) | engine RFC 8032 KATs + zeroizing Ed25519 primitives (no ABI change) | none here; engine-level only |

Inputs are capped at 64 KiB and every null, non-UTF-8, empty or malformed-hex argument is
rejected with `PAYLOAD_MALFORMED` rather than aborting across the FFI boundary.
