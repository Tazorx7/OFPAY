# Mobile remaining work — role breakdown

Planning document for the **Android-only milestone**. The scope decision is recorded in
[`MOBILE_INTEGRATION.md`](MOBILE_INTEGRATION.md) §2.5: iOS packaging is deferred, nothing has
to be undone, and the crate already builds a `staticlib`.

The wiring itself is finished and verified — see
[`MOBILE_DART_HANDOFF.md`](MOBILE_DART_HANDOFF.md). **This file is only about what is left**,
split by the workstreams in [`CONTRIBUTING.md`](../CONTRIBUTING.md) §Workstreams and
[`REPOSITORY_LAYOUT.md`](REPOSITORY_LAYOUT.md) so several people can take a row each.

Owner tags are workstreams, not people. Claimed rows are marked `@handle`; claim an
unclaimed row in a PR or issue first (`CONTRIBUTING.md`: claim only after group discussion).

---

## 0. Where the milestone stands

| Layer | State |
| --- | --- |
| Engine, FFI (ABI 2), API, DB, notary | Done, tested (`cargo test --workspace`, `forge test`) |
| App wiring | Done: 10 screens, 17 FFI symbols, Ed25519 device key, enrolment/rotation, allowance, payment + `OFPAY1` QR, `OFPAYW1` wallet card, offline verify, SQLite, sync |
| App on a phone | **Not yet**: the native library is not packaged (A1/D0). Byte-mode QR rendering, camera scanning and the A4 server clock are implemented; on-device acceptance (E3) remains |
| Tests | 25 Dart tests (RFC 8032 + engine vectors + server clock + widget), full Rust suite; no FFI-backed Dart test, no per-state widget tests |

Two defects were found while reviewing the wiring. They are P1 because both are cheap and
both are visible in a demo.

### 1.1 Offline verify trusts the device clock — A

`wallet_state.dart` passes `serverNow: DateTime.now()…` into `verifyQr`, and payment
`created_at_device` / `expires_at` are built from the device clock. The API already returns
`meta.server_time` on **every** response (`services/api/src/envelope.rs:25/39`) and
`API.md` §1 already states it is "the phone's only trusted clock source" — the client simply
ignores it. Practical effect: rolling the device clock back makes an expired QR verify.

### 1.2 The payment QR is rendered as hex text — A, contract now decided (C5)

`payment_ready_screen.dart:75` and `receive_screen.dart:93` do `QrImageView(data:
payload.encode())` at 160 px, and `encode()` returns `qrHex` whenever the payload was built
by the engine (`models/qr_payload.dart`). That renders the *hex spelling* of the `OFPAY1`
bytes (≈2× the size), so a real payment lands around QR version 20+ at ~1.7 px/module —
unreliable to scan. It is compatible with the FFI (which takes hex strings), so this is a
density/robustness bug, not a format bug. It is also why the hardcoded demo recipient has no
`qrHex` at all: `encode()` falls back to the unsigned `OFPAY_RECV:` / `OFPAY_PAY:` string.

**C5 decided: the QR carries the raw bytes.** `qr_hex` is only the FFI transport spelling;
`hexDecode(qr_hex)` is what goes on screen, rendered in QR byte mode (`QrCode.fromUint8List`
from the pinned `qr 3.0.3`) and scanned with `Barcode.rawBytes`. No ABI change. The wording
now lives in `FFI.md` §5 `ofpay_encode_qr` and `MOBILE_INTEGRATION.md` §3.6, so A implements
a written contract rather than a choice.

---

## 2. Work items

### A — Mobile application · ~4.5 d

| ID | Deliverable | Acceptance | Days | Depends on |
| --- | --- | --- | ---: | --- |
| A1 | `apps/mobile/tool/build_android.sh`: `cargo ndk -t arm64-v8a -t armeabi-v7a -o android/app/src/main/jniLibs build --release -p payment-engine-ffi`; document in `apps/mobile/README.md` | APK contains `libpayment_engine_ffi.so` for both ABIs; on device `ofpay_abi_version() == 2` and payments are signed (no unsigned fallback) | 0.75 | D0 |
| A2 | Scanner: `mobile_scanner`, `Barcode.rawBytes` (never `rawValue` — bytes ≥ `0x80` corrupt, `MOBILE_INTEGRATION.md` §3.6), CAMERA permission, non-OFPAY error state; delete the demo payloads (`pay_screen.dart:37`, `main.dart:237`) | Scan a real `OFPAYW1` card → wallet id/name come from the engine; scan `OFPAY1` → `LOCALLY_VERIFIED`; junk input fails cleanly | 1.5 | A5 |
| A4 | Server-clock discipline: persist `meta.server_time` + monotonic reference in the SQLite `meta` table (`database.dart` already has `readMeta`/`writeMeta`), derive `effectiveServerNow`, refuse offline verify when the offset is unknown/stale, and use it for `created_at_device`/`expires_at`/`server_now` | Unit test: a card expired relative to server time is rejected with the device clock rolled back; no UI change | 0.75 | — |
| A5 | Byte-mode QR rendering: `hexDecode(qrHex)` → `QrCode.fromUint8List(data:, errorCorrectLevel:)` (pinned `qr 3.0.3`) + a `CustomPainter`, explicit EC level; no hex string to `QrImageView` | A payment QR scans reliably from ~30 cm on a mid-range phone; scanned bytes equal `hexDecode(qr_hex)` for the committed vector | 0.5 | C5 ✔ |
| A8 | Auto-sync: connectivity listener, retry with jittered backoff, refresh on app resume, poll `BLOCKCHAIN_SUBMISSION → RECONCILED`; reuse the existing `Idempotency-Key` path | Kill/restore connectivity mid-queue: nothing is lost or double-admitted; status reaches `RECONCILED` without a manual tap | 1.0 | B-support |

