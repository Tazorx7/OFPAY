# ofpay_app

Flutter client for OFPAY: offline-first, QR-based payments. The app shows QR
payloads, scans them, verifies payments locally and queues them for sync.

## Status

Wired to the engine, the API and a real Ed25519 device key:

- **Engine FFI** — all 17 ABI-v2 symbols bound in `lib/engine/` (`PayEngine` wrapper,
  envelope/memory handling, ABI guard). The engine owns canonical CBOR, domain
  separation and hashing; Dart never re-implements them.
- **Device key** — `lib/core/ed25519.dart` (Ed25519 via `package:cryptography`, pure
  Dart, app-process signer). The 32-byte seed lives in `flutter_secure_storage` and never
  crosses the FFI boundary; `DeviceSigner` exposes only the 32-byte public key and 64-byte
  signatures. A hardware-backed Keystore/StrongBox signer is the documented upgrade path,
  not shipped — see `docs/MOBILE_INTEGRATION.md` §2.3 for the trade-off.
- **Flows** — sign-in, device enrolment/rotation, allowance request, payment signing +
  `OFPAY1` QR, `OFPAYW1` wallet card display/verification, camera scan, offline verify with
  server-anchored time, SQLite persistence and sync with per-item server outcomes.
  `lib/state/wallet_state.dart` holds the state machine; every screen reads from it.
- **Rendering** — signed payloads are drawn as raw bytes in QR byte mode
  (`lib/widgets/ofpay_qr_view.dart`, `QrCode.fromUint8List`, EC M, 220 px); hex text is
  never rendered. The scanner reads raw bytes, never `Barcode.rawValue`.
- **Time** — `lib/services/server_clock.dart` anchors `meta.server_time` against a monotonic
  reference persisted in SQLite, and refuses to create or verify payments when the anchor is
  unknown or stale, so moving the device clock cannot revive an expired QR.
- **Tests** — 86 Dart tests: RFC 8032 vectors, the committed engine vectors (Dart
  reproduces the Rust signatures byte-for-byte), server-clock cases, currency arithmetic,
  sync/outbox and receiver verification, device-key validity, widget states and FFI
  binding tests. 80 run without the native engine; the 6 FFI-backed tests skip unless
  `OFPAY_ENGINE_LIB` points at a host build. CI builds the host engine and sets it so all
  86 execute; `dart format`, `flutter analyze --fatal-infos --fatal-warnings` and
  `flutter test` are the CI checks.

**Android packaging (A1/D0):** `apps/mobile/tool/build_android.sh` cross-compiles
`libpayment_engine_ffi.so` for `arm64-v8a`, `armeabi-v7a` and `x86_64` into the gitignored
`android/app/src/main/jniLibs/`, then runs `flutter pub get` and `flutter build apk` (`--debug`
or `--release`, optional `--api-base-url`). Setup prerequisites and the two-phone runbook are
in [`docs/DEVICE_TESTING.md`](../../docs/DEVICE_TESTING.md); CI's `android-build` job runs the
same steps and uploads `app-debug-apk`.

`openEngineLibrary()` reads `OFPAY_ENGINE_LIB`, then falls back to the bundled library name.
Without the library, signing, QR encoding and verification fail closed with an explicit error.
iOS is out of scope for this milestone; the crate already builds a `staticlib` and the loader
keeps its `Platform.isIOS` branch, so it can be picked up later without rework.

**Remaining before a device demo** (tracked in `docs/MOBILE_REMAINING.md`):

1. On-device acceptance (E3): `lib/screens/scanner_screen.dart` is wired to `mobile_scanner`,
   but nothing has run the two-phone airplane-mode matrix yet.
2. On-device QR density and latency numbers (E12) and the E3 evidence log.
3. Hosting: testers need the API reachable over HTTPS and an APK built with that
   `--api-base-url`; full `RECONCILED` settlement also needs the Besu/QBFT + notary + chain
   worker (D-notary). See [`docs/DEVICE_TESTING.md`](../../docs/DEVICE_TESTING.md) §1.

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

tool/
└── build_android.sh     cross-compile FFI libraries and build an APK
```

## Run and test

```bash
flutter pub get
dart format --output=none --set-exit-if-changed .
flutter analyze --fatal-infos --fatal-warnings
flutter test
```

For a host engine build (desktop/CI), build the ABI and point the loader at it so the
FFI-backed tests execute:

```bash
cargo build -p payment-engine-ffi --locked
OFPAY_ENGINE_LIB=$PWD/../../target/debug/libpayment_engine_ffi.so flutter test
```

Without the library the app still starts and the UI works, but signing, QR encoding and
verification fail closed with an explicit error (`WalletState.demoMode` defaults to
`false`). Unsigned demo payloads exist only when `WalletState` is constructed with
`demoMode: true` (development/demo), never as a silent fallback.

## API base URL and Android builds

- Debug builds default to the local backend (`10.0.2.2:8080` on the Android
  emulator, `127.0.0.1:8080` elsewhere) and only permit cleartext HTTP to those
  loopback hosts. A **physical phone** must be built with a reachable URL:
  `--api-base-url http://127.0.0.1:8080` together with
  `adb reverse tcp:8080 tcp:8080`, or `--api-base-url https://api.example.com`
  for a hosted backend.
- Build with the checked-in script (see
  [`docs/DEVICE_TESTING.md`](../../docs/DEVICE_TESTING.md)):

  ```bash
  apps/mobile/tool/build_android.sh --debug \
    --api-base-url http://127.0.0.1:8080

  apps/mobile/tool/build_android.sh --release \
    --api-base-url https://api.ofpay.example
  ```

- Release builds require an HTTPS base URL at compile time; without it, startup
  shows a configuration error instead of falling back to a local URL. Release
  APKs are signed with the gitignored `android/key.properties`; builds without
  it fail closed (no debug-key fallback). The script enforces both checks. See
  `docs/MOBILE_INTEGRATION.md` §7.
