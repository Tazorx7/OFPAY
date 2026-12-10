# ofpay_app

Flutter client for OFPAY: offline-first, QR-based payments. The app shows QR
payloads, scans them, verifies payments locally and queues them for sync.

## Status

Wired to the engine, the API and a real Ed25519 device key:

- **Engine FFI** — all 17 ABI-v2 symbols bound in `lib/engine/` (`PayEngine` wrapper,
  envelope/memory handling, ABI guard). The engine owns canonical CBOR, domain
  separation and hashing; Dart never re-implements them.
- **Device key** — `lib/core/ed25519.dart` (Ed25519 via `package:cryptography`, pure
  Dart). The 32-byte seed lives in `flutter_secure_storage` and never crosses the FFI
  boundary; `DeviceSigner` exposes only the 32-byte public key and 64-byte signatures.
  See `docs/MOBILE_INTEGRATION.md` §2.3 for the trade-off and the Keystore/Keychain
  plugin it is designed to be swapped for.
- **Flows** — sign-in, device enrolment/rotation, allowance request, payment signing +
  `OFPAY1` QR, `OFPAYW1` wallet card display/verification, offline verify, SQLite
  persistence and sync with per-item server outcomes. `lib/state/wallet_state.dart`
  holds the state machine; every screen reads from it.
- **Tests** — `flutter test` (20 tests): RFC 8032 vectors, the committed engine vectors
  (Dart reproduces the Rust signatures byte-for-byte), currency arithmetic, receiver
  verification and widget tests.

**Remaining before a device demo** (tracked in `docs/MOBILE_INTEGRATION.md` WP-1/WP-6/WP-10):

1. Native packaging (Android only for this milestone): no `tool/build_android.sh` and no
   `jniLibs` are checked in, and CI does not cross-compile, so a device build has no
   `libpayment_engine_ffi.so` to load (`openEngineLibrary()` reads `OFPAY_ENGINE_LIB`,
   then falls back to the bundled library name). Without it the app keeps working but
   cannot sign real payments. iOS is out of scope for this milestone; the crate already
   builds a `staticlib` and the loader keeps its `Platform.isIOS` branch, so it can be
   picked up later without rework.
2. A camera scanner: `qr_flutter` only renders, so scanning is still simulated in the
   UI; wire a byte-mode scanner into `pay_screen.dart` / `check_payment_screen.dart`.
3. The two-device airplane-mode acceptance run (WP-10).

## Layout

```text
lib/
├── main.dart            app entry, wiring, sign-in gate
├── core/                api_client, api_config, currency, ed25519, encoding, theme
├── engine/              library loader, dart:ffi bindings, PayEngine wrapper
├── models/              api DTOs, allowances, QR payloads, transactions
├── screens/             10 screens (sign-in, wallet, pay, confirm, ready, receive,
│                        check payment, request allowance, activity, security)
├── services/            auth, devices, wallets, SQLite database, device signer
├── state/               WalletState — the single state machine the screens read
└── widgets/             shared cards, buttons, badges, alerts, navbar
```

## Run and test

```bash
flutter pub get
dart format --output=none --set-exit-if-changed .
flutter analyze
flutter test
```

For a host engine build (desktop/CI), build the ABI and point the loader at it:

```bash
cargo build -p payment-engine-ffi
OFPAY_ENGINE_LIB=$PWD/../../target/debug/libpayment_engine_ffi.so flutter test
```

Without the library the app still starts and the UI works; signing, QR encoding and
verification are unavailable, so payments fall back to the unsigned local path.
