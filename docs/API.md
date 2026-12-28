# OFPAY API contract

**Status:** agreed P0 and P1 decisions (see `PRD.md` §§20–21). This document replaces the tentative proposals in PRD §11 where they differ. The engine and its C ABI are implemented (`crates/payment-engine`, `crates/payment-engine-ffi`, see [`FFI.md`](FFI.md)); the Axum service implements authentication, wallet read, issuer-key discovery, device enrolment/rotation/revocation, allowance issuance/discovery, transaction sync/verify/read, chain status and settlement, reconciliation history, admin chain retry, the DB↔chain audit, periodic on-chain checkpoints, reviews and app-admin management (§3, §6).

## 1. Conventions

- HTTPS only; JSON UTF-8 bodies; timestamps are RFC 3339 UTC in the envelope, `int64` Unix seconds inside signed payloads.
- All money is integer pesewas (`GHS`): `1 GH₵ = 100 pesewas`. No floating point anywhere.
- Every request may carry `Idempotency-Key: <uuid-v4>`; mutating requests should.
- Authenticated endpoints use `Authorization: Bearer <opaque session token>`.
- `server_time` in every response is the phone's only trusted clock source.
- QR payloads are raw binary CBOR in byte mode with an `OFPAY1` header (see §5); base64url is used only for logs/tests.

### Envelope

```json
// success
{ "data": { }, "meta": { "request_id": "uuid", "server_time": "2026-11-27T12:00:00Z" } }

// error
{ "error": { "code": "COUNTER_REPLAY", "message": "…", "details": { "tx_id": "…" } },
  "meta": { "request_id": "uuid", "server_time": "2026-11-27T12:00:00Z" } }
```

Clients branch on `error.code`, never on `message`. Idempotent replays return the stored domain data with a **fresh** `meta.server_time`.

## 2. Error codes

| Code | HTTP | Class | Meaning |
| --- | --- | --- | --- |
| `AUTH_INVALID`, `AUTH_EXPIRED` | 401 | re-login | Missing/expired session |
| `DEVICE_NOT_REGISTERED`, `DEVICE_KEY_REVOKED` | 403 | terminal until re-enrolment | Device/key not active for user |
| `PAYLOAD_MALFORMED`, `SCHEMA_UNSUPPORTED` | 422 | terminal | Malformed JSON/query input or engine parse/version failure |
| `SIGNATURE_INVALID`, `ALLOWANCE_SIGNATURE_INVALID` | 422 | terminal | Ed25519 verification failure |
| `TX_ID_MISMATCH` | 422 | terminal | Recomputed hash ≠ submitted `tx_id` |
| `AMOUNT_INVALID`, `ALLOWANCE_MISMATCH`, `RECIPIENT_UNKNOWN` | 422 | terminal | Field/binding validation |
| `EXPIRED` | 422 | terminal | Allowance or payment expired (strict, no grace) |
| `DUPLICATE_TX_DIFFERENT_PAYLOAD`, `COUNTER_REPLAY`, `ALLOWANCE_EXHAUSTED` | 409 | conflict → `CONFLICT`/`REVIEW_REQUIRED` | Unique/CAS constraint violation |
| `IDEMPOTENCY_CONFLICT` | 409 | client bug | Same key, different request hash |
| `DUPLICATE_TX` | 200 | success — prior status returned | Idempotent replay of identical `tx_id` |
| `PHONE_ALREADY_REGISTERED` | 409 | terminal | `POST /auth/register` for an existing `phone_e164` |
| `FORBIDDEN` | 403 | terminal | Authenticated caller is not an application admin |
| `CONFLICT` | 409 | terminal | Refused unsafe state change (for example removing the last admin) |
| `PAYLOAD_TOO_LARGE` | 413 | terminal | Request body over the 2 MiB JSON limit, or sync batch exceeds `OFPAY_MAX_SYNC_BATCH` |
| `NOT_FOUND` | 404 | terminal | Unknown endpoint or resource |
| `METHOD_NOT_ALLOWED` | 405 | terminal | Known path, unsupported method |
| `BLOCKCHAIN_UNAVAILABLE` | 503 | transient — chain query only | Outbox retries; sync still succeeds; `GET /blockchain/audit` needs a reachable node |
| `RATE_LIMITED`, `INTERNAL` | 429 / 500 | transient | Retry with backoff |

`POST /transactions/verify` reports reasons using the same codes with `data.valid = false`.

## 3. Endpoints

| Method | Endpoint | Auth | Purpose |
| --- | --- | --- | --- |
| POST | `/auth/register` | none | Create user + simulated wallet; returns 24h opaque token |
| POST | `/auth/login` | none | Issue new opaque token |
| GET | `/devices/challenge` | token | One-time nonce for proof of possession |
| POST | `/devices` | token | Register device public key with signed proof |
| POST | `/devices/{device_id}/keys` | token | Rotate to a new key (signed challenge proof) |
| POST | `/devices/{device_id}/revoke` | app admin | Immediate revocation (compromise/dispute) |
| GET | `/devices/keys/{key_id}` | token | A device's registered public key (offline-verify bootstrap) |
| GET | `/config/keys` | none | Current backend allowance issuer public keys (also app-pinned) |
| GET | `/wallets/me` | token | Wallet id, available/reserved pesewas, version |
| GET | `/wallets/balance` | token | Available/reserved pesewas, `as_of` |
| POST | `/allowances` | token + idempotency | Request signed allowance; reserves full cap |
| GET | `/allowances/active` | token | Active signed allowances for account/device |
| POST | `/transactions/verify` | token | **Read-only** preflight; no DB writes |
| POST | `/transactions/sync` | token + device signatures | Authoritative batch ingest |
| GET | `/transactions` | token | Paginated history (`?status=&cursor=&limit=`) |
| GET | `/transactions/{id}` | token | Full record, state and reason (`{id}` = `tx_id`) |
| GET | `/transactions/{id}/reconciliation` | token | Append-only reconciliation event history |
| GET | `/blockchain/transaction/{id}` | token | Chain status (`{id}` = canonical `tx_id`) |
| POST | `/blockchain/transaction/{id}/retry` | app admin | Re-arm a `CHAIN_RETRY_EXHAUSTED` transaction |
| GET | `/blockchain/audit` | app admin | Diff durable records against on-chain registrations |
| GET | `/blockchain/checkpoints` | app admin | List anchored audit checkpoints, newest first |
| GET | `/reviews` | app admin | Open or resolved reviews (`?state=&limit=`) |
| GET | `/reviews/{id}` | app admin | One review with both frozen claims and votes |
| POST | `/reviews/{id}/decisions` | app admin | 2-of-3 decision on a `REVIEW_REQUIRED` case |
| GET/POST/DELETE | `/admins` | app admin | List/add/remove application admins (changeable list) |

