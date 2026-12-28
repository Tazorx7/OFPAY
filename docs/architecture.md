# OFPAY architecture (agreed P0 and P1 decisions)

**Status:** agreed P0 and P1 decisions (see `PRD.md` §§20–21). This refines PRD §§6, 8, 12 and 14. The **payment engine, its FFI layer, golden vectors, CI and the Solidity notary are implemented**; `services/api/` implements devices, allowances and reserve release, sync admission, review persistence and decisions, verify/history reads, app admins, the held outbox, the chain worker, confirmation settlement, per-transaction chain status, reconciliation history (with an hourly idempotency-record sweep), an admin retry for chain-exhausted rows, the DB↔chain audit, periodic on-chain audit checkpoints, and a Vault-backed backend signer (inline key for local development). The §5 blockchain gate is **reaffirmed**: Besu/QBFT stays in the MVP; production infrastructure will be added later by DevOps.

## 1. Components and boundaries

| Path | Owns | Depends on |
| --- | --- | --- |
| `apps/mobile/` (Flutter) | UI, QR, SQLite, key storage, local states `CREATED → LOCALLY_VERIFIED → PENDING_SYNC` | `payment-engine` via FFI; API over HTTP |
| `crates/payment-engine/` (Rust) | Canonical CBOR, domain separation, Ed25519 sign/verify, SHA-256, `key_id`, allowance/payment structural validation, counter-check primitives, golden-vector generator | Crypto/serde crates only — no HTTP, SQL, clock or chain |
| `crates/payment-engine-ffi/` (Rust, `cdylib` + `rlib`) | JSON-over-C ABI for Dart: DTO↔engine conversion, response/error envelope, ABI version; all canonical encoding stays in `payment-engine` | `payment-engine` only |
| `services/api/` (Rust/Axum) | Auth, wallets, devices, key rotation/revocation, allowances, sync validation, conflict/review, admin management, chain outbox, status APIs. **Implemented:** envelope/request-id, register/login (opaque sessions), device enrolment + key rotation + admin revocation, allowance issuance/discovery + idempotent replay + reserve release, transaction sync admission + held outbox + read-only verify and participant-scoped history/detail, review decisions, app-admin management, wallet read/balance, issuer-key discovery, chain worker + confirmation settlement + participant-scoped chain status, reconciliation history, chain-exhausted retry, DB↔chain audit, on-chain checkpoints, Vault-backed signer, `/healthz`, migration runner | `payment-engine`, Postgres, contract ABI |
| `database/` | SQL migrations and seeds. **Implemented:** `0001_core_auth` (`users`, `wallets`, `sessions`), `0002_devices` (`devices`, `device_public_keys`, `device_challenges`), `0003_allowances` (`offline_allowances`), `0004_idempotency` (`idempotency_keys`), `0005_admins` (`admins`, `admin_events`), `0006_transactions` (`transactions`, `blockchain_outbox`, `reconciliation_events`), `0007_reviews`, `0008_chain_records` and `0009_chain_checkpoints` (`chain_checkpoints`) | Postgres |
| `blockchain/contracts/` | Solidity notary (`OfpayTransactionNotary`), Foundry tests and deploy script — implemented | Foundry only; no production dependencies |
| `blockchain/README.md` | Local QBFT network + notary deployment guide | Besu Developer Quickstart, Foundry (`cast`); generated `blockchain/network/` is ignored |
| `.github/workflows/`, `scripts/` | Required CI checks, scheduled security audit and the local CI replica | All of the above |
| `tests/vectors/v1/` | Golden vectors: canonical bytes, signatures, hashes, negative cases, QR-size fixture | Engine generator; shared by backend/mobile |

**Rule:** canonical encoding and validation primitives exist **only** in `payment-engine`. Dart and Axum call them; they never reimplement them. The Dart calling convention is the C ABI in [`FFI.md`](FFI.md). Anchor: PRD §19 — no offline consensus; chain is a notary, not a validator.

## 2. Engine contract (P0 #3–#4, P1 #2–#4)

