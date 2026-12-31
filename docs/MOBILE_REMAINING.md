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
| App wiring | Done (#56): 10 screens, 17 FFI symbols, Ed25519 device key, enrolment/rotation, allowance, payment + `OFPAY1` QR, `OFPAYW1` wallet card, offline verify, SQLite, sync |
| QR render / scan / clock | Done (#57): byte-mode QR (`lib/widgets/ofpay_qr_view.dart`), camera scanner (`lib/screens/scanner_screen.dart`), server clock (`lib/services/server_clock.dart`) |
| Native packaging | Done: CI cross-compiles three ABIs and uploads a debug APK (`android-build`, #58); `apps/mobile/tool/build_android.sh` reproduces it locally (A1) and [`DEVICE_TESTING.md`](DEVICE_TESTING.md) documents SDK/NDK setup and device routing (D0) |
| On a real phone | **Not verified**: no on-device acceptance run (E3). The CI APK embeds the emulator default `10.0.2.2`; a phone APK must be built with an explicit `--api-base-url` (hosted HTTPS or `127.0.0.1` + `adb reverse`) |
| Tests | Dart suite (RFC 8032 + engine vectors + server clock + widget + FFI engine + per-state widget states) and the full Rust suite; the FFI-backed tests run when `OFPAY_ENGINE_LIB` points at a host engine build (CI builds it) |

Two P1 defects were found while reviewing the wiring. **Both are fixed** (commit `653c04a`,
PR #57). They are kept here because the fixes are only proven by the device cases in E3.

### 1.1 (fixed) Offline verify trusted the device clock — A4

`verifyQr` was called with `serverNow: DateTime.now()…` and payment `created_at_device` /
`expires_at` were built from the device clock, so rolling the clock back revived an expired
QR. The API had always returned `meta.server_time` on every response
(`services/api/src/envelope.rs:25/39`, `API.md` §1).

Now `lib/services/server_clock.dart` anchors `meta.server_time` against a monotonic reference
and exposes `effectiveServerNow`. A persisted anchor is discarded after a process relaunch:
the device wall clock is never trusted to advance it, so a fresh `meta.server_time` is required
before creating or verifying payments offline. Payment creation and offline verification
**refuse** when the anchor is unknown or stale (`wallet_state.dart:955` and `:1116` throw/return
with "Server time unavailable; connect to the network once"). Pinned by
`test/server_clock_test.dart` (5 cases, including a relaunch and clock tamper).

### 1.2 (fixed) The payment QR was rendered as hex text — A5 + C5

`payment_ready_screen.dart` and `receive_screen.dart` rendered `payload.encode()` — the *hex
spelling* of the `OFPAY1` bytes, ≈2× the size, so a real payment landed around QR version 20+
at ~1.7 px/module.

**C5 decided: the QR carries the raw bytes** (recorded in `FFI.md` §5 `ofpay_encode_qr` and
`MOBILE_INTEGRATION.md` §3.6). Implementation: `lib/widgets/ofpay_qr_view.dart` does
`hexToBytes(qrHex)` → `QrCode.fromUint8List` → `QrPainter.withQr` at EC level M, 220 px, and
only falls back to `QrImageView` for the unsigned `OFPAY_RECV:` / `OFPAY_PAY:` demo string.
The scanner reads `Barcode.rawDecodedBytes` (falling back to `rawBytes`), never `rawValue`.

---

## 2. Work items

### A — Mobile application · done

| ID | Deliverable | Acceptance | Days | Depends on |
| --- | --- | --- | ---: | --- |
| A1 ✔ | `apps/mobile/tool/build_android.sh`: cross-compiles `payment-engine-ffi` to `arm64-v8a`/`armeabi-v7a`/`x86_64` into gitignored `android/app/src/main/jniLibs/`, supports `--debug`/`--release` and `--api-base-url`; documented in `apps/mobile/README.md` and `docs/DEVICE_TESTING.md` | A developer reproduces CI's APK locally; the APK contains `libpayment_engine_ffi.so` for all three ABIs and `ofpay_abi_version() == 2` on device (first toolchain run folded into E3) | 0.75 (done) | D0 ✔ |
| A2 ✔ | Scanner: `mobile_scanner ^7.5.0`, `Barcode.rawDecodedBytes` → `rawBytes` fallback (never `rawValue`), CAMERA permission, non-OFPAY error state; simulated payloads removed (`lib/screens/scanner_screen.dart`) | Scan a real `OFPAYW1` card → wallet id/name come from the engine; scan `OFPAY1` → `LOCALLY_VERIFIED`; junk input fails cleanly | 1.5 (done) | A5 ✔ |
| A4 ✔ | Server clock: monotonic anchor over `meta.server_time`, persisted in SQLite `meta`, `effectiveServerNow`, refuses when unknown/stale (`lib/services/server_clock.dart`) | `test/server_clock_test.dart`: a card expired relative to server time is rejected with the device clock rolled back | 0.75 (done) | — |
| A5 ✔ | Byte-mode QR: `hexToBytes(qrHex)` → `QrCode.fromUint8List` + `QrPainter` (EC M, 220 px), no hex string to `QrImageView` (`lib/widgets/ofpay_qr_view.dart`) | Scanned bytes equal `hexDecode(qr_hex)` for the committed vector — still to be proven on a device in E3 | 0.5 (done) | C5 ✔ |
| A8 ✔ | Auto-sync: connectivity listener, retry with jittered backoff, refresh on app resume, poll `BLOCKCHAIN_SUBMISSION → RECONCILED`; reuse the existing `Idempotency-Key` path (`lib/services/auto_sync_service.dart`) | Kill/restore connectivity mid-queue: nothing is lost or double-admitted; status reaches `RECONCILED` without a manual tap | 1.0 (done) | B-support |

### B — Backend and database · done — **@Tazorx7**

| ID | Deliverable | Acceptance | Days |
| --- | --- | --- | ---: |
| B4 ✔ | Verify (do not rebuild) the clock contract: `meta.server_time` present on success, error and idempotent replay; `API.md` §1 says so | `services/api/tests/sync_flow.rs` adds `meta_server_time_is_fresh_on_replay_and_present_on_error`: strict secs-precision RFC 3339 on success, a *fresh* value on idempotent replay, and present on the error envelope | 0.1 (done) |
| B-seed ✔ | `database/seeds/` demo users and wallets so acceptance runs need no hand-made fixtures | `0001_demo_users.sql` + `README.md`; `psql -f` twice is a no-op, and `seeds_flow.rs` logs in through the real router and checks the 500,000-pesewa balances. Issuer key stays config/Vault-only (documented); caps/allowances are issued, not seeded | 0.5 (done) |
| B-support ✔ | Confirm and document `Idempotency-Key` + retry semantics for `POST /transactions/sync` so A8 can retry safely | `API.md` §3.4 "Retrying `POST /transactions/sync`": same key+body on timeout/5xx, 409 is a bug, per-item results authoritative, `tx_id` keeps dedupe safety past the 7-day window | 0.4 (done) |

### C — Cryptographic engine and FFI · review only — **@Tazorx7**

| ID | Deliverable | Acceptance | Days |
| --- | --- | --- | ---: |
| C5 ✔ | QR carrier = **raw bytes**, documented in `FFI.md` §5 (`ofpay_encode_qr`) and `MOBILE_INTEGRATION.md` §3.6. No ABI change | A5/A2 implement a written contract; docs match behaviour | 0.25 (done) |
| C6 ✔ | Make the host build hermetic for CI (no network, reproducible) and confirm `cargo ndk` works with `crate-type = ["cdylib", "staticlib", "rlib"]` | `cargo build -p payment-engine-ffi --release --locked --offline` produces `.so` + `.a`; CI `android-build` builds all three ABIs from a clean checkout. Recorded in `FFI.md` §1 | 0.5 (done) |
| C-review | Review A4 (clock inputs to the engine) and A5 (QR bytes) for crypto correctness | Approving review on both PRs | — |

### D — Blockchain infrastructure · ~1 d

| ID | Deliverable | Acceptance | Days |
| --- | --- | --- | ---: |
| D-notary | Besu/QBFT network + notary deploy for the demo (`blockchain/network`, deploy script), chain worker running against it. Required for `RECONCILED`, audit and checkpoints; **not** needed for offline QR/verify or sync admission (`BLOCKCHAIN_SUBMISSION`/`held`) | A synced payment reaches `RECONCILED` with a real transaction hash; audit passes | 1.0 |

### E — Integration, testing and documentation (QA) · ~4 d

| ID | Deliverable | Acceptance | Days |
| --- | --- | --- | ---: |
| E3 | Acceptance plan + execution: two Android phones, airplane mode, `enrol → allowance → pay → verify → sync → RECONCILED`; double-spend → `REVIEW_REQUIRED`; expired card; clock tamper; `tests/integration/` scenarios and a triage log | Signed-off matrix in this file or a linked issue; every failure has an owner | 2.5 |
| E6 ✔ | FFI-backed Dart test: `test/engine_ffi_test.dart` with `OFPAY_ENGINE_LIB`: `ofpay_abi_version() == 2`, committed vectors through `decodeQr`/`verifyQr`/`txIdFromPayment`, `PAYLOAD_MALFORMED` on bad input | Runs in CI against a host build; fails if the binding drifts | 1.0 (done) |
| E7 ✔ | Coverage review of A's widget tests + the missing states (empty, loading, offline, verified, rejected, review, settled) | Each screen has a state test; no untested branch in `wallet_state` happy path | 1.0 (done) |
| E12 | Evaluation (PRD objective 9) in `tests/performance/`: QR payload size vs modules, on-device verify latency, sync throughput, allowance exhaustion | Numbers + method written into `docs/`; limits stated honestly | 1.5 |
| E13 ✔ | Docs: threat-model entry for clock trust (post-A4), root/jailbreak stance, certificate-pinning decision; keep `FFI.md`/`API.md`/`MOBILE_INTEGRATION.md` in sync | Reviewed PR; threat model has no "unknown" rows left for this milestone | 0.5 (done) |

### DevOps · ~4.5 d — **@Neequaye279**

| ID | Deliverable | Acceptance | Days |
| --- | --- | --- | ---: |
| D0 ✔ | Android SDK + NDK setup documented in `docs/DEVICE_TESTING.md` (`flutter config --android-sdk`, NDK `26.3.11579264`, `cargo-ndk` 4.1.2); CI pins the same toolchain and caches Gradle/cargo/NDK | `flutter doctor` green on a clean machine following the docs (first clean-machine check folded into E3) | 0.75 (done) |
| D9 ✔ | CI job: cross-compile the `.so` for `arm64-v8a`/`armeabi-v7a`/`x86_64` + `flutter build apk --debug`, cache cargo/NDK/Gradle, upload the APK (`.github/workflows/ci.yml` `android-build`, #58). It is already in `ci-gate`'s `needs` | A PR that breaks the native build cannot merge green | 1.0 (done) |
| D11 | Demo environment (create `infrastructure/` with the demo stack when implemented): API + Postgres over HTTPS (required for remote testers) plus optional Vault + Besu for settlement; `.env.example`, bring-up/tear-down runbook. See `docs/DEVICE_TESTING.md` §1 | One command up, one command down; no secrets in git (Vault signer path) | 2.0 |
| D-keep | Keep `ci-gate` strict; OSV allowlist and weekly audit current | Unchanged protection settings; audit job green | 0.5 |

### Owner · ~0.5 d — **@Tazorx7**

Approve the milestone PRs (`.github/` needs `@Neequaye279` or
`@Tazorx7`), close or rebase PR #50, record the iOS scope decision, sign off the demo. D9 is
already a required check (it sits in `ci-gate`'s `needs`), so that decision is settled.

**Total:** ≈18.5 person-days as scoped (including 0.5 owner sign-off). Landed:
C5 + C6 (0.75), A1/A2/A4/A5 (3.5), A8 (1.0), D0/D9 (1.75), B4/B-seed/B-support (1.0),
E6/E7/E13 (2.5) — 10.5 of the ≈18.5. **≈8 person-days remain**: E3 (2.5), E12 (1.5),
D-notary (1.0), D11 (2.0), D-keep (0.5) and owner sign-off (0.5). A1/D0 were added on
2026-12-31; the first scripted build on a machine with the Android SDK/NDK is still part of
E3, together with the on-device `ofpay_abi_version() == 2` check.

---

## 3. Order of work

```text
D0 ✔ toolchain ──► A1 ✔ build script ───────────────────┐
D9 ✔ CI native job ─────────────────────────────────────┤
A5 ✔ render ──► A2 ✔ scanner ───────────────────────────┤
A4 ✔ clock ──────────────────────────────────────────── ├──► E3 acceptance ──► E12
A8 ✔ auto-sync + E6 ✔ FFI + E7 ✔ state + E13 ✔ docs ───┤
B-seed ✔ + B-support ✔ + D-notary + D11 ───────────────┤
C6 ✔ hermetic build ────────────────────────────────────┘
```

1. **Now:** D11/D-notary (host the API over HTTPS; optionally add Besu/QBFT + notary +
   chain worker) and the first `tool/build_android.sh` run on a machine with the Android
   toolchain. B-seed, B-support and A8 are done, so E3 has its fixtures and retry contract.
2. **Then:** E3 on two phones with a device APK built for the reachable API URL
   (`DEVICE_TESTING.md`).
3. **Last:** E12 and demo sign-off. (A1, D0, E6/E7/E13 are done.)

## 4. Review and approval

`REPOSITORY_LAYOUT.md` rule: write inside your own folder; cross-folder edits tag the owning
workstream. `.github/` is only approvable by `@Neequaye279` or
`@Tazorx7`.

| PR touches | Workstream | Approver requirement |
| --- | --- | --- |
| `apps/mobile/**` | A | any code owner; C for A4/A5 |
| `.github/workflows/**` | DevOps | `@Neequaye279` or `@Tazorx7` only |
| `crates/**`, `docs/FFI.md` | C | any code owner; vectors stay frozen |
| `database/seeds/**`, `services/api/**` | B | any code owner |
| `tests/**`, `docs/threat-model.md`, eval docs | E | any code owner |

## 5. Definition of done (Android milestone)

- A payment signed by a phone verifies offline on a second phone, in airplane mode, and both
  end up in the same state on the server after sync (E3 evidence).
- Double-spend produces `REVIEW_REQUIRED`, not a second settlement (E3 evidence).
- `flutter test` includes an FFI-backed test (E6) — CI builds the host engine and sets
  `OFPAY_ENGINE_LIB` so it executes instead of skipping — and per-state widget tests (E7).
- CI builds the APK and fails if the native library or ABI breaks (D9).
- Offline verify cannot be fooled by moving the device clock (A4 + E3 case).
- The QR renders and scans reliably (C5 decision + A5 + A2).
- Docs and threat model describe what the code does (E13).

## 6. Open decisions

| # | Decision | Owner |
| --- | --- | --- |
| ~~1~~ | ~~QR carrier (C5)~~ — **decided: raw bytes**, landed in `FFI.md` §5 / `MOBILE_INTEGRATION.md` §3.6 | C ✔ |
| ~~2~~ | ~~Does the native CI job become a required `ci-gate` check (D9)?~~ — **yes**: `android-build` is in `ci-gate`'s `needs` | DevOps ✔ |
| 3 | PR #50: close in favour of this branch, or rebase after it merges | Owner |
| 4 | Demo devices: who owns two Android phones for E3 | Owner |
| 5 | Hosting: URL/domain for the HTTPS API and whether Besu/QBFT + notary runs in this phase (required for `RECONCILED`, not for offline verify/sync admission) | Owner + DevOps |

### C5 evidence (checked in the tree, not assumed)

- `docs/FFI.md` §5 and `MOBILE_INTEGRATION.md` §3.6 already defined `qr_hex` as the hex
  spelling of the **raw `OFPAY1` bytes**, and §3.6 already forbids
  `String.fromCharCodes(bytes)` (bytes ≥ `0x80` corrupt). The contract already said *bytes*;
  hex is only the wire format of the FFI. Choosing hex-text-in-the-QR would have meant
  amending §3.6 instead.
- Byte-mode rendering was available in the pinned tree: `qr_flutter 4.1.0` resolves to
  `qr 3.0.3`, which exports `QrCode.fromUint8List({required Uint8List data, required int
  errorCorrectLevel})` (`~/.pub-cache/hosted/pub.dev/qr-3.0.3/lib/src/qr_code.dart:43`). A5
  landed exactly that: `qr: ^3.0.3` as a direct dependency plus
  `lib/widgets/ofpay_qr_view.dart` (a `QrPainter`, not a new package).
- Scanning had to be byte-mode regardless: `Barcode.rawValue` is a `String` decode and corrupts
  the same bytes, so A2 reads `Barcode.rawDecodedBytes` with a `rawBytes` fallback.