### 3.1 Authentication and enrolment

```json
POST /auth/register   { "phone_e164": "+233…", "password": "…", "display_name": "…" }
→ { "user_id": "uuid", "wallet_id": "uuid", "token": "opaque", "expires_at": "…Z" }

POST /auth/login      { "phone_e164": "+233…", "password": "…" }
→ { "token": "opaque", "expires_at": "…Z" }

GET  /devices/challenge → { "challenge": "random nonce", "expires_at": "…Z" }

POST /devices          { "device_id": "client uuid v4", "key_id": "8-byte hex",
                         "algorithm": "Ed25519", "public_key_b64": "…",
                         "proof_b64": "sign(domain‖user_id‖challenge‖device_id‖public_key)" }
→ { "device_id": "…", "key_id": "…", "status": "active" }
```

Sessions are opaque random tokens; only their hash is stored (`sessions`). Token expiry (24h) is enforced by server time — no refresh token in MVP. `POST /auth/register` and `POST /auth/login` allow 10 attempts per phone per 15 minutes (in-process); further attempts return `RATE_LIMITED` (429) with `details.retry_after_secs`. Expired sessions, device challenges and idempotency records are swept hourly (auth rows in bounded batches of up to 5,000 per table per pass); expiry is still enforced at use time. The device's private key never leaves the device. `POST /transactions/sync` requires **both** a valid token (who) and a valid device-key signature (which key authorised the spend). `key_id` is the 8-byte truncated SHA-256 of the public key (P1-3), keeping signed payloads compact.

`GET /devices/challenge` returns standard base64 of a 32-byte nonce scoped to the caller's session. Only the newest unconsumed challenge is valid, it is single-use, and it expires after `OFPAY_CHALLENGE_TTL_SECS` (default 5 minutes). The client builds the engine's `Challenge` object (`v`, user id, device id, public key, nonce), canonical-CBOR encodes it and signs the domain-prefixed bytes (`ofpay/challenge/v1`) with the device key. The server verifies with the same engine call and never reimplements the encoding.

`POST /devices` returns `201` with `status = "active"`. `algorithm` must be `Ed25519`, `key_id` must equal the engine's 8-byte SHA-256 prefix of `public_key_b64`, and `device_id` must be a UUID v4 chosen by the client. A device id and a public key can each be registered once.

`GET /devices/keys/{key_id}` (session required) returns a device's registered public key so a recipient can verify a sender it has not met offline: `{ key_id, device_id, public_key_b64, status, valid_from, valid_to }`. The payment QR carries only the 8-byte `key_id`; the recipient fetches and caches this 32-byte key once while online. Device public keys are not secret, so the session only limits anonymous scraping; `valid_to` is `null` for the active key.

`GET /config/keys` also returns `chain_context` (the value `ofpay_verify_qr` expects) alongside the issuer `keys`, so a device does not have to pin it per build.

### 3.2 Allowances

```json
POST /allowances      { "device_id": "uuid", "amount_minor": 3000 }
→ { "allowance_id": "uuid", "nonce": "…", "max_amount_minor": 3000,
    "consumed_minor": 0, "mode": "multi_spend", "not_before": 123,
    "expires_at": 456, "signature_b64": "…", "issuer_key_id": "…" }
```

Server caps the requested amount at `min(amount_minor, OFPAY_ALLOWANCE_CAP_MINOR, available)`. It reserves the **full cap** immediately (`available → reserved`), signs the allowance with the backend issuer key (`OFPAY_ISSUER_SEED`), and generates id/nonce/expiry. Multiple active allowances per device are allowed. Unused reserved funds are auto-released at `expires_at + contest_window` unless the allowance is under review; the job runs inside the API binary every 30 s and appends an `allowance_released` event.

Implementation (`services/api/src/routes/allowances.rs`):

- `POST /allowances` returns `201`. The device must belong to the caller and be `active`; otherwise `DEVICE_NOT_REGISTERED` / `DEVICE_KEY_REVOKED` (403). `amount_minor = 0` → `AMOUNT_INVALID` (422); no available balance → `ALLOWANCE_EXHAUSTED` (409).
- If present, `Idempotency-Key` must be a UUID v4. The scope is `(user_id, device_id, "POST /allowances", key)` and the stored response is replayed verbatim, so a retry never reserves twice; a different body under the same key → `IDEMPOTENCY_CONFLICT` (409).
- The signature is produced by `payment_engine::sign_with_seed` over the engine `Allowance`; the service never reimplements the encoding. `issuer_key_id` is the lower-case hex of the engine key id.
- `GET /allowances/active` returns the caller's `active`, unexpired allowances, newest first, optionally filtered with `?device_id=`. Another user's allowances are never visible. `consumed_minor` reflects server-side consumption so a client refresh preserves spent totals instead of resetting them.
- The release job (§4.8) quarantines a row that fails an invariant check (`reserved_minor` below the computed release, or `consumed_minor` over the cap) with `release_failed_at`/`release_error` and one `allowance_release_failed` reconciliation event, then skips it on later scans so it cannot starve later allowances. Clear `release_failed_at` after repairing the invariant to retry; transient database errors are not quarantined.

### 3.3 Transaction sync