- Canonical CBOR with a fixed field set, `schema_version`, and domain strings inside signed bytes: `ofpay/allowance/v1`, `ofpay/payment/v1`, `ofpay/wallet-id/v1`, `ofpay/challenge/v1`.
- `tx_id = hex(SHA256(domain ‖ canonical_payment_bytes))`; those same bytes are signed by the device key. `tx_id` is not a signed field.
- IDs are 16-byte UUIDs; timestamps `int64` Unix seconds; amounts `u64` pesewas. Debug renderer shows UUID text/UTC.
- **`key_id` is an 8-byte truncated SHA-256 of the public key** (P1-3) — compact for QR, globally unique, no version counter.
- Allowance signed fields: version, domain, `issuer_key_id`, `allowance_id`, `nonce`, `wallet_id`, `device_id`, `key_id`, `max_amount_minor`, `currency`, `not_before`, `expires_at`, `mode`.
- Payment signed fields: version, domain, `allowance_id`, `allowance_nonce`, `allowance_hash`, `sender_wallet_id`, `sender_device_id`, `sender_key_id`, `recipient_wallet_id`, `amount_minor`, `currency`, `counter`, `created_at_device`, `expires_at`, `chain_context`.
- Payment QR envelope carries the **full signed allowance** plus the signed payment; the payment binds `allowance_hash` so substitution is detected offline. QR encoding is raw binary CBOR with an `OFPAY1` header, ECC M, 600 B target / 800 B hard cap (P1-2).
- Recipient-ID QR is signed with the recipient's device key; binds wallet ID (not device ID) so device rotation does not invalidate it.
- Mobile obtains issuer public keys from `GET /config/keys` with a pinned copy in the app build.
- **Golden vectors (P1-4):** full set for allowance, payment, wallet-ID QR and enrolment challenge, plus negative cases (tampering, wrong domain, unknown version, expiry, replayed counter) and a representative GH₵30 QR-size fixture. An engine generator writes checked-in files under `tests/vectors/v1/`; CI fails on drift. Dedicated **test-only** Ed25519 keys plus RFC 8032-compatible primitives. `v1/` is immutable; a schema bump creates `v2/` so outstanding old-format allowances remain regression-tested. CI (`.github/workflows/ci.yml`) runs the engine and FFI tests on every PR, drift against the committed vectors is caught by `crates/payment-engine/tests/vectors.rs`, and `ci-gate` is a required status check on `main` and `master`.

## 3. Data model

All money `BIGINT` pesewas with `CHECK >= 0`; all server timestamps `timestamptz` UTC. Locked caps: allowance **10,000 pesewas**, initial wallet **500,000 pesewas**, contest window **5 minutes**.

| Table | Key columns / constraints |
| --- | --- |
| `users` | `id uuid PK`, `phone_e164 UNIQUE`, `password_hash`, `created_at` |
| `wallets` | `id uuid PK`, `user_id UNIQUE FK`, `available_minor`, `reserved_minor`, `version` |
| `sessions` | `token_hash UNIQUE`, `user_id FK`, `expires_at`, `revoked_at` |
| `devices` | `device_id uuid PK`, `user_id FK`, `status`, `last_counter bigint` (CAS target) |
| `device_public_keys` | `key_id bytea(8) PK`, `device_id FK`, `public_key bytea UNIQUE`, `valid_from`, `valid_to`, `status`; partial `UNIQUE(device_id) WHERE status='active'`; rotation keeps old row valid for bounded overlap |
| `offline_allowances` | `allowance_id UNIQUE`, `nonce UNIQUE`, `wallet_id/device_id/key_id FK`, `max_amount_minor`, `consumed_minor`, `mode`, `expires_at`, `signature bytea`, `status`; `CHECK consumed <= max` |
| `transactions` | `tx_id text PK`, `payload_hash bytea(32) UNIQUE`, `batch_id`, `allowance_id FK`, `sender/recipient wallet FK`, `sender_device_id`, `sender_key_id bytea(8)`, `amount_minor`, `counter`, `created_at_device`, `payment_expires_at`, `state`, `failure_code`, `server_received_at`; `UNIQUE(sender_device_id, counter)` and `UNIQUE(allowance_id, counter)` are partial and only cover live states (`NOT IN ('CONFLICT','REJECTED')`) |
| `blockchain_outbox` | `tx_id text PK/FK`, `status`, `held_until` (Unix seconds), `locked_at`, `attempts`, `next_attempt_at`, `decision` |
| `blockchain_records` | `tx_id PK/FK`, `chain_id`, `blockchain_tx_hash` (nullable `UNIQUE`, absent after an `AlreadyRegistered` duplicate), `block_number`, `status`, `confirmed_at` (set iff `status='confirmed'`) |
| `reconciliation_events` | Append-only `(tx_id, event_type, from_state, to_state, actor, detail jsonb, created_at)` |
| `idempotency_keys` | `UNIQUE(user_id, device_id, scope, key)`, `request_hash`, response body, `expires_at` (**7-day retention**, P1-1) |
| `admins` | `user_id`, `github_login` (audit), `added_by`, `added_at`, `status`; bootstrap entries come from `OFPAY_INITIAL_ADMINS` (UUID/phone) and initial names `Tazorx7`, `asarepok`, `Neequaye279`; **changeable** via `/admins` with append-only `admin_events` |
| `reviews` / `review_claims` / `review_votes` | One review per conflicting claim: `first_tx_id` (accepted), frozen `other` claim, `state`/`decision`, and one immutable vote per admin; recusal is derived from wallet ownership |