### B — Backend and database · ~1 d — **@Tazorx7**

| ID | Deliverable | Acceptance | Days |
| --- | --- | --- | ---: |
| B4 | Verify (do not rebuild) the clock contract: `meta.server_time` present on success, error and idempotent replay; `API.md` §1 says so | Confirmed by an existing test or a one-line addition; no code change expected | 0.1 |
| B-seed | `database/seeds/` demo users, wallets, caps and an issuer key so acceptance runs need no hand-made fixtures | `psql -f` then two logins work out of the box | 0.5 |
| B-support | Confirm and document `Idempotency-Key` + retry semantics for `POST /transactions/sync` so A8 can retry safely | Documented in `API.md`; A8 has a contract to code against | 0.4 |

### C — Cryptographic engine and FFI · ~0.75 d — **@Tazorx7**

| ID | Deliverable | Acceptance | Days |
| --- | --- | --- | ---: |
| C5 ✔ | QR carrier = **raw bytes**, documented in `FFI.md` §5 (`ofpay_encode_qr`) and `MOBILE_INTEGRATION.md` §3.6. No ABI change | A5/A2 implement a written contract; docs match behaviour | 0.25 (done) |
| C6 | Make the host build hermetic for CI (no network, reproducible) and confirm `cargo ndk` works with `crate-type = ["cdylib", "staticlib", "rlib"]` | D9 can build both the host `.so` and the Android ABIs from a clean checkout | 0.5 |
| C-review | Review A4 (clock inputs to the engine) and A5 (QR bytes) for crypto correctness | Approving review on both PRs | — |

### D — Blockchain infrastructure · ~1 d

| ID | Deliverable | Acceptance | Days |
| --- | --- | --- | ---: |
| D-notary | Besu/QBFT network + notary deploy for the demo (`blockchain/network`, deploy script), chain worker running against it | A synced payment reaches `RECONCILED` with a real transaction hash; audit passes | 1.0 |

### E — Integration, testing and documentation (QA) · ~6 d

| ID | Deliverable | Acceptance | Days |
| --- | --- | --- | ---: |
| E3 | Acceptance plan + execution: two Android phones, airplane mode, `enrol → allowance → pay → verify → sync → RECONCILED`; double-spend → `REVIEW_REQUIRED`; expired card; clock tamper; `tests/integration/` scenarios and a triage log | Signed-off matrix in this file or a linked issue; every failure has an owner | 2.5 |
| E6 | FFI-backed Dart test: `test/engine_ffi_test.dart` with `OFPAY_ENGINE_LIB`: `ofpay_abi_version() == 2`, committed vectors through `decodeQr`/`verifyQr`/`txIdFromPayment`, `PAYLOAD_MALFORMED` on bad input | Runs in CI against a host build; fails if the binding drifts | 1.0 |
| E7 | Coverage review of A's widget tests + the missing states (empty, loading, offline, verified, rejected, review, settled) | Each screen has a state test; no untested branch in `wallet_state` happy path | 1.0 |
| E12 | Evaluation (PRD objective 9) in `tests/performance/`: QR payload size vs modules, on-device verify latency, sync throughput, allowance exhaustion | Numbers + method written into `docs/`; limits stated honestly | 1.5 |
| E13 | Docs: threat-model entry for clock trust (post-A4), root/jailbreak stance, certificate-pinning decision; keep `FFI.md`/`API.md`/`MOBILE_INTEGRATION.md` in sync | Reviewed PR; threat model has no "unknown" rows left for this milestone | 0.5 |

### DevOps · ~4.5 d — **@Neequaye279**