```json
POST /transactions/sync
{ "batch_id": "uuid-v4",
  "items": [ { "tx_id": "hex sha256", "qr_b64": "base64 of OFPAY1 bytes" } ] }

→ 200 { "data": { "batch_id": "uuid-v4", "items": [
        { "tx_id": "…", "status": "BLOCKCHAIN_SUBMISSION", "chain_status": "held" },
        { "tx_id": "…", "status": "REVIEW_REQUIRED", "code": "COUNTER_REPLAY" },
        { "tx_id": "…", "status": "REJECTED", "code": "EXPIRED" } ] },
    "meta": {…} }
```

`qr_b64` is standard base64 of the same raw `OFPAY1` bytes returned by the engine
(`base64url` is also accepted). The client does not send a separate payment or
allowance body: the QR already carries both canonical objects and both
signatures.

Rules:

- One HTTP `200` for the batch; envelope-level failures (auth, malformed JSON,
  too many items → `413 PAYLOAD_TOO_LARGE`) use the error shape.
- Optional `Idempotency-Key` (UUID v4), scoped to
  `(user_id, sender_device_id, "POST /transactions/sync", key)`, where the
  device is the sender of the first item whose QR decodes. A batch with no
  decodable item is not recorded. The request body is hashed canonically; the
  same key with a different body → `IDEMPOTENCY_CONFLICT` (409). A replay
  re-runs the items — per-item `tx_id` uniqueness is what prevents duplicate
  effects — so the response reflects current DB state; the stored copy is
  audit-only.
- Each item commits in its **own DB transaction**. One bad item never blocks the
  others.
- Items are processed in request order. Device-supplied `created_at_device` is
  advisory only; the server clock is authoritative for expiry.
- The service derives only DB state and then calls
  `payment_engine::sync::evaluate_sync`: it never reimplements canonical CBOR,
  hashing or signature checks. It enforces that the sender device belongs to the
  authenticated user, the device is active, the key is active or retired within
  its `valid_to`, the allowance row matches the signed allowance, and the
  recipient wallet exists.
- An accepted item sets transaction state `BLOCKCHAIN_SUBMISSION`, inserts a
  `blockchain_outbox` row with `status='held'` and `held_until = server_now +
  contest_window`, advances `devices.last_counter`, adds `amount_minor` to
  `offline_allowances.consumed_minor`, and appends a reconciliation event.
- An identical replay (`tx_id` and payload hash) returns the stored state and
  `chain_status` with `code = "DUPLICATE_TX"`. The same `tx_id` with different
  bytes is a conflict. Item-level conflict codes use `REVIEW_REQUIRED`; rejected
  items use `REJECTED`.
- A `COUNTER_REPLAY`/`ALLOWANCE_EXHAUSTED` conflict is **frozen as a review**:
  the accepted transaction becomes the `first` claim and the incoming payment is
  stored in `review_claims` as the `other` claim. The item result then carries
  `review_id`, and replaying it returns the same review. Once a review resolves
  against the claim, replaying it returns `REJECTED` with `code = "CONFLICT"` and
  the `review_id`.
- A conflict whose accepted `first` claim is already chain-bound (`submitted`,
  `confirming` or `confirmed` on the outbox) is **not** turned into a review:
  the chain registration is final, so the item is `REJECTED` with
  `code = "CHAIN_BOUND"`. Expired transactions have already returned their
  consumption and are never chosen as the `first` claim.
- `DUPLICATE_TX_DIFFERENT_PAYLOAD` is reported but not turned into a review, and
  conflicts with no accepted transaction on the allowance stay unpersisted.

`chain_status` values: `held`, `submitted`, `confirming`, `confirmed`, `failed`, `review`.
Internal attempt counts and errors are never exposed.

### 3.3.1 Verify and history

```json
POST /transactions/verify   { "tx_id": "hex sha256", "qr_b64": "base64 of OFPAY1 bytes" }
→ 200 { "valid": true }
→ 200 { "valid": false, "tx_id": "…", "code": "COUNTER_REPLAY" }
```

Verify is an authenticated, **read-only** preflight: it never writes a transaction,
counter or allowance consumption. It decodes the QR, checks the submitted
`tx_id`, looks up the issuer and device keys, binds the signed allowance to the
stored row, and runs the engine's `verify_qr` and `validate_payment` against
server time, the device's `last_counter` and the allowance's `consumed_minor`.
Rejections stay `200` with `data.valid = false` and the same engine codes used
by sync; malformed JSON or a missing session use the normal error envelope.
The preflight is scoped to the caller's own sender device and allowance: a
foreign device or allowance returns `data.valid = false` (for example
`DEVICE_NOT_REGISTERED` or `ALLOWANCE_MISMATCH`) rather than revealing another
account's payment state. Each user may call verify 60 times per 15 minutes
(in-process); further calls return `RATE_LIMITED` (429) with
`details.retry_after_secs`.

```json
GET /transactions?status=&cursor=&limit=
→ { "transactions": [ { "tx_id": "…", "direction": "sent | received | self",
                        "amount_minor": 3000, "currency": "GHS",
                        "status": "BLOCKCHAIN_SUBMISSION",
                        "chain_status": "held",
                        "counterparty_wallet_id": "uuid",
                        "created_at_device": 123, "payment_expires_at": 456,
                        "server_received_at": "…Z", "failure_code": null } ],
    "next_cursor": "opaque-or-absent" }

GET /transactions/{tx_id}
→ { "tx_id": "…", "direction": "sent | received | self", "batch_id": "uuid",
    "allowance_id": "uuid", "sender_wallet_id": "uuid",
    "recipient_wallet_id": "uuid", "counterparty_wallet_id": "uuid",
    "sender_device_id": "uuid", "sender_key_id": "hex",
    "amount_minor": 3000, "currency": "GHS", "counter": 1,
    "created_at_device": 123, "payment_expires_at": 456,
    "server_received_at": "…Z", "status": "BLOCKCHAIN_SUBMISSION",
    "chain_status": "held", "failure_code": null }
```

History is newest-first and only includes transactions where a wallet owned by
the caller is the sender or recipient; `direction` and `counterparty_wallet_id`
are relative to the caller. `status` filters on the transaction state
(`BLOCKCHAIN_SUBMISSION`, `REVIEW_REQUIRED`, `REJECTED`, `EXPIRED`, `CONFLICT`,
`RECONCILED`). `limit` is 1–100 (default 20); the opaque `next_cursor` is absent
on the last page. Detail returns `404` for an unknown transaction or one the
caller is not party to, so existence is not leaked.