Server-side caps, contest window, backoff schedule, release delay and issuer keys are process configuration (`services/api/src/config.rs` and environment variables), not a database table.

## 4. Flows

### 4.1 Enrolment (P0 #2)

Register/login → opaque token → `GET /devices/challenge` → device generates Ed25519 key, signs `domain‖user_id‖challenge‖device_id‖public_key` → `POST /devices` → active key registered. Only public keys reach the server. The shipped client keeps the 32-byte Ed25519 seed in `flutter_secure_storage` and signs in the app process with pure-Dart Ed25519; a hardware-backed Keystore/StrongBox signer is the documented upgrade path, not shipped (P1-3, `docs/MOBILE_INTEGRATION.md` §2.3). The Axum service implements this: the nonce is session-scoped, single-use and expires after `OFPAY_CHALLENGE_TTL_SECS`; verification calls `payment-engine`.

### 4.2 Allowance issuance (P0 #5/#8)

`POST /allowances` with requested pesewas → server caps against balance/config (max 10,000 pesewas; wallet seeded at 500,000) → in one transaction: `available -= max`, `reserved += max`, insert allowance with `not_before = now − 60s`, server-chosen expiry, unique nonce/id → sign with issuer key → return to mobile. Multiple active allowances per device; multi-spend cumulative mode. The Axum service implements this (`services/api/src/routes/allowances.rs`): the cap is `min(request, OFPAY_ALLOWANCE_CAP_MINOR, available)`, signing uses `payment_engine::sign_with_seed`, `Idempotency-Key` (UUID v4) replays the stored response without reserving twice, and `GET /allowances/active` lists the caller's active, unexpired allowances. The reserve-release job (§4.8) runs in the service binary and returns the unused reserve at `expires_at + contest_window`.

### 4.3 Offline payment (PRD §7, P0 #4)

Sender checks allowance locally (signature, advisory expiry, amount ≤ remaining), increments device-wide counter, signs canonical payment, QR (raw CBOR + `OFPAY1`) carries payment + signed allowance. Recipient verifies both signatures, binding fields, cap and advisory expiry locally; stores `PENDING_SYNC`. UI must not imply settlement.

### 4.4 Sync pipeline (P0 #1/#6/#7/#8, P1 #1)

1. Authenticate token; check device key active; enforce batch cap, idempotency key (`user_id, device_id, route, key`, canonicalised-body hash) and `batch_id`.
2. Sort items by `(server_received_at, tx_id)`.
3. Per item, own DB transaction: recompute `tx_id` → verify both signatures and domain versions → check allowance state, cap, strict server expiry → CAS `devices.last_counter` with `counter > last_seen` → unique constraints → update `consumed_minor` with `checked_add` → append events → insert outbox row with `held_until = now + contest_window` and `status='held'`.
4. Exceptions map to P0 #1 codes: exact duplicate → prior status; different payload / counter replay / exhaustion → conflict; expiry/bad signature → terminal rejection. Idempotency rows live 7 days; replays of status endpoints recompute current state.
5. Conflicting claims freeze both outbox rows and set `REVIEW_REQUIRED`; unused reserve stays frozen.