| ID | Deliverable | Acceptance | Days |
| --- | --- | --- | ---: |
| D0 | Android SDK + NDK pinned and documented (`flutter config --android-sdk`), cache strategy. **Nobody has this today** — it gates A1, D9 and E3 | `flutter doctor` green on a clean machine following the docs | 1.0 |
| D9 | CI job: cross-compile the `.so` + `flutter build apk --debug`, cache cargo/NDK/Gradle, upload the APK; owner decides whether it joins `ci-gate` | A PR that breaks the native build cannot merge green | 1.0 |
| D11 | Demo environment under `infrastructure/`: API + Postgres + Vault + Besu, `.env.example`, bring-up/tear-down runbook | One command up, one command down; no secrets in git (Vault signer path) | 2.0 |
| D-keep | Keep `ci-gate` strict; OSV allowlist and weekly audit current | Unchanged protection settings; audit job green | 0.5 |

### Owner · ~0.5 d — **@Tazorx7**

Approve the milestone PRs (`.github/` and `infrastructure/` need `@Neequaye279` or
`@Tazorx7`), close or rebase PR #50, record the iOS scope decision, decide whether D9 becomes
a required check, sign off the demo.

**Total:** ≈18 person-days as scoped, ≈17.75 left now that C5 has landed, ≈13 elapsed with the
tracks below. The gap between the two numbers is handoff overhead.

---

## 3. Order of work

```text
D0 toolchain ──► A1 build script ──► D9 CI native job ──┐
                                                        ├──► E3 acceptance ──► E12
C5 ✔ (bytes) ──► A5 render ──► A2 scanner ──────────────┤
B-seed + D-notary + D11 ────────────────────────────────┘
A4 clock ──────────────────────────────► (E3 verifies the hole is shut)
```

1. **Week 1 (unblocks everything):** D0, C6, B-seed, B4 — and A4/A5, which no longer wait on
   anything (C5 is decided). A2 follows A5. A1 waits on D0.
2. **Week 2:** D9 → first real APK → E3 first pass and fix cycle; A8 after B-support.
3. **Week 3:** D11/D-notary polish, E12/E13, demo sign-off.

## 4. Review and approval

`REPOSITORY_LAYOUT.md` rule: write inside your own folder; cross-folder edits tag the owning
workstream. `.github/` and `/infrastructure/` are only approvable by `@Neequaye279` or
`@Tazorx7`.

| PR touches | Workstream | Approver requirement |
| --- | --- | --- |
| `apps/mobile/**` | A | any code owner; C for A4/A5 |
| `.github/workflows/**`, `infrastructure/**` | DevOps | `@Neequaye279` or `@Tazorx7` only |
| `crates/**`, `docs/FFI.md` | C | any code owner; vectors stay frozen |
| `database/seeds/**`, `services/api/**` | B | any code owner |
| `tests/**`, `docs/threat-model.md`, eval docs | E | any code owner |

## 5. Definition of done (Android milestone)

- A payment signed by a phone verifies offline on a second phone, in airplane mode, and both
  end up in the same state on the server after sync (E3 evidence).
- Double-spend produces `REVIEW_REQUIRED`, not a second settlement (E3 evidence).
- `flutter test` includes an FFI-backed test (E6) and per-state widget tests (E7).
- CI builds the APK and fails if the native library or ABI breaks (D9).
- Offline verify cannot be fooled by moving the device clock (A4 + E3 case).
- The QR renders and scans reliably (C5 decision + A5 + A2).
- Docs and threat model describe what the code does (E13).

## 6. Open decisions

| # | Decision | Owner |
| --- | --- | --- |
| ~~1~~ | ~~QR carrier (C5)~~ — **decided: raw bytes**, landed in `FFI.md` §5 / `MOBILE_INTEGRATION.md` §3.6 | C ✔ |
| 2 | Does the native CI job become a required `ci-gate` check (D9)? | Owner |
| 3 | PR #50: close in favour of this branch, or rebase after it merges | Owner |
| 4 | Demo devices: who owns two Android phones for E3 | Owner |

### C5 evidence (checked in the tree, not assumed)

- `docs/FFI.md` §5 and `MOBILE_INTEGRATION.md` §3.6 already defined `qr_hex` as the hex
  spelling of the **raw `OFPAY1` bytes**, and §3.6 already forbids
  `String.fromCharCodes(bytes)` (bytes ≥ `0x80` corrupt). The contract already said *bytes*;
  hex is only the wire format of the FFI. Choosing hex-text-in-the-QR would have meant
  amending §3.6 instead.
- Byte-mode rendering is available in the pinned tree: `qr_flutter 4.1.0` resolves to
  `qr 3.0.3`, which exports `QrCode.fromUint8List({required Uint8List data, required int
  errorCorrectLevel})` (`~/.pub-cache/hosted/pub.dev/qr-3.0.3/lib/src/qr_code.dart:43`). A5
  needs `qr` as a direct dependency plus a small `CustomPainter`; no new package.
- Scanning has to be byte-mode regardless: `Barcode.rawValue` is a `String` decode and
  corrupts the same bytes, so A2 uses `Barcode.rawBytes` either way.