### 3.3.2 Chain status and settlement

```json
GET /blockchain/transaction/{tx_id}
→ { "tx_id": "…", "state": "BLOCKCHAIN_SUBMISSION",
    "chain_status": "confirming", "blockchain_tx_hash": "0x…",
    "block_number": 42, "confirmed_at": null }
```

`chain_status` mirrors the outbox row (`held`, `submitted`, `confirming`,
`confirmed`, `failed`, `review`); `blockchain_tx_hash`, `block_number` and
`confirmed_at` come from the durable `blockchain_records` row. The endpoint is
participant-scoped (sender or recipient wallet) and returns `404` otherwise. It
never calls Besu on the request path — it reports stored state only.

**Settlement happens when the chain confirms**, not at sync or review-decision
time (see §4.7 of [`architecture.md`](architecture.md)):

- The sender's `reserved_minor` is reduced by `amount_minor` and the recipient's
  `available_minor` increased by the same; the transaction becomes `RECONCILED`,
  the outbox row `confirmed`, and the chain record `confirmed` with the receipt's
  block number and hash. Settlement runs in one DB transaction guarded by the
  transaction row, so a repeated tick cannot move money twice.
- A `registerTransaction` duplicate revert (`AlreadyRegistered`) is treated as
  final success without a new hash; the worker re-checks `isRegistered(tx_id)`
  before trusting the revert, so an unrelated failure is never settled.
- Submission and receipt failures retry with the documented backoff
  (10s, 1m, 5m, 15m, 1h); the fifth failure sets the outbox to `review`, the
  transaction to `REVIEW_REQUIRED` with `failure_code = "CHAIN_RETRY_EXHAUSTED"`,
  and leaves the reserve in place. An app admin can re-arm the row with
  `POST /blockchain/transaction/{tx_id}/retry` (see below).
- Before submitting a held row, the worker re-checks the payment and allowance
  `expires_at` and the allowance `not_before` against server time. A payment
  that went stale while it waited becomes `EXPIRED` (`failure_code = "EXPIRED"`),
  its outbox row `failed`, its allowance consumption returned, and nothing is
  sent to the chain; when the allowance was already `released`, the consumed
  part of the reserve is refunded to `available`.
- An open review keeps a `held` first claim out of the chain until it is
  decided. A row already `submitted`/`confirming` keeps polling and settles
  even while a review is open.
- A claimed row is processed by one worker at a time: a fresh `locked_at` is
  not reclaimed until the 120 s lock timeout. A row that fails processing
  records a failure (backoff/attempts) and does not abort the rest of the batch.

`POST /blockchain/transaction/{tx_id}/retry` is app-admin only. It accepts a
transaction parked after `CHAIN_RETRY_EXHAUSTED` only: the outbox moves
`review → held`, `attempts` resets to `0`, `next_attempt_at = now()`,
`locked_at` is cleared, the transaction moves `REVIEW_REQUIRED →
BLOCKCHAIN_SUBMISSION`, `failure_code` is cleared, and a `chain_retry_requested`
reconciliation event is appended with the acting admin. The reserve is left
untouched, so settlement still happens exactly once on confirmation. Any other
state is `CONFLICT` (409); an unknown `tx_id` is `404`. Response:
`{ "tx_id": "…", "state": "BLOCKCHAIN_SUBMISSION", "chain_status": "held" }`.

`GET /blockchain/audit` is app-admin only and answers the other direction:
"does the notary still agree with the database?" It reads every retained
`TransactionRegistered` log from the notary (`eth_getLogs`) and diffs it against
`transactions`/`blockchain_records`. The same check runs on a timer inside the
chain worker (`OFPAY_CHAIN_AUDIT_INTERVAL_SECS`, default 300; `0` disables the
timer) and logs each finding.

```json
GET /blockchain/audit
→ { "ok": false, "chain_id": 1337, "checked_at_block": 42,
    "transactions": 10, "reconciled": 8, "confirmed_records": 8,
    "chain_registrations": 7, "checkpoints": 3,
    "last_checkpoint_epoch": 3, "findings": [
      { "kind": "confirmed_not_on_chain", "tx_id": "…",
        "state": "RECONCILED", "chain_status": "confirmed",
        "db_block_number": 42, "db_tx_hash": "0x…" },
      { "kind": "checkpoint_not_on_chain", "epoch": 2,
        "detail": "the notary has no checkpoint for this epoch" } ] }
```

`ok` is true only when `findings` is empty. Transaction findings carry `tx_id`;
checkpoint findings carry `epoch` (and a human `detail`). Finding kinds are
`reconciled_without_confirmed_record`, `confirmed_record_not_reconciled`,
`confirmed_not_on_chain`, `block_mismatch`, `hash_mismatch`,
`chain_registration_unknown`, `chain_registration_unsettled`,
`checkpoint_hash_mismatch`, `checkpoint_not_on_chain`,
`checkpoint_entry_unsettled` and `checkpoint_chain_broken`. A
`BLOCKCHAIN_SUBMISSION` transaction whose registration is already on chain is
in flight, not a finding; it settles on a later worker tick. The endpoint
connects to Besu on the request, so it is admin-only and absent a configured
chain it returns `BLOCKCHAIN_UNAVAILABLE` (503). A node that prunes logs only
returns its retained window; point the audit at a full node for the full
history.

**Audit checkpoints.** Every `OFPAY_CHAIN_CHECKPOINT_INTERVAL_SECS` (default
900; `0` disables anchoring) the chain worker commits the current reconciled
`tx_id` set to a root, hashes a domain-separated canonical `Checkpoint`
payload (`ofpay/checkpoint/v1`) and calls `anchorCheckpoint(epoch, hash)` on the
notary. A checkpoint is only created when the root changes, and each anchor
links to the previous one through `previous_hash`, forming a hash chain. One
anchor is in flight at a time; a submit is recovered from `checkpointAt` if the
process dies between the node accepting it and the database update. Epochs are
strictly increasing and each is written once on-chain. A transport failure
without a transaction hash retries the same epoch; a terminal mined revert keeps
its `failed` row for the audit and the worker opens the next epoch instead of
wedging.