Implementation status: `POST /transactions/sync` accepts `{batch_id, items:[{tx_id, qr_b64}]}` and an optional `Idempotency-Key` scoped to `(user_id, sender_device_id, route, key)`; an identical replay is recomputed from DB (per-item `tx_id` uniqueness prevents double effects) and a reused key with a different body is `IDEMPOTENCY_CONFLICT`. Items are processed in request order, each in its own DB transaction. `POST /transactions/verify` runs the same engine checks without writing, and `GET /transactions` / `GET /transactions/{tx_id}` expose participant-scoped history and detail. The route resolves the issuer/device keys and allowance state, calls `payment_engine::sync::evaluate_sync`, advances `devices.last_counter`, updates `offline_allowances.consumed_minor`, inserts `transactions` + a `blockchain_outbox` row at `status='held'` for the contest window, and appends a reconciliation event. Identical `tx_id` replays return the stored state with `DUPLICATE_TX`; counter/exhaustion conflicts are **frozen as reviews** (§4.5) with both claims and a `review_id`. The sender reserve stays reserved at sync time; the chain worker (§4.7) submits the held row and settlement moves the reserve on confirmation.

### 4.5 Review and settlement (P0 #7, P1 #5)

A review requires **2 of 3 designated app admins** (bootstrap names `Tazorx7`, `asarepok`, `Neequaye279`; list changeable via `/admins`); an admin party to either claim is recused. Outcomes: `CONFIRM_FIRST`, `AWARD_OTHER` (cancel first outbox, submit chosen claim), or `REJECT_BOTH` (no chain record). **Implemented** in `services/api/src/routes/reviews.rs` and `0007_reviews.sql`: a conflict freezes the accepted transaction as the `first` claim and the incoming payment as the `other` claim; each admin casts one immutable vote and the second matching vote resolves the case in one DB transaction. Resolving corrects `offline_allowances.consumed_minor` for the losing and winning claims, so the §4.8 job later returns the right unused reserve, and `reserved_minor` moves only when the surviving claim confirms on chain (§4.7). `AWARD_OTHER` marks the first transaction `CONFLICT`/`AWARDED_OTHER`, fails its outbox row and inserts the awarded claim as `BLOCKCHAIN_SUBMISSION` with a fresh held row; `REJECT_BOTH` does the same without inserting the claim. Once the first claim is chain-bound (`submitted`/`confirming`/`confirmed`), `AWARD_OTHER` and `REJECT_BOTH` are refused (`CONFLICT`) because the chain registration is final, while `CONFIRM_FIRST` is still accepted and only rejects the other claim; only live first claims (`BLOCKCHAIN_SUBMISSION`/`REVIEW_REQUIRED`) can be closed by a reversal, and a held claim currently locked by the chain worker (`locked_at` younger than 120 s) refuses reversal until the attempt finishes. A fresh counter/exhaustion conflict whose accepted first claim is already chain-bound is not frozen as a review: the item is rejected with `CHAIN_BOUND`. `AWARD_OTHER` re-checks the awarded claim's `payment_expires_at` and allowance `not_before`/`expires_at` under lock (`EXPIRED`/`CONFLICT`) and advances `devices.last_counter` to at least the awarded claim's counter so the next payment cannot reuse it. Every decision appends events. Admin-management changes append events and affect new reviews only.

### 4.6 Key rotation and revocation (P1 #3)

`POST /devices/{device_id}/keys` (user, new-key challenge proof) rotates the active key with bounded overlap: the old key still verifies its existing allowances until `min(24h, allowance.expires_at)` but cannot sign new payments. `POST /devices/{device_id}/revoke` (app admin) immediately invalidates the device and all its keys. The device-wide counter continues across a same-device rotation; a new `device_id` starts a new lineage. Rotation and revocation are implemented in the Axum service: the retired key's `valid_to` is `min(now()+24h, latest live allowance expiry for that key)`, or `now()` when it has no live allowance, and revocation closes all keys and appends an event.

### 4.7 Chain worker (P0 #9, P1 #5)

