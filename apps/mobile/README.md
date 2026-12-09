# ofpay_app

Flutter client for OFPAY: offline-first, QR-based payments. The app shows QR
payloads, scans them, verifies payments locally and queues them for sync.

## Status

UI screens are in place (`lib/`), but the app still renders **mock QR payloads**
(`payment_ready_screen.dart`, `receive_screen.dart`, `confirm_screen.dart`) and does
not yet call the engine. The full work package — blocking ABI gaps, FFI binding
code, work packages, API shapes and acceptance criteria — is
[`docs/MOBILE_INTEGRATION.md`](../../docs/MOBILE_INTEGRATION.md).

Remaining frontend work:

1. Bind `crates/payment-engine-ffi` with `dart:ffi` (the ABI is in
   [`docs/FFI.md`](../../docs/FFI.md)); free every returned string with
   `ofpay_string_free`.
2. Generate/keep the device Ed25519 key on-device (Android Keystore/StrongBox,
   software fallback) and sign the bytes returned by `ofpay_payment_signing_bytes`.
3. Replace the mock strings with `ofpay_encode_qr` output; verify scans with
   `ofpay_verify_qr`.
4. Persist pending items and the device counter in SQLite.

The engine owns all canonical CBOR, domain separation and hashing — do not reimplement
them in Dart. Two ABI additions are required before enrolment/rotation and Stage 2
can be completed; they are listed in
[`docs/MOBILE_INTEGRATION.md`](../../docs/MOBILE_INTEGRATION.md) §2.

## Layout

```text
lib/
├── main.dart                  app entry and routes
├── pay_screen.dart            start a payment
├── payment_ready_screen.dart  shows the payment QR (mock payload today)
├── receive_screen.dart        shows the receive/recipient QR (mock today)
├── check_payment_screen.dart  scan/verify a payment
└── confirm_screen.dart        confirm and queue for sync
```

## Run and test

```bash
flutter pub get
dart format --output=none --set-exit-if-changed .
flutter analyze --no-fatal-infos --no-fatal-warnings
flutter test
```

CI runs these in the `flutter` job of `.github/workflows/ci.yml` when
`apps/mobile/pubspec.yaml` changes.

## Notes

- `main.dart` imports `package:flutter/material.dart`; other screens import
  `package:material_ui/material_ui.dart`. These are distinct type systems — a
  compatibility bridge or one consistent import is needed before the widgets compose.
- Project docs live in [`docs/`](../../docs/): PRD, architecture, API and FFI.