The audit recomputes the root and hash from the stored `registrations`, checks
that `checkpointAt(epoch)` returns the same hash, verifies the chain link, and
requires every committed `tx_id` to still be `RECONCILED` with a `confirmed`
record. A database owner who rewrites a settled transaction therefore no longer
matches the immutable anchor, even if they also edit `blockchain_records`.

`GET /blockchain/checkpoints` is app-admin only and lists the newest 50 rows
from `chain_checkpoints` (read-only database view; it does not call Besu):

```json
GET /blockchain/checkpoints
→ { "checkpoints": [
      { "epoch": 3, "chain_id": 1337, "from_block": 0, "to_block": 42,
        "tx_count": 8, "root": "…", "checkpoint_hash": "…",
        "previous_hash": "…", "status": "anchored",
        "anchor_tx_hash": "0x…", "anchor_block_number": 42,
        "created_at": "…Z", "updated_at": "…Z" } ] }
```

Reconciliation history is exposed per transaction:

```json
GET /transactions/{tx_id}/reconciliation
→ { "tx_id": "…", "events": [
      { "id": "uuid", "event_type": "sync_accepted",
        "from_state": null, "to_state": "BLOCKCHAIN_SUBMISSION",
        "actor_user": "uuid-or-null", "detail": {…}, "created_at": "…Z" } ] }
```

Events are oldest-first. The endpoint is participant-scoped (sender or recipient
wallet) and returns `404` otherwise, matching the detail endpoint.

### 3.4 Idempotency (P1-1)

Three layers, all active:

> Implementation status: `POST /allowances` and `POST /transactions/sync` honour
> `Idempotency-Key` (UUID v4) with scope `(user_id, device_id, route, key)`,
> store the request hash and the response in `idempotency_keys`, and a
> background sweep deletes records past the retention window.

1. `Idempotency-Key` header — active for `POST /allowances` and `POST /transactions/sync`. Scope `(user_id, device_id, route, key)`; stores request hash and response; mismatched hash → `IDEMPOTENCY_CONFLICT`.
2. `batch_id` in the body — recorded on admitted transactions and groups a logical retry. Per-item `tx_id` replay is what prevents duplicate effects.
3. `tx_id` — natural per-item key (`UNIQUE(tx_id)`); identical replay returns prior status; same `tx_id` with different bytes → `DUPLICATE_TX_DIFFERENT_PAYLOAD`.

Locked P1 behaviour:

- **Retention: 7 days.** An hourly sweep in the service binary deletes expired idempotency records (the same worker family also sweeps expired sessions and device challenges in bounded batches); `reconciliation_events` remain append-only and untouched. An expired row is treated as absent even before the sweep: reusing its key starts a fresh claim and replaces the expired record (new id, request hash, expiry and response), so expired keys cannot outlive the window. Domain-level uniqueness still prevents double effects after the window — retention controls response replay convenience, not money safety.
- **Replay body:** the stored hash detects a replay; `/transactions/sync`, `/transactions/{id}` and `/blockchain/transaction/{id}` regenerate the domain payload from current DB state (fresh `meta.server_time`) so a delayed client never sees a stale status. Non-status mutations such as `POST /allowances` return the stored response verbatim — re-running issuance would reserve funds twice.
- **Hash input:** canonicalised JSON body only (sorted keys, no `meta`); headers other than the key itself are excluded. Deterministic across client retries.

#### Retrying `POST /transactions/sync`

The client owns retries; these rules keep a retry from becoming a second payment (`B-support`):

- **One key per logical batch, resent verbatim.** Mint a fresh `Idempotency-Key` (UUID v4) per batch and resend the *same* key and body on timeout, connection reset or `500 INTERNAL`. A resent item is matched on `tx_id` and comes back `DUPLICATE_TX` with its current status, so the retry cannot post the same payment twice.
- **A changed body under the same key is a client bug.** `IDEMPOTENCY_CONFLICT` (409) means the key was reused with different bytes; resending keeps failing. Use a new key only for a genuinely new batch.
- **Per-item results are authoritative.** A `200` batch can mix accepted items, `DUPLICATE_TX` replays, `DUPLICATE_TX_DIFFERENT_PAYLOAD` conflicts and item-level rejections. Only retry items that are not terminal; a terminal item resent returns its stored status rather than a new effect.
- **Retention is 7 days** (`RETENTION_DAYS`). After the window the idempotency row is swept, but the `UNIQUE(tx_id)` transaction row still blocks a duplicate effect: a resend returns `DUPLICATE_TX` with the prior state (or `DUPLICATE_TX_DIFFERENT_PAYLOAD` if the bytes differ), never a second claim. A 409 is never a transient signal — retrying it unchanged cannot succeed.

### 3.5 Review decisions and app admins (P1)

A sync conflict freezes both claims as a review (`reviews` + `review_claims`). Admins inspect it and vote:

```json
GET  /reviews?state=open&limit=20
→ { "reviews": [ { "review_id": "uuid", "state": "open", "decision": null,
                   "reason": "COUNTER_REPLAY", "created_at": "…Z", "resolved_at": null,
                   "first": { "tx_id": "…", "amount_minor": 1000, "sender_wallet_id": "…",
                              "recipient_wallet_id": "…", "counter": 1,
                              "state": "BLOCKCHAIN_SUBMISSION" },
                   "other": { "tx_id": "…", "amount_minor": 2000, … },
                   "votes": [ { "admin_user_id": "uuid", "decision": "CONFIRM_FIRST",
                                "created_at": "…Z" } ] } ] }

GET  /reviews/{id}   → the same object
POST /reviews/{id}/decisions  { "decision": "CONFIRM_FIRST | AWARD_OTHER | REJECT_BOTH" }
→ 200 { …review… }
```

Implementation (`services/api/src/routes/reviews.rs`):