Claim ready outbox rows with `FOR UPDATE SKIP LOCKED`; stale `locked_at` reclaimed after 2 minutes. Submit `tx_id` + network context to the Besu/QBFT contract. **The contract is implemented** as `OfpayTransactionNotary` (`blockchain/contracts/src/OfpayTransactionNotary.sol`, Solidity 0.8.24):

- `registerTransaction(bytes32 txId)` is restricted to an **immutable `backendSigner`** (no on-chain admin or rotation in MVP); the constructor rejects the zero address (`InvalidBackendSigner`) and the zero transaction ID is rejected (`InvalidTransactionId`).
- Duplicate registration reverts `AlreadyRegistered(txId)`; unauthorised calls revert `Unauthorized(caller)`. The backend treats a matching-hash duplicate revert as success.
- Emits `TransactionRegistered(txId indexed, submitter indexed, timestamp)`; `isRegistered(bytes32)` is a view helper. No balances, wallet IDs, identities or private keys on-chain.
- `anchorCheckpoint(uint64 epoch, bytes32 checkpointHash)` is restricted to the same immutable `backendSigner`; epoch `0` or a zero hash reverts `InvalidCheckpoint`, a repeated epoch reverts `CheckpointAlreadyAnchored`, and an epoch at or below `lastAnchoredEpoch` reverts `CheckpointNotMonotonic`. `checkpointAt(uint64)` reads an anchor, `lastAnchoredEpoch` is the high-water mark, and `CheckpointAnchored(epoch indexed, hash, submitter indexed, timestamp)` is emitted.
- Foundry tests (`OfpayTransactionNotary.t.sol`) cover the registration happy path, zero-ID rejection, duplicate rejection, unauthorised callers, monotonic checkpoint anchoring, duplicate/non-monotonic/zero-hash rejection, unauthorised anchors, revert selectors, emitted events and fuzz cases; `foundry.toml` pins Solidity 0.8.24 and the Cancun EVM target. The deploy script requires `EXPECTED_CHAIN_ID`, refuses a wrong chain or zero backend signer, and re-checks the deployed bytecode and `backendSigner()`. `forge fmt --check`, `forge build` and `forge test` run in the `contracts` CI job.

**Implemented** in `services/api/src/chain.rs`; the binary starts it only when `BESU_RPC_URL` and `OFPAY_NOTARY_ADDRESS` are set together with one signer source: `BACKEND_SIGNER_PRIVATE_KEY` for local development, or Vault (`OFPAY_VAULT_ADDR` plus a token/`OFPAY_VAULT_TOKEN_FILE` or AppRole credentials). A partial set, two signer sources or an incomplete Vault configuration is a startup error. Every 5 s it claims up to 20 due rows with `FOR UPDATE SKIP LOCKED` and reclaims a stale `locked_at` after 120 s; a row with a fresh `locked_at` is left to the worker that claimed it. A `held` row is skipped while it is the `first_tx_id` of an open review; a row already `submitted`/`confirming` keeps polling and settles even while a review is open. New rows are signed as legacy EIP-155 transactions calling `registerTransaction(bytes32)` from the configured signer; the signer nonce is cached under a mutex and the gas price is read from the node.

The signer key is resolved by `chain::resolve_signer` before the first connect: an inline key is used as-is, a Vault source performs one KV v1/v2 read (`services/api/src/vault.rs`) over loopback or a Vault Agent, and the derived address is compared with `BACKEND_SIGNER_ADDRESS` when that is set. The key is never logged and is zeroized on drop. Transient RPC/Vault failures are retried every 30 s; a rejected token, wrong path, malformed key or address mismatch stops the worker with an error rather than looping, because it cannot ever succeed.

