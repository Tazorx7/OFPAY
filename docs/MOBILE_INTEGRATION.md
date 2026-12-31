# Mobile integration guide (workstream A)

**Status:** work package for `apps/mobile`, adopted on `master` (commit `39b6965`;
engine/FFI + `payment-engine-ffi` ABI v2, Axum API + chain worker). It describes
what exists today, what the Flutter client must do, and which pieces are blocked
on a small engine/API change. Anything marked **proposed** is **not implemented
yet** and must be agreed before mobile writes code against it.

**Audience:** Flutter/Dart and native (Kotlin/Swift) developers on workstream A,
plus workstream C (engine/FFI) and B (API) for the blocking items in §2.

**Read first:** [`FFI.md`](FFI.md) (the C ABI), [`API.md`](API.md) (HTTP
contract), [`threat-model.md`](threat-model.md) (limitations 1–10),
[`../apps/mobile/README.md`](../apps/mobile/README.md).

> **Status (2026-12-12, `master`).** The guide below was written against the prototype.
> Everything in §2 is now implemented:
> §2.1 (`ofpay_challenge_signing_bytes`, `ofpay_key_id`), §2.2 (`OFPAYW1` wallet-ID QR), §2.4
> (option **B**: `GET /devices/keys/{key_id}`), §2.5 (`staticlib`) and §2.6 (`chain_context`
> in `GET /config/keys`), plus `ofpay_verify_wallet_id_qr`. §2.3 is implemented in Dart. The
> app is wired to the engine and API (PR #56), renders QR codes in byte mode, scans with the
> camera and anchors on server time (PR #57), and CI builds a debug APK (#58). The per-file
> inventory in §1 and the WP tables in §4 are **historical** — read
> [`MOBILE_DART_HANDOFF.md`](MOBILE_DART_HANDOFF.md) for the wiring and
> [`MOBILE_REMAINING.md`](MOBILE_REMAINING.md) for what is actually left.
>
> **Update (2026-12-31, `master` + docs/testing-readiness).** A1/D0 landed:
> `apps/mobile/tool/build_android.sh` cross-compiles the FFI library for the three Android
> ABIs and builds an APK (debug or release, optional `--api-base-url`), and
> [`DEVICE_TESTING.md`](DEVICE_TESTING.md) documents the SDK/NDK prerequisites, backend
> hosting requirements and the two-phone E3 runbook. The first scripted build on a machine
> with the Android toolchain and the device checks remain part of E3.

---

## 0. TL;DR

The app is wired: 10 screens read `WalletState`, which talks to the API and to the engine over
`dart:ffi` (17 ABI-v2 symbols). Payments are signed on the device and rendered as raw bytes;
the recipient scans them, verifies offline and syncs later. What the earlier version of this
section called "three cross-team gaps" (§2.1 challenge/key-id ABI, §2.2 wallet-ID QR, §2.4
sender-key lookup) are all closed, and §2.3's signer decision is recorded there.

What is genuinely left is packaging, acceptance and evidence — not wiring:

| Area | Today | Remaining |
| --- | --- | --- |
| Native build | CI cross-compiles 3 ABIs + debug APK (#58); local `apps/mobile/tool/build_android.sh` (A1) and SDK/NDK setup in `DEVICE_TESTING.md` (D0) | First scripted build + on-device ABI check folded into E3 |
| Device run | CI debug APK (emulator default `10.0.2.2`); script builds a device APK with `--api-base-url` (loopback + `adb reverse`, or hosted HTTPS) | Two-device airplane-mode acceptance (E3), on-device QR density + latency numbers (E12); hosted API for remote testers (D11) |
| Sync | Durable outgoing outbox with stable `Idempotency-Key`, backoff retry, per-item handling and chain polling | Two-device acceptance (E3) |
| Tests | 86 Dart tests (80 run without the native engine; 6 FFI-backed skip unless `OFPAY_ENGINE_LIB` is set; CI builds the host engine and runs all 86) | E3 two-device acceptance evidence and E12 evaluation |
| Hardening | Server-clock anchor, fail-closed signing/verification without the engine, no secret logging; pure-Dart signer with seed in secure storage | Hardware-backed Keystore/StrongBox signer upgrade (documented in §2.3) |

The rest of this document is kept as the contract and design record: it explains **why** the
ABI has these symbols, the shapes the API returns, and the acceptance criteria behind each
work package.

---

## 1. Where the app was (historical snapshot)

Everything in §1 describes the prototype at the time this guide was written and is kept as
record. The current layout is `lib/{core,engine,models,screens,services,state,widgets}` with
10 screens — see `apps/mobile/README.md` §Layout.

### 1.1 Files

| File | Lines | Reality |
| --- | ---: | --- |
| `lib/main.dart` | 275 | App shell, colours, routes. Imports `package:flutter/material.dart`. |
| `lib/pay_screen.dart` | 103 | Amount entry, navigates to confirm. |
| `lib/confirm_screen.dart` | 104 | Confirm button, navigates to "payment ready". |
| `lib/payment_ready_screen.dart` | 70 | Shows a **mock** QR (`QrImageView` with a literal), "Ask Ama…". |
| `lib/receive_screen.dart` | 72 | Shows a **mock** receive QR. |
| `lib/check_payment_screen.dart` | 120 | Shows a **hard-coded** "GH₵ 25.00 from Kwame Mensah" and accept/reject buttons. |
| `test/widget_test.dart` | 73 | Only tests navigation into `CheckPaymentScreen`. |

### 1.2 Dependencies (then)

`pubspec.yaml` had `flutter`, `cupertino_icons`, `google_fonts`, `qr_flutter`,
`material_ui`. It did **not** have `ffi`, an HTTP client, SQLite, secure storage, a
camera/scanner, or any crypto package. Today it has all of those:
`ffi`, `http`, `sqflite`, `flutter_secure_storage`, `mobile_scanner ^7.5.0`,
`cryptography`, plus `qr ^3.0.3` for byte-mode rendering.

### 1.3 Two import systems

`main.dart` imports `package:flutter/material.dart`; the other five screens
import `package:material_ui/material_ui.dart`. The mobile README already warns
this is a type-system mismatch. **Do this first:** standardise on
`package:flutter/material.dart` and remove `material_ui` if it is only a
re-export. You cannot compose these widgets reliably while both exist.

### 1.4 What "offline" means here

The sender creates and signs a payment **locally**; the recipient verifies
**locally**; neither needs the network at that moment. The backend is still the
authority: settlement happens only when the notary confirms, and offline
double-spends are detected at sync, not prevented. The UI must never imply
"paid" before `RECONCILED`/`confirmed` (threat model limitations 1 and 3).

---

## 2. Blocking engine/API gaps (fix before mobile completes)

These are small, well-scoped additions, but they must be made **in Rust** — Dart
must not reimplement canonical CBOR, domain separation or hashing.

### 2.1 Device identity: challenge signing bytes + `key_id`

**Why:** `POST /devices` and `POST /devices/{id}/keys` require
`proof_b64 = base64(Ed25519(signing_bytes(Challenge)))` and
`key_id = hex(SHA-256(public_key)[..8])`. The server rebuilds the engine
`Challenge` (`v`, `u`, `di`, `pk`, `ch`) and verifies with
`payment_engine::verify_with_public`; it also rejects any `key_id` that is not
`payment_engine::key_id(public_key)` (`services/api/src/routes/devices.rs`).
`payment-engine-ffi` exports **no** challenge or key-id symbol, so the client
cannot produce these values without hashing/CBOR in Dart.

**Proposed ABI additions** (same JSON-over-C style as ABI v2):

```text
ofpay_key_id(json) -> {"key_id_hex":"…"}
  input: {"public_key":"<hex 32B>"}

ofpay_challenge_signing_bytes(json) -> {"signing_bytes_hex":"…"}
  input: {"schema_version":1,
          "user_id":"<hex 16B>", "device_id":"<hex 16B>",
          "public_key":"<hex 32B>", "challenge":"<hex 32B>"}
```

`ofpay_challenge_signing_bytes` must equal `challenge.canonical_hex` in
`tests/vectors/v1/vectors.json`; `ofpay_key_id` must equal the `key_id` used
there. Both are pure functions, no key material, no state.

**Acceptance:** a Rust test signs the vector `Challenge` with the vector device
seed and the backend route accepts it; a Dart test signs the same bytes with the
native signer and registers a device against a local API.

**Owner:** workstream C. **Size:** S (a few hours + tests).

### 2.2 Wallet-ID QR (Stage 2)

**Why:** PRD Stage 2 — the recipient displays a wallet-identification QR, the
sender scans it to learn the recipient wallet. The engine already has
`WalletIdQr { v, w, di, k, ex }` (`WALLET_ID_DOMAIN = "ofpay/wallet-id/v1"`) and
a signed vector, but **no FFI function** encodes, decodes or signs it. Rendering
a raw UUID instead would drop the signature/expiry binding.

**Proposed ABI additions:**

```text
ofpay_wallet_id_signing_bytes(json) -> {"signing_bytes_hex":"…"}
ofpay_encode_wallet_id_qr(json)     -> {"qr_hex":"…"}
ofpay_decode_wallet_id_qr(qr_hex)   -> {wallet_id_hex, device_id_hex,
                                         key_id_hex, expires_at}
```

The encode input is the four fields plus the 64-byte `signature_hex` produced by
the device signer. The sender may decode without verifying for a preview (the
backend still binds the recipient wallet into the payment), but verification is
preferred once §2.4 is settled.

**Decision needed:** if the team wants an unsigned UUID QR for the MVP instead,
say so explicitly and remove the signed path from scope; do not silently invent a
third format. **Owner:** C (+ product). **Size:** S/M.

### 2.3 Device signing and key storage

**Why:** the engine signs/verifies, but the ABI has **no device-key sign
function**: passing a seed to `sign_with_seed` over FFI would hand it to any
caller of the engine boundary. Android Keystore's Ed25519 support starts at API
33; StrongBox is EC/RSA, and the iOS Secure Enclave is P-256 only, so
"StrongBox/Secure Enclave" cannot hold an Ed25519 key directly on all targets.
The shipped client therefore signs on the Dart side with the seed kept in secure
storage (see "What shipped now" below); the hardware-backed plugin is not
implemented.

**Recommended design:** a small Flutter plugin (`ofpay_device_signer`) that owns
the key and exposes only:

```dart
Future<Uint8List> publicKey();          // 32-byte Ed25519 public key
Future<Uint8List> sign(Uint8List msg);  // 64-byte signature over engine bytes
Future<void> delete();                  // rotation/revocation cleanup
```

- **Android:** generate/sign with `KeyProperties.KEY_ALGORITHM_ED25519` on API
  33+; otherwise keep the 32-byte seed encrypted with a Keystore AES-GCM key
  (`StrongBox` for the wrapping key where available) and sign in native code.
  Document the fallback as weaker (threat-model limitation 5).
- **iOS:** generate an Ed25519 key with CryptoKit; store the raw seed in the
  Keychain with `kSecAttrAccessibleWhenUnlockedThisDeviceOnly`; sign in native
  code and overwrite the buffer after use. It is not hardware-bound; say so.

The private key/seed is never returned to Dart, never logged, and never leaves
native memory except as a signature. Rotation generates a new key on the same
`device_id`; the counter continues.

**Alternative:** add `ofpay_sign(handle, bytes)` backed by a platform keystore.
That is more Rust/platform work and does not remove the need for secure storage;
the plugin is the smaller path.

**What shipped now.** `apps/mobile/lib/core/ed25519.dart` implements the exact
contract above (32-byte public key, 64-byte signature over the engine's bytes,
`delete()` on rotation) with `package:cryptography` — pure Dart, no platform
channels — and `DeviceSigner` keeps the seed in `flutter_secure_storage`
(`ofpay_device_seed`) so it still never reaches Dart callers or the FFI boundary.
Two consequences to be honest about:

- the seed *is* read by the Dart isolate to sign, so it does not get the Keystore
  isolation described above (threat-model limitation 5 still applies), and
- an Ed25519 key generated this way is portable if the device is compromised at
  install time.

It exists because the workstream needed a verifiable signature to unblock
enrolment, payments and wallet cards; it is not a substitute for the plugin. The
plugin replaces `lib/core/ed25519.dart` only — the seam, storage keys and every
call site stay as they are, and `test/ed25519_test.dart` +
`test/engine_vector_signature_test.dart` (RFC 8032 and the committed engine
vectors) keep whichever implementation lands honest.

**Owner:** A (plugin) with C review for the signing contract. **Size:** M.

### 2.4 Sender public key for offline verification

**Why:** `ofpay_verify_qr` needs `device_public_hex` — the **sender's** registered
device key — in addition to the pinned issuer key. No current API exposes another
device's public key (`GET /config/keys` is issuer keys only), and the wallet-ID
QR carries only the 8-byte `key_id`, not the 32-byte key. A recipient who has
never seen the sender cannot verify offline today.

**Options (pick one, do not hand-roll trust-on-first-use):**

| Option | Change | Trade-off |
| --- | --- | --- |
| A. Wallet-ID QR v2 carries `public_key` | Engine schema bump (`v2/`), new vectors, FFI encode/decode | Cleanest offline story; breaks frozen v1 |
| B. API exposes a device public key by `key_id`/wallet | Backend endpoint; recipient caches while online | Works offline after first contact; first contact still needs the network |
| C. Sender shows its own signed wallet-ID QR containing the key | Same as A but a separate payload | More UI, no v1 break if new domain |

**Recommendation:** A or B, decided by C/B. Until then, mobile can implement
everything except first-contact offline verification and should surface it as
"verify online once" rather than pretend.

**Owner:** C + B. **Size:** S (B) / M (A).

### 2.5 iOS build artifact

`crates/payment-engine-ffi/Cargo.toml` currently builds `["cdylib", "rlib"]`.
iOS static linking needs `staticlib` (or a dylib framework):

```toml
[lib]
crate-type = ["cdylib", "staticlib", "rlib"]
```

This is a one-line engine change with no ABI impact. **Owner:** C/DevOps. **Size:** XS.

**Status:** the `staticlib` crate type is already in the tree, and the Dart loader keeps its
`Platform.isIOS` branch (`DynamicLibrary.process()`), so nothing has to be undone. iOS
*packaging* (xcframework, `tool/build_ios.sh`, Runner link step) is **deferred**: this
milestone ships Android only.

### 2.6 Recommended config addition

`ofpay_verify_qr` needs `expected_chain_context` (default `ofpay-devnet`). It is
not in `GET /config/keys`, so today the app must pin it per build flavour.
Recommended: return `chain_context` from `GET /config/keys` (additive) so a
misconfigured dev build fails with a clear error instead of `PAYLOAD_MALFORMED`.
**Owner:** B. **Size:** XS.

---

## 3. Binding the ABI in Dart

This section is the copy-paste-ready part. It assumes ABI v2 and the symbols in
Appendix A.

### 3.1 Add the dependency

```bash
cd apps/mobile
flutter pub add ffi http flutter_secure_storage sqflite path
# scanner: pick one that exposes raw bytes, e.g.
flutter pub add mobile_scanner
```

Only `ffi` is mandatory for this section; the rest are used by later work
packages. Pin versions via `pubspec.lock` as usual.

### 3.2 Build the native library

**Android** (per ABI; 64-bit is enough for modern devices):

```bash
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk

cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 \
  -o apps/mobile/android/app/src/main/jniLibs \
  build -p payment-engine-ffi --release
```

Gradle picks up `src/main/jniLibs` by default; no plugin edit needed. Commit the
build script, **not** the `.so` files (add them to `.gitignore`); build them in CI
and before release.

**iOS** (after §2.5):

```bash
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
cargo build -p payment-engine-ffi --release --target aarch64-apple-ios
cargo build -p payment-engine-ffi --release --target aarch64-apple-ios-sim

xcodebuild -create-xcframework \
  -library target/aarch64-apple-ios/release/libpayment_engine_ffi.a \
  -library target/aarch64-apple-ios-sim/release/libpayment_engine_ffi.a \
  -output apps/mobile/ios/Frameworks/PaymentEngineFFI.xcframework
```

Add the xcframework to the Runner target, set
`-force_load …/libpayment_engine_ffi.a` (so `#[no_mangle]` symbols survive
static linking), and load with `DynamicLibrary.process()`. For a desktop/CI
smoke test, point `OFPAY_ENGINE_LIB` at the host build.

### 3.3 Loader

```dart
// lib/engine/library.dart
import 'dart:ffi';
import 'dart:io';

DynamicLibrary openEngineLibrary() {
  final override = Platform.environment['OFPAY_ENGINE_LIB'];
  if (override != null && override.isNotEmpty) {
    return DynamicLibrary.open(override);
  }
  if (Platform.isAndroid) {
    return DynamicLibrary.open('libpayment_engine_ffi.so');
  }
  if (Platform.isIOS) {
    // Static archive linked into the Runner; symbols live in the process image.
    return DynamicLibrary.process();
  }
  if (Platform.isLinux) {
    return DynamicLibrary.open('libpayment_engine_ffi.so');
  }
  if (Platform.isMacOS) {
    return DynamicLibrary.open('libpayment_engine_ffi.dylib');
  }
  if (Platform.isWindows) {
    return DynamicLibrary.open('payment_engine_ffi.dll');
  }
  throw UnsupportedError('OFPAY engine is not available on this platform');
}
```

### 3.4 Bindings

```dart
// lib/engine/bindings.dart
import 'dart:ffi';

import 'package:ffi/ffi.dart';

typedef _StringFnNative = Pointer<Utf8> Function(Pointer<Utf8>);
typedef _StringFn = Pointer<Utf8> Function(Pointer<Utf8>);
typedef _VersionNative = Uint32 Function();
typedef _Version = int Function();
typedef _FreeNative = Void Function(Pointer<Utf8>);
typedef _Free = void Function(Pointer<Utf8>);

final class EngineBindings {
  EngineBindings(DynamicLibrary lib)
      : abiVersion =
            lib.lookupFunction<_VersionNative, _Version>('ofpay_abi_version'),
        stringFree =
            lib.lookupFunction<_FreeNative, _Free>('ofpay_string_free'),
        txIdFromPaymentJson = lib.lookupFunction<_StringFnNative, _StringFn>(
            'ofpay_tx_id_from_payment_json'),
        txIdFromPaymentCborHex = lib.lookupFunction<_StringFnNative, _StringFn>(
            'ofpay_tx_id_from_payment_cbor_hex'),
        paymentSigningBytes = lib.lookupFunction<_StringFnNative, _StringFn>(
            'ofpay_payment_signing_bytes'),
        allowanceSigningBytes = lib.lookupFunction<_StringFnNative, _StringFn>(
            'ofpay_allowance_signing_bytes'),
        allowanceHash = lib.lookupFunction<_StringFnNative, _StringFn>(
            'ofpay_allowance_hash'),
        encodeQr =
            lib.lookupFunction<_StringFnNative, _StringFn>('ofpay_encode_qr'),
        decodeQr =
            lib.lookupFunction<_StringFnNative, _StringFn>('ofpay_decode_qr'),
        verifyQr =
            lib.lookupFunction<_StringFnNative, _StringFn>('ofpay_verify_qr'),
        checkTxId =
            lib.lookupFunction<_StringFnNative, _StringFn>('ofpay_check_tx_id');

  static const supportedAbi = 2;

  final int Function() abiVersion;
  final void Function(Pointer<Utf8>) stringFree;
  final Pointer<Utf8> Function(Pointer<Utf8>) txIdFromPaymentJson;
  final Pointer<Utf8> Function(Pointer<Utf8>) txIdFromPaymentCborHex;
  final Pointer<Utf8> Function(Pointer<Utf8>) paymentSigningBytes;
  final Pointer<Utf8> Function(Pointer<Utf8>) allowanceSigningBytes;
  final Pointer<Utf8> Function(Pointer<Utf8>) allowanceHash;
  final Pointer<Utf8> Function(Pointer<Utf8>) encodeQr;
  final Pointer<Utf8> Function(Pointer<Utf8>) decodeQr;
  final Pointer<Utf8> Function(Pointer<Utf8>) verifyQr;
  final Pointer<Utf8> Function(Pointer<Utf8>) checkTxId;
}
```

`uint32_t` maps to `Uint32`/`int`; every other symbol is
`Pointer<Utf8> Function(Pointer<Utf8>)`.

### 3.5 Envelope, memory and errors

Every call returns a **fresh Rust string**; free it exactly once with
`ofpay_string_free`, never with `malloc.free`. Free the input you allocated.
Copy the Dart string (`toDartString()`) before freeing the output.

```dart
// lib/engine/pay_engine.dart
import 'dart:convert';
import 'dart:ffi';

import 'package:ffi/ffi.dart';

import 'bindings.dart';
import 'library.dart';

class PayEngineException implements Exception {
  const PayEngineException(this.code, this.message);
  final String code;
  final String message;

  @override
  String toString() => 'PayEngineException($code): $message';
}

final class PayEngine {
  PayEngine._(this._b) {
    final version = _b.abiVersion();
    if (version != EngineBindings.supportedAbi) {
      throw StateError(
        'OFPAY engine ABI $version, expected ${EngineBindings.supportedAbi}',
      );
    }
  }

  factory PayEngine.open() => PayEngine._(EngineBindings(openEngineLibrary()));

  final EngineBindings _b;

  // ---- creation / preflight ------------------------------------------------

  Map<String, dynamic> paymentSigningBytes(Map<String, Object?> payment) =>
      _json(_b.paymentSigningBytes, payment);

  Map<String, dynamic> allowanceSigningBytes(Map<String, Object?> allowance) =>
      _json(_b.allowanceSigningBytes, allowance);

  Map<String, dynamic> allowanceHash(Map<String, Object?> allowance) =>
      _json(_b.allowanceHash, allowance);

  Map<String, dynamic> txIdFromPayment(Map<String, Object?> payment) =>
      _json(_b.txIdFromPaymentJson, payment);

  Map<String, dynamic> encodeQr({
    required Map<String, Object?> payment,
    required String paymentSignatureHex,
    required Map<String, Object?> allowance,
    required String allowanceSignatureHex,
  }) =>
      _json(_b.encodeQr, {
        'payment': payment,
        'payment_signature_hex': paymentSignatureHex,
        'allowance': allowance,
        'allowance_signature_hex': allowanceSignatureHex,
      });

  Map<String, dynamic> checkTxId({
    required Map<String, Object?> payment,
    required String submittedTxId,
  }) =>
      _json(_b.checkTxId, {
        'payment': payment,
        'submitted_tx_id': submittedTxId,
      });

  // ---- decode / verify -----------------------------------------------------

  Map<String, dynamic> decodeQr(String qrHex) =>
      _plainJson(_b.decodeQr, qrHex);

  Map<String, dynamic> verifyQr({
    required String qrHex,
    required String issuerPublicHex,
    required String devicePublicHex,
    required int serverNow,
    required String expectedChainContext,
  }) =>
      _json(_b.verifyQr, {
        'qr_hex': qrHex,
        'issuer_public_hex': issuerPublicHex,
        'device_public_hex': devicePublicHex,
        'server_now': serverNow,
        'expected_chain_context': expectedChainContext,
      });

  // ---- plumbing ------------------------------------------------------------

  Map<String, dynamic> _json(
    Pointer<Utf8> Function(Pointer<Utf8>) fn,
    Object input,
  ) =>
      _plainJson(fn, jsonEncode(input));

  Map<String, dynamic> _plainJson(
    Pointer<Utf8> Function(Pointer<Utf8>) fn,
    String input,
  ) {
    final inputPtr = input.toNativeUtf8();
    Pointer<Utf8> output = nullptr;
    try {
      output = fn(inputPtr);
      if (output == nullptr) {
        throw const PayEngineException('ENGINE_NULL', 'engine returned null');
      }
      final decoded = jsonDecode(output.toDartString());
      if (decoded is! Map<String, dynamic>) {
        throw const PayEngineException(
          'PAYLOAD_MALFORMED',
          'engine returned a non-object envelope',
        );
      }
      if (decoded['ok'] != true) {
        final error = decoded['error'];
        final code = (error is Map && error['code'] is String)
            ? error['code'] as String
            : 'ENGINE_ERROR';
        final message = (error is Map && error['message'] is String)
            ? error['message'] as String
            : 'engine call failed';
        throw PayEngineException(code, message);
      }
      final data = decoded['data'];
      if (data is! Map<String, dynamic>) {
        throw const PayEngineException(
          'PAYLOAD_MALFORMED',
          'engine returned no data object',
        );
      }
      return data;
    } finally {
      if (output != nullptr) _b.stringFree(output);
      malloc.free(inputPtr);
    }
  }
}
```

Rules that prevent crashes/leaks:

- Never `malloc.free` an engine string; never `ofpay_string_free` your input.
- Never read the pointer after freeing it. `toDartString()` copies.
- Inputs are capped at **64 KiB**; a real QR is ≤ 800 bytes. Keep JSON small.
- The functions are stateless, reentrant and lock-free; they are safe on any
  thread. Do FFI on the main isolate until profiling says otherwise. If you move
  it to an isolate, open the library **inside** that isolate (`DynamicLibrary`
  handles are not portable), and only send `Uint8List`/`String` across.
- A Rust panic aborts the process; malformed input never panics, it returns
  `PAYLOAD_MALFORMED`.

### 3.6 Raw-bytes QR gotcha

`ofpay_encode_qr` returns `qr_hex` for **raw `OFPAY1` bytes**. `qr_flutter`'s
`QrImageView(data: …)` encodes a Dart `String` as UTF-8; passing
`String.fromCharCodes(bytes)` corrupts bytes ≥ 0x80.

**Decided (C5, `FFI.md` §5 `ofpay_encode_qr`): the QR carries the raw bytes.** Render
`hexDecode(qr_hex)` in QR byte mode — a `Uint8List` input, never the hex string.

Implemented in `lib/widgets/ofpay_qr_view.dart`: `hexToBytes(qrHex)` →
`QrCode.fromUint8List(data:, errorCorrectLevel: QrErrorCorrectLevel.M)` →
`QrPainter.withQr` at 220 px, with `qr: ^3.0.3` as a direct dependency. The only string path
left is the unsigned `OFPAY_RECV:` / `OFPAY_PAY:` demo fallback, used when `qrHex` is empty.

Acceptance: scan the rendered code with the scanning plugin, compare the scanned bytes to
`hexDecode(qr_hex)` — they must be equal for 200 random payloads and for
`tests/vectors/v1/vectors.json` → `payment_qr.hex`.

Likewise, the scanner must expose **raw bytes** (or parse byte mode). Do not
round-trip through a `String` on the scan path. `lib/screens/scanner_screen.dart` reads
`Barcode.rawDecodedBytes` (handling both `DecodedBarcodeBytes` and
`DecodedVisionBarcodeBytes`) and falls back to `Barcode.rawBytes`; `rawValue` is never used.

---

## 4. Work packages (mobile)

Order matters: WP-1 unblocks everything; WP-2/3 need §2.1/§2.3; WP-6 needs §2.4.

| ID | Package | Depends | Size |
| --- | --- | --- | --- |
| WP-1 | Platform build + FFI bindings + golden-vector test | §2.5 (iOS) | M |
| WP-2 | Device identity: key generation, secure storage, signer plugin | §2.3 | M |
| WP-3 | Enrolment + rotation (`challenge` → sign → `POST /devices`) | §2.1, WP-2 | S |
| WP-4 | Allowance: fetch, reconstruct `Allowance`, hash, persist | WP-1, WP-3 | S |
| WP-5 | Payment creation + QR render (replace mocks) | WP-2, WP-4 | M |
| WP-6 | Scanner + offline verify + incoming state | §2.4, WP-1 | M |
| WP-7 | SQLite: allowances, pending sends, incoming, counters, last server time | WP-4 | M |
| WP-8 | Auth/session, HTTP client, clock, retry/backoff | — | S |
| WP-9 | Sync + per-item results + status polling + honest UI | WP-5, WP-7, WP-8 | M |
| WP-10 | Tests, CI native build, two-device demo | all | M |

### WP-1 — Build and bind

- Add `ffi`; create `lib/engine/{library,bindings,pay_engine}.dart` (§3).
- Add `tool/build_android.sh` and `tool/build_ios.sh`; document them in
  `apps/mobile/README.md`.
- Add `test/engine_ffi_test.dart`:
  - `ofpay_abi_version() == 2`;
  - run `tests/vectors/v1/vectors.json` through
    `decodeQr`, `verifyQr`, `txIdFromPayment`;
  - assert `PAYLOAD_MALFORMED` for bad hex/null-ish input.
- **Done when:** `flutter test` passes locally with the host `.so` via
  `OFPAY_ENGINE_LIB`, and an Android debug build loads the library on a device.

### WP-2 — Key and signer

- Create a plugin (or platform channels in `apps/mobile`) with the interface in
  §2.3. Android: Kotlin; iOS: Swift + CryptoKit.
- Store only a key handle/alias in Dart. Never return the seed.
- Expose `publicKey`, `sign`, `delete`, and a `keyId` computed by the engine
  (§2.1), not by SHA-256 in Dart.
- Add native unit tests: sign a known message, verify with the engine's public
  key; assert the signature is 64 bytes; assert the key survives an app restart.
- **Done when:** a test vector signature verifies in Rust and on the server.

### WP-3 — Enrolment and rotation

Flow for `POST /devices`:

1. `GET /devices/challenge` → base64 32-byte nonce, RFC 3339 expiry.
2. Build `Challenge` JSON: `user_id` (16 bytes), `device_id` (16 bytes),
   `public_key` (32 bytes), `challenge` (nonce), `schema_version: 1`.
3. `ofpay_challenge_signing_bytes(challenge)` → bytes.
4. `deviceSigner.sign(bytes)` → 64 bytes.
5. `POST /devices` with `device_id`, `key_id` (engine), `algorithm: "Ed25519"`,
   `public_key_b64`, `proof_b64`.

Rotation uses `POST /devices/{device_id}/keys` with the **new** key and the same
proof shape (no `device_id` in the body). Keep the same `device_id` and counter
lineage; delete the old key only after the server confirms.

**Done when:** register → enrol → `/wallets/me` returns the wallet; a second
rotation succeeds and the old key stops authorising new payments.

### WP-4 — Allowance

`POST /allowances {device_id, amount_minor}` → `data`:

```json
{ "allowance_id": "uuid", "nonce": "base64-32B", "max_amount_minor": 3000,
  "consumed_minor": 0, "mode": "multi_spend", "not_before": 1730000000,
  "expires_at": 1730001800, "signature_b64": "…", "issuer_key_id": "hex-8B" }
```

The response omits `wallet_id`, `device_id`, `key_id` and `currency`; the client
already knows them. Reconstruct the engine `Allowance` **exactly**:

```dart
final allowance = {
  'schema_version': 1,
  'issuer_key_id': issuerKeyIdHex,
  'allowance_id': uuidToHex16(allowanceId),
  'nonce': base64ToHex(nonceB64),
  'wallet_id': uuidToHex16(myWalletId),
  'device_id': uuidToHex16(myDeviceId),
  'key_id': enrolmentKeyIdHex,
  'max_amount_minor': maxAmountMinor,
  'currency': 'GHS',
  'not_before': notBefore,
  'expires_at': expiresAt,
  'mode': mode,
};
final hash = engine.allowanceHash(allowance)['allowance_hash_hex'];
```

Any wrong byte (wallet, device, key, currency, mode) changes the hash and the
server answers `ALLOWANCE_MISMATCH`. Store the allowance JSON + signature and the
issuer public key (`/config/keys`, matched by `issuer_key_id`) with it.
`consumed_minor` is the server's consumed total; keep the larger of that and the
local unsynced spend when refreshing so local spend is never reset.

**Done when:** the hash matches a server-produced/reference QR, and expiry is
enforced locally as advisory.

### WP-5 — Payment + QR

```dart
final counter = await store.nextCounter();        // persisted BEFORE use
final now = clock.nowUnix();                      // last server time + monotonic
final payment = {
  'schema_version': 1,
  'allowance_id': allowance['allowance_id'],
  'allowance_nonce': allowance['nonce'],
  'allowance_hash': hash,
  'sender_wallet_id': myWalletIdHex,
  'sender_device_id': myDeviceIdHex,
  'sender_key_id': myKeyIdHex,
  'recipient_wallet_id': recipientWalletIdHex,    // from the scanned wallet-ID QR
  'amount_minor': amountMinor,                    // integer pesewas, > 0
  'currency': 'GHS',
  'counter': counter,
  'created_at_device': now,
  'expires_at': min(now + paymentTtl, allowanceExpiresAt),
  'chain_context': chainContext,                  // pinned/config (§2.6)
};

final signing = engine.paymentSigningBytes(payment)['signing_bytes_hex'];
final signature = await deviceSigner.sign(hexDecode(signing));
final qrHex = engine.encodeQr(
  payment: payment,
  paymentSignatureHex: hex(signature),
  allowance: allowance,
  allowanceSignatureHex: hex(base64Decode(signatureB64)),
)['qr_hex'];
```

Persist the intent + counter + `tx_id` before showing the QR. If the app dies
after showing but before persisting, the counter gap is harmless; reuse is not
(server CAS `counter > last_counter`). Never decrement or reset a counter, even
across same-device key rotation.

**Done when:** the rendered QR decodes back to the same `tx_id` and fields, and
`POST /transactions/verify` accepts it while online.

### WP-6 — Scan and verify

1. Scanner → raw bytes; preview with `decodeQr(hex(bytes))` (never trust the
   preview).
2. Resolve issuer key by `issuer_key_id` (pinned build copy + `/config/keys`).
3. Resolve sender `device_public_hex` (§2.4).
4. Call `verifyQr(qrHex, issuerPublicHex, devicePublicHex, serverNow,
   expectedChainContext)`.
5. Check `recipient_wallet_id == my wallet`.
6. Only then show `LOCALLY_VERIFIED` and store as **incoming**.

Show only engine-returned fields. Never render a QR string that was not produced
by the engine, and never show "paid" at this point.

### WP-7 — SQLite

Minimum tables (SQLite, not Postgres):

| Table | Purpose |
| --- | --- |
| `device` | device id, key alias, key id, counter, enrolled_at |
| `allowances` | signed allowance JSON, hash, expiry, consumed (best effort), device_id |
| `outgoing` | `tx_id`, QR bytes, payment JSON, state, created_at, attempts, `batch_id` (idempotency key), amount, allowance id, `next_attempt_at`, `last_error` |
| `incoming` | `tx_id`, QR bytes, amount, sender wallet, state, seen_at |
| `meta` | `server_time`, `chain_context`, `issuer_keys`, `wallet_balance_minor`, pending allowance idempotency key/fingerprint (token in secure storage) |

Use WAL; wrap mutations in transactions; never store the private key or session
token in SQLite. The schema is at version 3; the v2→v3 migration adds the
outgoing outbox retry/idempotency columns so existing installs keep pending rows.

### WP-8 — Auth, HTTP, clock

- `POST /auth/register` / `/auth/login`; store the opaque token in
  `flutter_secure_storage` (Keychain/Keystore-backed), never in SQLite/logs.
  Legacy plaintext `SharedPreferences` auth keys are migrated and removed.
- On startup restore the token, `user_id` and `wallet_id` from secure storage,
  then hydrate the device, local allowance, cached issuer keys/`chain_context`
  and last balance from secure storage/SQLite before showing the signed-in UI.
  Refresh from the network when reachable without blocking offline startup.
- Logout clears the token and device seed from secure storage, deletes local
  SQLite rows (`device`, `allowances`, `outgoing`, `incoming`, `meta`) and
  clears in-memory caches. Android backup is disabled (`allowBackup="false"`
  plus data-extraction rules) so wallet state cannot be restored elsewhere.
- Every response: parse `{data, meta}` or `{error, meta}`; branch on
  `error.code`; keep `meta.server_time` as the trusted clock.
- The server-time anchor advances only with the in-process monotonic clock. After a
  relaunch, discard a persisted anchor and require a fresh `meta.server_time` before
  offline payment creation or verification; never trust wall-clock movement to
  advance the anchor.
- On 401: clear the token and return to login. On `PAYLOAD_MALFORMED` /
  `SCHEMA_UNSUPPORTED`: do not retry, surface a version error.
- Retry only transient codes (`RATE_LIMITED`, `INTERNAL`, network,
  `BLOCKCHAIN_UNAVAILABLE` where relevant) with jittered exponential backoff and
  a cap. Respect `Idempotency-Key` on mutating calls.

### WP-9 — Sync and honest status

Sender only: batch outgoing items as

```json
{ "batch_id": "uuid-v4",
  "items": [ { "tx_id": "hex", "qr_b64": "base64(OFPAY1 bytes)" } ] }
```

Add `Idempotency-Key: <uuid-v4>`; reuse the same key and body on retry.

Each outgoing payment is persisted before it is shown or synced with a
generated `batch_id` stored on its row. That id is the body `batch_id` **and**
the `Idempotency-Key` for the initial sync and every background retry, even
after an app restart. `POST /allowances` also sends a persisted idempotency
key so retrying a timed-out issuance cannot reserve twice; the key is cleared
once issuance succeeds.

Per-item results:

| `status` | Meaning in UI |
| --- | --- |
| `BLOCKCHAIN_SUBMISSION` (`chain_status: held`) | Sent, waiting out the 5-minute contest window |
| `REVIEW_REQUIRED` (+`review_id`) | Conflict; needs an admin; show the review id (spend stays reserved) |
| `REJECTED` (+`code`) | Terminal; show the code, keep the record and refund local reserved spend once |
| `CONFLICT` / `EXPIRED` | Terminal failure; same local handling and refund as `REJECTED` |
| `DUPLICATE_TX` (code) | Already known; apply the returned stored status |

HTTP 200 alone is not acceptance. A missing item, an unknown status, a
`REJECTED` item carrying a transient code (`INTERNAL`, `RATE_LIMITED`,
`BLOCKCHAIN_UNAVAILABLE`), a network failure, or any non-200 response
(`409 IDEMPOTENCY_CONFLICT` included) keeps the row in `PENDING_SYNC`, records
`attempts`/`last_error` and schedules `next_attempt_at` with exponential
backoff. One row failing never aborts the cycle or stops the retry timer.
Terminal rejection transitions are atomic in SQLite and release the allowance
spend reserved for that payment exactly once.

Then poll `GET /blockchain/transaction/{tx_id}` with backoff until the server
reports `state: RECONCILED` (the response's `state` is the transaction state;
`chain_status` is only the outbox status). Poll `BLOCKCHAIN_SUBMISSION` and
`REVIEW_REQUIRED` rows, and reconcile the recipient's `LOCALLY_VERIFIED` rows
from the same endpoint, stopping while offline. Do not mark settled on sync
acceptance. Do not poll in a tight loop; batch and back off while offline.

**Recipient caveat (D6 resolved — sender-only sync):** the API accepts a sync
batch only from the **sender's** authenticated device (`sync` checks
`sender_device_id` belongs to the caller). The recipient never calls
`/transactions/sync`; they verify the QR offline, bind `recipient_wallet_id` to
their own wallet, persist it once as `LOCALLY_VERIFIED`, and poll
`GET /transactions` (direction `received`) until the sender's sync appears and
settles. If product later wants recipient-initiated upload, that requires a new
endpoint and auth contract, not a mobile workaround.

### WP-10 — Tests, CI, demo

- FFI golden-vector + negative tests (bad hex, wrong signature, wrong chain
  context, expired, replay).
- Widget/state tests for every screen state: empty, loading, offline, verified,
  rejected, review, settled.
- CI: the `android-build` job cross-compiles the Rust library and runs
  `flutter build apk --debug`; the `flutter` job builds the host
  `payment-engine-ffi` library and runs `flutter test` with `OFPAY_ENGINE_LIB` so
  the FFI-backed tests execute instead of skipping.
- Two-device acceptance: payment over QR while both are in airplane mode →
  recipient shows `LOCALLY_VERIFIED` → sender syncs → status moves to
  `BLOCKCHAIN_SUBMISSION` → `RECONCILED`; double-spend simulation shows one
  `REVIEW_REQUIRED`.

---

## 5. API calls the app must make

All responses use the envelope from `API.md` §1: `{ "data": …, "meta": {
"request_id", "server_time" } }` or `{ "error": { "code", "message", "details" },
"meta": … }`. `meta.server_time` is the phone's only trusted clock.

| Call | Request | Response `data` |
| --- | --- | --- |
| `POST /auth/register` | `{phone_e164, password, display_name}` | `user_id`, `wallet_id`, `token`, `expires_at` (RFC 3339) |
| `POST /auth/login` | `{phone_e164, password}` | `token`, `expires_at` |
| `GET /devices/challenge` | — | `challenge` (base64 32 B), `expires_at` |
| `POST /devices` | `{device_id, key_id, algorithm:"Ed25519", public_key_b64, proof_b64}` | `device_id`, `key_id`, `status` |
| `POST /devices/{id}/keys` | `{key_id, algorithm, public_key_b64, proof_b64}` | same shape |
| `POST /devices/{id}/revoke` | — (admin) | `device_id`, `status` |
| `GET /config/keys` | — | `keys: [{key_id, public_key_b64, algorithm}]` |
| `GET /wallets/me` | — | `wallet_id`, `available_minor`, `reserved_minor`, `version` |
| `GET /wallets/balance` | — | `available_minor`, `reserved_minor`, `as_of` |
| `POST /allowances` | `{device_id, amount_minor}` + `Idempotency-Key` | `AllowanceResponse` (§WP-4) |
| `GET /allowances/active` | `?device_id=` | `allowances: [...]` |
| `POST /transactions/verify` | `{tx_id, qr_b64}` | `valid`, optional `code` |
| `POST /transactions/sync` | `{batch_id, items:[{tx_id, qr_b64}]}` + `Idempotency-Key` | `batch_id`, `items:[{tx_id,status,code?,chain_status?,review_id?}]` |
| `GET /transactions` | `?status=&cursor=&limit=` | `transactions: [...]`, `next_cursor` |
| `GET /transactions/{tx_id}` | — | full record |
| `GET /transactions/{tx_id}/reconciliation` | — | `events: [...]` |
| `GET /blockchain/transaction/{tx_id}` | — | `state`, `chain_status`, `blockchain_tx_hash`, `block_number`, `confirmed_at` |

### Encoding conversions (get these exactly right)

| Value | Wire form | Dart |
| --- | --- | --- |
| UUID (`user_id`, `wallet_id`, `device_id`, `allowance_id`) | canonical UUID string | 16 raw bytes = hex without hyphens; must match `Uuid::as_bytes()` |
| Byte fields in engine JSON | lower-case hex | `hexEncode` / `hexDecode`; accept either case on input |
| `nonce`, `public_key_b64`, `signature_b64`, `qr_b64` | standard base64 (padded) | `base64Decode`; normalise base64url for `qr_b64` if the scanner emits it |
| `key_id`, `issuer_key_id` | 8-byte hex | `hexDecode` → 8 bytes |
| `amount_minor` | integer pesewas | `int`; never double/float |
| Signed-payload timestamps | `int64` Unix **seconds** | `int` |
| Envelope timestamps | RFC 3339 UTC string | parse to `DateTime`, `.toUtc()` |
| Hashes/signatures | 32 B / 64 B | hex or base64 depending on the call |

Add tiny helpers (`hexEncode`, `hexDecode`, `uuidToHex16`, `base64ToHex`) in
`lib/engine/bytes.dart`, unit-test them, and keep them free of crypto logic — the
engine owns encoding and hashing.

---

## 6. End-to-end flows

### 6.1 First run

1. `POST /auth/register` → store token (secure storage), `user_id`, `wallet_id`.
2. Generate the device key (WP-2); compute `key_id` with the engine (§2.1).
3. `GET /devices/challenge` → sign the `Challenge` (§WP-3) → `POST /devices`.
4. `GET /wallets/me` → show balance; store `wallet_id`.
5. `GET /config/keys` → cache issuer keys; pin a build copy.

### 6.2 Get an allowance (online)

`POST /allowances` → reconstruct `Allowance` → `ofpay_allowance_hash` → persist.
The reserve is taken immediately; unused funds return at `expires_at + 5 min`.

### 6.3 Send (offline)

Recipient shows wallet-ID QR → sender scans → sender enters amount → build
`Payment` → signing bytes → device sign → `ofpay_encode_qr` → render raw bytes.
Persist counter + intent before display. State: `CREATED` → `READY`.

### 6.4 Receive (offline)

Scan → `decodeQr` preview → `verifyQr` with issuer key, sender key, last server
time, chain context → check `recipient_wallet_id` → store `LOCALLY_VERIFIED`,
clearly labelled "verified locally, not settled". If the sender key or a fresh
server time is missing, show "connect once to verify" rather than guessing.

### 6.5 Sync and settle

Sender (online): `POST /transactions/sync` with the pending batch → store
per-item status → poll `GET /blockchain/transaction/{tx_id}` until `confirmed`.
Recipient: poll `GET /transactions` and select `direction == "received"` until
the incoming item appears, then track its chain status. Only
`RECONCILED`/`confirmed` means money moved.

---

## 7. Mobile security rules

**Do**

- Call the engine for every canonical encoding/hash; never hand-build CBOR.
- Free every engine string with `ofpay_string_free`; free your input buffers.
- Keep the private key/seed in native storage; sign native; return only signatures.
- Persist the counter and intent **before** showing a QR; never reuse/decrement.
- Treat `meta.server_time` + monotonic elapsed as "now"; device wall clock is
  advisory (`created_at_device`).
- Show `LOCALLY_VERIFIED` ≠ `RECONCILED`; settlement is on chain confirmation.
- Pin issuer keys in the build and refresh from `/config/keys`; match by
  `key_id`.
- Use TLS; never disable certificate validation for convenience. Release builds
  require `--dart-define=OFPAY_API_BASE_URL=https://...` (`ApiConfig` rejects
  cleartext non-loopback hosts and has no release default); Android release
  declares `INTERNET` and blocks cleartext via `network_security_config.xml`.
  Debug builds may reach the local emulator/loopback backend over HTTP only.
- Sign release APKs with `apps/mobile/android/key.properties` (gitignored);
  never fall back to the debug key.
- Clear tokens/keys on logout and on `DEVICE_KEY_REVOKED`.

**Don't**

- Don't implement Ed25519, SHA-256, CBOR or domain strings in Dart.
- Don't log QR bytes, seeds, tokens or full payment JSON; redact `tx_id` if needed.
- Don't accept a QR because it parses; verify signatures first.
- Don't mark a payment paid because sync returned `200`; wait for `confirmed`.
- Don't reset the counter on key rotation; don't reuse a counter after a crash.
- Don't trust camera text; use raw bytes and the engine.
- Don't claim rooted-device resistance; document the software fallback (threat
  model limitation 5).

---

## 8. Test plan and definition of done

**FFI (Dart, host library):**

- ABI version is 2; refuse anything else.
- Golden vectors: decode, verify, tx_id, allowance hash, encode round-trip.
- Negative: tampered bytes, wrong issuer/device key, wrong chain context, expired,
  replayed counter, 64 KiB+ input, non-UTF-8, empty.
- Memory: run 10k calls under `flutter test` and confirm no unbounded RSS growth.

**App:**

- State machine tests for `CREATED`, `READY`, `LOCALLY_VERIFIED`,
  `PENDING_SYNC`, `SUBMITTED`, `REVIEW_REQUIRED`, `REJECTED`, `RECONCILED`,
  `EXPIRED`.
- Offline/online transitions: airplane mode create/verify; reconnect sync;
  kill/restart mid-payment keeps a monotonically increasing counter.
- Clock skew: device clock +1 day must not extend an allowance or payment.

**Acceptance for workstream A:**

1. Two physical devices complete a GH₵30 payment fully offline; the recipient
   verifies and both `tx_id`s match.
2. The sender syncs; the item reaches `BLOCKCHAIN_SUBMISSION`, then `confirmed`,
   and the recipient sees `RECONCILED` with the right balance.
3. The double-spend simulation yields one `REVIEW_REQUIRED`, not two credits.
4. Rotation: old key cannot authorise new payments; the counter continues.
5. CI builds the native library and the APK; `flutter test` covers the FFI
   vectors.
6. No mock payloads remain in `lib/` (grep for literal `OFPAY1`, "Ama", "Kwame").

---

## 9. Decisions needed

| # | Decision | Options | Owner | Blocks |
| --- | --- | --- | --- | --- |
| D1 | Challenge/key-id ABI additions (§2.1) | add the two symbols | C | WP-3 |
| D2 | Signing surface (§2.3) | native plugin vs `ofpay_sign(handle)` | A + C | WP-2 |
| D3 | Sender public key transport (§2.4) | wallet-ID v2 / API lookup / separate payload | C + B | WP-6 |
| D4 | Wallet-ID QR (§2.2) | signed engine QR vs unsigned UUID MVP | C + product | Stage 2 |
| D5 | `chain_context` exposure (§2.6) | add to `/config/keys` | B | WP-1/WP-6 |
| D6 | Recipient upload | **Resolved:** keep sender-only sync; recipient stores locally and polls history | B + product | WP-9 |
| D7 | iOS `staticlib` (§2.5) | add crate type | C | iOS build |

---

## 10. Suggested PR sequence

1. **C:** `feat(ffi): challenge signing bytes, key id, staticlib` (D1, D7).
2. **A:** `feat(mobile): bind payment engine` (WP-1) — pure Dart + build scripts + tests.
3. **A:** `feat(mobile): device signer plugin` (WP-2).
4. **C/B:** wallet-ID + sender-key decision (D3, D4), then **A:** WP-6.
5. **A:** WP-3→WP-5, then WP-7→WP-9 in order.
6. **A/DevOps:** CI native build + two-device demo (WP-10).

Keep each PR to one work package; the app is small enough that mixing FFI,
crypto and storage in one branch will be unreviewable.

---

## Appendix A — Current ABI v2 cheat sheet

| Symbol | Input | Output `data` |
| --- | --- | --- |
| `ofpay_abi_version()` | — | `u32` = 2 (not JSON) |
| `ofpay_string_free(ptr)` | pointer | — |
| `ofpay_tx_id_from_payment_cbor_hex(hex)` | hex CBOR | `{tx_id}` |
| `ofpay_tx_id_from_payment_json(json)` | Payment | `{tx_id}` |
| `ofpay_payment_signing_bytes(json)` | Payment | `{signing_bytes_hex}` |
| `ofpay_allowance_signing_bytes(json)` | Allowance | `{signing_bytes_hex}` |
| `ofpay_allowance_hash(json)` | Allowance | `{allowance_hash_hex}` |
| `ofpay_encode_qr(json)` | payment + sig + allowance + sig | `{qr_hex}` |
| `ofpay_decode_qr(qr_hex)` | hex | preview fields |
| `ofpay_verify_qr(json)` | qr + keys + time + context | `{tx_id, amount_minor, …}` |
| `ofpay_check_tx_id(json)` | payment + submitted id | `{valid:true}` |

Payment/Allowance field names and fixed lengths are in `FFI.md` §5.5; do not
rename them. Hex in, hex out; timestamps `int64` seconds; amounts `u64` pesewas.

## Appendix B — Error → UI

| Code | Action |
| --- | --- |
| `PAYLOAD_MALFORMED`, `SCHEMA_UNSUPPORTED` | Terminal; "Unsupported payment / update the app" |
| `SIGNATURE_INVALID`, `ALLOWANCE_SIGNATURE_INVALID` | Reject; do not retry |
| `TX_ID_MISMATCH` | Reject; log `tx_id` only |
| `AMOUNT_INVALID`, `ALLOWANCE_MISMATCH` | Show a specific message; do not retry |
| `EXPIRED` | "Allowance expired"; fetch a new one |
| `COUNTER_REPLAY`, `ALLOWANCE_EXHAUSTED` | Conflict; keep the record, show review |
| `DUPLICATE_TX` | Show the stored status |
| `DUPLICATE_TX_DIFFERENT_PAYLOAD` | Conflict; do not retry |
| `AUTH_INVALID`, `AUTH_EXPIRED` | Log in again |
| `DEVICE_NOT_REGISTERED`, `DEVICE_KEY_REVOKED` | Re-enrol |
| `BLOCKCHAIN_UNAVAILABLE`, `RATE_LIMITED`, `INTERNAL` | Transient; back off and retry |

## Appendix C — Envelope examples

```json
// success
{ "data": { "wallet_id": "…", "available_minor": 497000,
            "reserved_minor": 3000, "version": 4 },
  "meta": { "request_id": "…", "server_time": "2026-12-09T10:00:00Z" } }
```

```json
// error
{ "error": { "code": "EXPIRED", "message": "allowance has expired" },
  "meta": { "request_id": "…", "server_time": "2026-12-09T10:00:00Z" } }
```

```json
// engine
{ "ok": false, "error": { "code": "SIGNATURE_INVALID", "message": "…" } }
```