- Each admin has one immutable vote per review. The second matching vote resolves it in the same transaction; `state` becomes `resolved` and the final `decision` is stored. Repeating an identical vote is idempotent, a different vote by the same admin is `CONFLICT` (409), and a decision on an already-resolved review returns its final state.
- An admin who owns a wallet on either claim is recused (`FORBIDDEN`, 403); a review with fewer than two eligible admins cannot be decided (`CONFLICT`, 409).
- `CONFIRM_FIRST` keeps the first transaction and its outbox row and marks the other claim `rejected`.
- `AWARD_OTHER` reverses the first claim's `consumed_minor`, marks it `CONFLICT`/`AWARDED_OTHER`, fails its outbox row, inserts the other claim as `BLOCKCHAIN_SUBMISSION` with a fresh held outbox row, and charges its allowance.
- `REJECT_BOTH` reverses the first claim's `consumed_minor`, marks it `CONFLICT`/`REJECTED_BOTH`, fails its outbox row, and rejects the other claim without inserting a transaction.
- Once the first claim is chain-bound (`submitted`/`confirming`/`confirmed`), `AWARD_OTHER` and `REJECT_BOTH` are refused with `CONFLICT`; `CONFIRM_FIRST` is still allowed and only rejects the other claim. No new review is opened against a chain-bound first claim (`CHAIN_BOUND`, §3.3), and only live claims (`BLOCKCHAIN_SUBMISSION`/`REVIEW_REQUIRED`) can be closed by a reversal.
- A reversal of a held first claim whose outbox row is currently claimed by the chain worker (`locked_at` younger than 120 s) is refused with `CONFLICT` and can be retried, so a submission in flight is not orphaned mid-RPC.
- `AWARD_OTHER` re-validates the awarded claim under lock: a past `payment_expires_at` or an expired allowance returns `EXPIRED` (422), an allowance whose `not_before` is still in the future returns `CONFLICT`, and the awarded claim's counter advances `devices.last_counter` to at least its own value.
- Every decision appends `reconciliation_events` for the review and each claim.
- **Settlement happens on chain confirmation, not at decision time.** A decision only corrects `consumed_minor`, transaction states and outbox rows; `reserved_minor` moves when the notary confirms the surviving claim (§3.3.2). Because `consumed_minor` is corrected, the §4.8 release job also returns the right unused reserve at `expires_at + contest_window` for rejected or awarded-away claims.
- Partial unique indexes on `transactions` cover only live states, so a resolved `CONFLICT` claim can coexist with the awarded claim.

Initial application admins: **`Tazorx7`, `asarepok`, `Neequaye279`** (all three are GitHub write collaborators; application admin status itself is stored in the app-level `admins` table, independent of repository roles). The API has no GitHub identity, so bootstrap entries in `OFPAY_INITIAL_ADMINS` are matched to app users by UUID or E.164 phone; an optional GitHub login is stored for audit. The admin list is **changeable** via `/admins`, with every change appended to `admin_events`.

```json
GET /admins
→ { "admins": [ { "user_id": "uuid", "phone_e164": "+233…",
                  "github_login": "Tazorx7", "status": "active" } ] }

POST /admins          { "user_id": "uuid" }   // or { "phone_e164": "+233…" }
→ 201 { "user_id": "…", "phone_e164": "…", "github_login": "…", "status": "active" }

DELETE /admins/{user_id}
→  200 { "user_id": "…", "phone_e164": "…",
         "github_login": "…", "status": "removed" }
```

Adding an existing active admin is idempotent and returns the persisted row,
including its stored `github_login`; add and remove never invent or blank the
login. Removing the last active admin is refused with `CONFLICT`. Admin changes
take effect on the next request because the guard reads the table every time.
`OFPAY_INITIAL_ADMINS` bootstrap only inserts rows for existing users that have
no `admins` row (inserts and audit events commit in one transaction); it never
modifies an existing row or restores a removed admin, and a bootstrap failure
after a committed register/login is logged and retried rather than failing the
auth response.

### 3.6 Key rotation and revocation (P1-3)

- User-initiated `POST /devices/{device_id}/keys`: server issues a new challenge, client signs it with the **new** key, server verifies and updates `key_id` with bounded validity windows. The body is the same as enrolment minus `device_id`; the fresh challenge comes from `GET /devices/challenge`.
- Admin-initiated `POST /devices/{device_id}/revoke`: immediate revocation for compromise/dispute. It marks the device and all its keys `revoked`, closes any overlap, and appends a `device_revoked` admin event. It is implemented and requires an app admin. It does not release reserves; that is the release job.
- **Bounded overlap:** the old key remains verifiable for its *existing* allowances until `min(24h, allowance.expires_at)`, but cannot authorise new payments. Short allowance lifetimes keep the exposure small; admin revocation overrides the overlap immediately. Rotation sets the retired key's `valid_to` to `min(now()+24h, latest live allowance expiry for that key)`, or `now()` when the key has no live allowance, so it never outlives the allowances it still vouches for.
- The device-wide counter **continues** across a same-device rotation; resetting it would look like `COUNTER_REPLAY`. A new `device_id` starts a fresh counter lineage (the P0-06 recovery path).
- No automatic time-based rotation in MVP — rotation is event-driven.

## 4. Amounts, caps and time

Locked values (P1 confirmations; see PRD §21):

| Parameter | Rule |
| --- | --- |
| `amount_minor` | `> 0`; `u64` in payload; server caps and stores as `BIGINT CHECK >= 0` |
| Allowance cap | **10,000 pesewas** per request (server config) |
| Initial simulated wallet | **500,000 pesewas** (seed config) |
| Contest window | 5 minutes (configurable) |
| Arithmetic | `checked_add` everywhere; overflow → `AMOUNT_INVALID` (422) |
| `expires_at` | Strict: `server_now >= expires_at` → `EXPIRED`; no grace |
| `not_before` | Issued as `server_now - 60s` so allowance is immediately valid |
| Reserve release | `expires_at + contest_window`, skipped for claims under review |

## 5. QR payload and on-chain contract (P1-2 / P1-5)