- `AlreadyRegistered` (a mapping-hash duplicate revert) counts as final success without a new hash; the worker confirms `isRegistered` before trusting the revert, so it never settles an unrelated collision. `blockchain_records.blockchain_tx_hash` is nullable for this path.
- Submitted rows are polled every 5 s. A successful receipt settles once the head is at least `confirmations - 1` blocks past the inclusion block (default 1 block: QBFT finality); the settlement transaction moves `reserved_minor → available_minor`, sets the transaction `RECONCILED`, the outbox `confirmed` and the chain record `confirmed`, and cannot run twice.
- Failure → backoff 10s/1m/5m/15m/1h, 5 attempts; exhaustion → outbox `review`, transaction `REVIEW_REQUIRED` with `failure_code='CHAIN_RETRY_EXHAUSTED'`. An app admin can re-arm the row via `POST /blockchain/transaction/{tx_id}/retry` (outbox `review → held`, attempts reset, transaction back to `BLOCKCHAIN_SUBMISSION`, `chain_retry_requested` event). Chain failures never roll back DB validation. A row that raises an error records a failure (backoff/attempts) and the batch continues with the next row.
- Before submitting a `held` row, the worker re-checks `payment_expires_at`, the allowance `not_before` and the allowance `expires_at` against server time. A payment that went stale before it reached the chain becomes `EXPIRED` (`failure_code='EXPIRED'`), its outbox row `failed`, its allowance consumption returned, and nothing is submitted; if the allowance is already `released`, the consumed part of the reserve is refunded from `reserved_minor` to `available_minor` (locked in wallet-id order during settlement).
- `GET /transactions/{tx_id}/reconciliation` returns the transaction's `reconciliation_events` oldest-first to a participant (sender or recipient), and `404` otherwise.
- **Integrity audit:** every `OFPAY_CHAIN_AUDIT_INTERVAL_SECS` (default 300 s; `0` disables the timer) the worker diffs the durable records against the notary's retained `TransactionRegistered` logs (`eth_getLogs`) and logs each discrepancy; `GET /blockchain/audit` (app admin) runs the same read-only check on demand. It flags a confirmed record with no registration (or a block/hash mismatch), a `RECONCILED` row without a confirmed record, and a registration the backend does not know or has parked on a terminal state. An in-flight `BLOCKCHAIN_SUBMISSION` registration is expected and not flagged. This is what turns the chain's tamper-evidence from theory into an exercised control: a database owner who fakes a settlement or edits a chain record is detected on the next pass (provided the audit is pointed at a node that retains the logs).
- **On-chain checkpoints (`0009_chain_checkpoints.sql`, `src/checkpoint.rs`):** every `OFPAY_CHAIN_CHECKPOINT_INTERVAL_SECS` (default 900 s; `0` disables anchoring) the worker commits the exact reconciled `tx_id` set to a deterministic root and anchors the SHA-256 of a canonical `Checkpoint { v, chain_id, epoch, from_block, to_block, tx_count, root, previous }` (domain `ofpay/checkpoint/v1`) on the notary. The root sorts domain-separated leaves and rejects duplicates, so it is order-independent; the hash covers `previous`, so anchors form a hash chain. One checkpoint is in flight at a time, a new epoch is created only when the root changes, and a submitted anchor is confirmed through its receipt plus `checkpointAt`. A fresh epoch is always taken above both the database and `lastAnchoredEpoch`, so a crash between the node accepting an anchor and the row update is recovered rather than skipped. A transport failure without a transaction hash retries the same epoch; a mined revert with a recorded hash stays `failed` as evidence and the worker opens the next epoch instead of wedging. The full `registrations` snapshot is stored, so the hash can be recomputed exactly. The audit re-derives the root and hash, checks `checkpointAt`, verifies the chain link, and requires every committed `tx_id` to still be `RECONCILED` with a confirmed record; `GET /blockchain/checkpoints` lists the rows to an app admin.
- The JSON-RPC client uses hyper (no `reqwest`). RLP encoding, EIP-155 signing, Keccak selectors and the address derivation are unit-tested, including a reference transaction vector; the default state-machine tests use an in-process mock client, and a checked-in ignored test (`chain_flow::live_besu_submits_and_settles_a_payment`) drives the real `BesuClient` against a local Besu/QBFT node end-to-end. Local deployment and smoke-test steps are in [`blockchain/README.md`](../blockchain/README.md).

### 4.8 Release job

At `expires_at + contest_window`, return unused reserved pesewas to `available`, skipping allowances under review. Append a release event.

**Implemented** in `services/api/src/release.rs`; the binary starts it on boot (`ofpay_api::release::run`). Every 30 s it lists up to 100 allowances in `active`/`exhausted`/`expired` whose `expires_at + contest_window` has passed, then releases each in its own transaction: `available += max_amount_minor - consumed_minor`, `reserved -= unused`, `status = 'released'`, `released_at = now()`, and an `allowance_released` reconciliation event carrying the released/consumed amounts. The row is claimed with `FOR UPDATE SKIP LOCKED` and re-checked under the lock, so restarts and concurrent workers never release twice; allowances attached to an open review (via `reviews`/`transactions`/`review_claims`) are skipped until it resolves, so the reserve cannot be returned while a claim is still contested. The consumed part stays reserved for settlement, and a fully consumed allowance is closed without returning money. A wallet whose `reserved_minor` is below the computed release aborts that row and logs the error instead of going negative.

## 5. State machine

```
CREATED → LOCALLY_VERIFIED → PENDING_SYNC → SERVER_VALIDATION
    SERVER_VALIDATION → BLOCKCHAIN_SUBMISSION(held) → submitted → confirming → RECONCILED
    SERVER_VALIDATION → REJECTED | EXPIRED | CONFLICT | REVIEW_REQUIRED
    BLOCKCHAIN_SUBMISSION → REVIEW_REQUIRED (chain retry exhaustion)
    BLOCKCHAIN_SUBMISSION → EXPIRED (payment/allowance stale before chain submission)
```

Mobile sees the PRD states plus coarse `chain_status` (`held`, `submitted`, `confirming`, `confirmed`, `failed`, `review`). Terminal states are immutable except an explicit admin decision out of `REVIEW_REQUIRED`; a chain-exhausted row (`REVIEW_REQUIRED` + outbox `review`) can be re-armed by an app admin with `POST /blockchain/transaction/{tx_id}/retry`.

## 6. Consistency guarantees

- **Exactly-once DB effects** via unique keys, CAS and per-item transactions.
- **At-least-once chain submission** via the outbox; contract dedupes by `tx_id`.
- No two-phase commit across Postgres and Besu; never mark `RECONCILED` without a receipt.
- **Settlement happens on chain confirmation and exactly once:** the sender reserve moves to the recipient available in the same transaction that marks the transaction `RECONCILED`, outbox `confirmed` and chain record `confirmed`, guarded by the transaction row, so a retried tick cannot double-settle. Both wallets are locked in ascending id order, and review/sync paths take row locks in a fixed order (`devices` → `offline_allowances` → `transactions` → `blockchain_outbox` → `review_claims`), so concurrent settlement, decisions and syncs cannot deadlock.
- Reservation prevents issuing overlapping allowances against the same simulated balance.
- Key rotation never rewrites history: old-key validity windows and append-only events preserve the audit trail.
- **Tamper-evidence is exercised, not assumed:** the periodic DB↔chain audit and `GET /blockchain/audit` flag a confirmed record with no on-chain registration (or a block/hash mismatch), and a registration the backend does not know or has parked on a terminal state.
- **History is anchored, not just compared:** periodic checkpoints commit the reconciled `tx_id` set to a hash chain on the notary. The audit recomputes each root/hash, reads `checkpointAt`, and requires every committed id to remain confirmed, so rewriting a settled row (even alongside `blockchain_records`) stops matching the immutable anchor.

## 7. Gates and open items

- **PRD §5 gate: RESOLVED.** Besu/QBFT stays in the MVP. The notary contract and local Quickstart deployment guide are implemented; production network/infrastructure work remains with DevOps.
- App admins named: `Tazorx7`, `asarepok`, `Neequaye279` (all write collaborators); the list is changeable via `/admins`.
- Caps locked: 10,000 pesewas allowance, 500,000 pesewas wallet, 5-minute contest window.
- **Signer-key custody:** the backend signer key is read once at startup from Vault KV (`services/api/src/vault.rs`) or from `BACKEND_SIGNER_PRIVATE_KEY` in local development, then checked against `BACKEND_SIGNER_ADDRESS`. Because Vault Transit cannot sign secp256k1, the key still lives in process memory while the worker signs; a managed KMS with remote secp256k1 signing or a separate signing host is the follow-up if the API host is not tightly controlled.
- P1 decisions all recorded in PRD §21. CI is live in `.github/workflows/ci.yml`; `ci-gate` (fmt, clippy, workspace tests, `cargo audit`, Flutter, secrets) is required on `main` and `master`.