- QR encodes **raw binary CBOR** in byte mode with a small `OFPAY1` magic/version header; base64url text is only for logs and golden vectors. The exact encoding, decode/verify and creation calls Dart uses are in [`FFI.md`](FFI.md).
- Budget: **600 bytes target / 800 bytes hard cap** at ECC level **M**; the golden-vector CI check fails above target. Compact 8-byte `key_id` is the first mitigation. No animated/multi-frame QR in MVP.
- The notary is implemented as `OfpayTransactionNotary` in `blockchain/contracts/` (Foundry tests and deploy script; local deployment guide in `blockchain/README.md`). It stores **`bytes32 txId` only** (the P0-03 SHA-256 hash), emits `TransactionRegistered(txId indexed, submitter indexed, timestamp)`, and rejects duplicates with `AlreadyRegistered` (backend maps a matching-hash revert to success) and the zero ID with `InvalidTransactionId`. `registerTransaction` is restricted to an **immutable** `backendSigner` (constructor rejects the zero address; no pause/admin/rotation function in MVP); `isRegistered(bytes32)` is a view helper. No amounts, wallet IDs or identities on-chain.

## 6. Implementation status

`services/api/` (crate `ofpay-api`, binary `ofpay-api`) is the Axum service. It currently implements the envelope, request-id and error contract plus:

| Endpoint | State |
| --- | --- |
| `POST /auth/register` | Implemented — Argon2id password hash, user + seeded wallet + session in one transaction |
| `POST /auth/login` | Implemented — new opaque token; only `SHA-256(token)` is stored |
| `GET /devices/challenge` | Implemented — session-scoped 32-byte nonce, single use, configurable TTL |
| `POST /devices` | Implemented — engine verifies `ofpay/challenge/v1`; creates the device and its active key |
| `POST /devices/{device_id}/keys` | Implemented — new-key proof, retires the old key with a bounded overlap (capped at live allowance expiry), counter preserved |
| `POST /devices/{device_id}/revoke` | Implemented — app-admin guard; revokes device and keys immediately, appends an event |
| `GET /devices/keys/{key_id}` | Implemented — session-guarded device public key for offline-verify bootstrap, `404` when unknown |
| `POST /allowances` | Implemented — reserves the capped amount, engine-signed allowance, idempotent |
| `GET /allowances/active` | Implemented — caller's active/unexpired allowances, optional `?device_id=` |
| `POST /transactions/sync` | Implemented — auth + device/issuer signatures, per-item 200 outcomes, admitted rows + held outbox, conflicts frozen as reviews |
| `POST /transactions/verify` | Implemented — authenticated read-only preflight; `data.valid` plus engine code, no writes |
| `GET /transactions` | Implemented — participant-scoped newest-first history, state filter and cursor pagination |
| `GET /transactions/{id}` | Implemented — participant-scoped detail (`404` otherwise) |
| `GET /blockchain/transaction/{id}` | Implemented — participant-scoped outbox/chain status from stored state |
| `POST /blockchain/transaction/{id}/retry` | Implemented — app-admin re-arm of a `CHAIN_RETRY_EXHAUSTED` row; reserve untouched |
| `GET /blockchain/audit` | Implemented — app-admin DB↔chain diff, on demand and on a worker timer |
| `GET /blockchain/checkpoints` | Implemented — app-admin list of anchored audit checkpoints (newest 50) |
| `GET /transactions/{id}/reconciliation` | Implemented — participant-scoped append-only event history |
| `GET /reviews`, `GET /reviews/{id}` | Implemented — admin-only review list/detail with both frozen claims and votes |
| `POST /reviews/{id}/decisions` | Implemented — one immutable vote per admin, 2-of-3 resolution, recusal, atomic execution |
| `GET/POST/DELETE /admins` | Implemented — active-admin list, idempotent add/reactivate, last-admin protection, audit events |
| `GET /wallets/me` | Implemented — `wallet_id`, `available_minor`, `reserved_minor`, `version` |
| `GET /wallets/balance` | Implemented — `available_minor`, `reserved_minor`, `as_of` (server UTC snapshot) |
| `GET /config/keys` | Implemented — `key_id` computed by `payment-engine::key_id`, plus `chain_context` |
| `GET /healthz` | Implemented — pings Postgres (liveness) |

All endpoints listed in §3 are implemented.

- **Schema:** `0001_core_auth.sql` creates `users`, `wallets` and `sessions`; `0002_devices.sql` creates `devices`, `device_public_keys` and `device_challenges`; `0003_allowances.sql` creates `offline_allowances`; `0004_idempotency.sql` creates `idempotency_keys`; `0005_admins.sql` creates `admins` and `admin_events`; `0006_transactions.sql` creates `transactions`, `blockchain_outbox` and `reconciliation_events`; `0007_reviews.sql` creates `reviews`, `review_claims` and `review_votes` and replaces the blanket counter constraints with live-state partial unique indexes; `0008_chain_records.sql` creates `blockchain_records` (nullable `blockchain_tx_hash`, because an `AlreadyRegistered` duplicate settles without a new hash); `0009_chain_checkpoints.sql` creates `chain_checkpoints` (monotonic epoch PK, committed `registrations` snapshot, `checkpoint_hash`/`previous_hash` hash chain, status `pending|submitted|anchored|failed|superseded`); `0010_audit_hardening.sql` adds `release_failed_at`/`release_error` to `offline_allowances` and changes actor/target user foreign keys on `admins`, `admin_events`, `review_votes` and `reconciliation_events` to `ON DELETE RESTRICT` so audit history cannot be deleted or nulled by user deletion. Migrations run at service start (sqlx) and are also applied by the CI `migrations` job.
- **Configuration:** `DATABASE_URL` is required. Optional: `OFPAY_BIND` (default `127.0.0.1:8080`), `OFPAY_ALLOWANCE_CAP_MINOR` (10,000), `OFPAY_WALLET_SEED_MINOR` (500,000), `OFPAY_CONTEST_WINDOW_SECS` (300), `OFPAY_SESSION_TTL_SECS` (86,400), `OFPAY_CHALLENGE_TTL_SECS` (300), `OFPAY_ALLOWANCE_TTL_SECS` (1,800), `OFPAY_ISSUER_SEED` (base64 32-byte Ed25519 seed; derived public key is also served by `GET /config/keys`), `OFPAY_ISSUER_KEYS` (comma-separated base64 Ed25519 public keys), `OFPAY_CHAIN_CONTEXT` (`ofpay-devnet`; every signed payment must match it), `OFPAY_MAX_SYNC_BATCH` (100), and `OFPAY_INITIAL_ADMINS` (comma-separated UUIDs, E.164 phones, or `user_id=…;login=…` entries). The chain worker starts only when `BESU_RPC_URL` and `OFPAY_NOTARY_ADDRESS` are set together with exactly one signer source (inline `BACKEND_SIGNER_PRIVATE_KEY` or Vault); `OFPAY_CHAIN_CONFIRMATIONS` (1), `OFPAY_CHAIN_GAS_LIMIT` (100,000), `OFPAY_CHAIN_AUDIT_INTERVAL_SECS` (300; `0` disables the timer, the endpoint still runs on demand) and `OFPAY_CHAIN_CHECKPOINT_INTERVAL_SECS` (900; `0` disables on-chain checkpoint anchoring) tune it. The cap and seeded wallet are enforced by `POST /allowances`; without `OFPAY_ISSUER_SEED` issuance returns `INTERNAL`. The binary sweeps expired idempotency records, sessions and device challenges hourly; on `SIGINT`/`SIGTERM` it stops accepting requests, signals all background workers, waits up to 15 s per worker for its current pass, and exits.

  The chain worker is **disabled unless** `BESU_RPC_URL` (`https://` JSON-RPC endpoint, or plain `http://` only on loopback; remote plaintext HTTP is refused) and `OFPAY_NOTARY_ADDRESS` (20-byte hex notary address) are set together with **exactly one** signer source: `BACKEND_SIGNER_PRIVATE_KEY` (32-byte hex, local development) or Vault. A partial set is a startup error, and setting both signer sources is rejected. Vault settings: `OFPAY_VAULT_ADDR` (an `https://` endpoint with certificate validation, or plain `http://` only on loopback — a local Vault or Vault Agent sidecar; remote plaintext HTTP requires explicit opt-in with `OFPAY_VAULT_ALLOW_INSECURE_HTTP=true`), authentication by `OFPAY_VAULT_TOKEN`, `OFPAY_VAULT_TOKEN_FILE` (agent/secret mount), or `OFPAY_VAULT_ROLE_ID` + `OFPAY_VAULT_SECRET_ID` (AppRole login), and `OFPAY_VAULT_SIGNER_PATH` (default `secret/data/ofpay/backend-signer`; KV v1 and v2 responses are both accepted) plus `OFPAY_VAULT_SIGNER_FIELD` (default `private_key`). `BACKEND_SIGNER_ADDRESS` (20-byte hex) is optional; when set, the loaded key must derive that address or the worker refuses to start. Optional chain settings: `OFPAY_CHAIN_CONFIRMATIONS` (1; QBFT gives immediate finality) and `OFPAY_CHAIN_GAS_LIMIT` (100,000). The worker polls the outbox every 5 s, polls receipts every 5 s, reclaims a locked row after 120 s, and processes 20 rows per tick. A transient RPC/Vault failure is retried every 30 s; rejected credentials, a wrong secret path, a malformed key or an address mismatch are permanent and stop the worker with an error instead of looping. The shared transport (`services/api/src/transport.rs`) validates TLS against the native root store (bundled webpki roots as fallback), refuses redirects, bounds connect time to 5 s, and caps Vault calls at 10 s/64 KiB and Besu JSON-RPC calls at 30 s/4 MiB. A malformed `isRegistered` bool word is a transport error; after a reverted receipt a failed lookup reschedules the next poll instead of recording a chain failure.
- **Framework errors:** unknown path → `NOT_FOUND`, wrong method → `METHOD_NOT_ALLOWED`, malformed or missing JSON, invalid query parameters or request-body schema mismatches → `PAYLOAD_MALFORMED` with a generic client message (parser/serde detail is logged server-side only); a JSON body above Axum's 2 MiB limit → `PAYLOAD_TOO_LARGE`.
- **Tests:** unit tests cover config parsing (including the Vault signer source, token/AppRole exclusivity and the expected-address check), the Vault KV client (token and AppRole auth, KV v1/v2 layouts, terminal vs retryable failures), error-code mapping, envelope, password/token handling, challenge proof binding and idempotency-key validation; `auth_flow.rs` drives register/login/wallet and per-phone authentication rate limiting, `devices_flow.rs` covers the device lifecycle and the allowance-bounded rotation overlap, `allowances_flow.rs` covers issuance/caps/replay and reserve release, `admin_flow.rs` covers bootstrap/list/add/remove/last-admin, concurrent last-admin removal, and device revocation, `sync_flow.rs` covers accepted/held, duplicate replay, sync `Idempotency-Key` replay/body-conflict, counter conflict, expiry, bad signatures, unknown recipients, foreign/revoked devices, exhaustion, the batch cap, read-only verify and participant-scoped history/detail pagination, `reviews_flow.rs` covers conflict persistence, all three decisions, vote/recusal rules, chain-bound refusal, listing and cross-allowance counter conflicts, and `chain_flow.rs` drives submission, confirmation-depth gating, settlement, `AlreadyRegistered` handling, retry/exhaustion, open-review blocking, the admin chain retry, the participant-scoped chain-status and reconciliation-history endpoints, the DB↔chain audit (clean pass, missing registration, unknown registration, admin-only access) and on-chain checkpoints (anchor once, new epoch on root change, failed-anchor retry, crash recovery, tamper and unsettled-entry detection, admin-only listing) through a mock `ChainClient`; `vault_live.rs` (ignored) reads the signer key from a real Vault. Additional coverage: verify caller scoping and the 60/15 min limiter, sanitized JSON/query/413 rejections, expired-auth cleanup, release quarantine (bad row isolated, event emitted once, later rows released, quarantined row skipped), admin `github_login` persistence with no re-bootstrap resurrection, malformed `isRegistered` words and revert-lookup rescheduling, and Vault/Besu endpoint validation (HTTPS, loopback HTTP, remote opt-in, response caps).
