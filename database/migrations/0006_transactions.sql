-- OFPAY transaction sync, held chain outbox and reconciliation audit.
--
-- An admitted transaction is inserted in the same DB transaction as its
-- allowance consumption, device counter advance and outbox row. A conflict is
-- reported per item by the API; REVIEW_REQUIRED cases and the 2-of-3 decision
-- flow are persisted by `0007_reviews.sql`.
--
-- `tx_id` is the engine's lower-case hex SHA-256 of the domain-prefixed payment
-- bytes. `payload_hash` is the same hash of those bytes; both are checked by the
-- engine before insert. Times inside a payment are Unix seconds; server
-- timestamps remain timestamptz UTC.

CREATE TABLE transactions (
    tx_id                text PRIMARY KEY
                         CHECK (tx_id ~ '^[0-9a-f]{64}$'),
    payload_hash         bytea NOT NULL UNIQUE
                         CHECK (octet_length(payload_hash) = 32),
    batch_id             uuid NOT NULL,
    allowance_id         uuid NOT NULL
                         REFERENCES offline_allowances (allowance_id)
                         ON DELETE RESTRICT,
    sender_wallet_id     uuid NOT NULL REFERENCES wallets (id)
                         ON DELETE RESTRICT,
    recipient_wallet_id  uuid NOT NULL REFERENCES wallets (id)
                         ON DELETE RESTRICT,
    sender_device_id     uuid NOT NULL REFERENCES devices (id)
                         ON DELETE RESTRICT,
    sender_key_id        bytea NOT NULL CHECK (octet_length(sender_key_id) = 8),
    amount_minor         bigint NOT NULL CHECK (amount_minor > 0),
    currency             text NOT NULL DEFAULT 'GHS' CHECK (currency = 'GHS'),
    counter              bigint NOT NULL CHECK (counter > 0),
    created_at_device    bigint NOT NULL,
    payment_expires_at   bigint NOT NULL,
    server_received_at   timestamptz NOT NULL DEFAULT now(),
    state                text NOT NULL
                         CHECK (state IN ('BLOCKCHAIN_SUBMISSION',
                                          'REVIEW_REQUIRED',
                                          'REJECTED',
                                          'EXPIRED',
                                          'CONFLICT',
                                          'RECONCILED')),
    failure_code         text,
    CONSTRAINT transactions_device_counter_unique
        UNIQUE (sender_device_id, counter),
    CONSTRAINT transactions_allowance_counter_unique
        UNIQUE (allowance_id, counter)
);

CREATE INDEX transactions_sender_idx
    ON transactions (sender_wallet_id, server_received_at DESC);
CREATE INDEX transactions_recipient_idx
    ON transactions (recipient_wallet_id, server_received_at DESC);
CREATE INDEX transactions_batch_idx ON transactions (batch_id);

CREATE TABLE blockchain_outbox (
    tx_id           text PRIMARY KEY
                    REFERENCES transactions (tx_id) ON DELETE CASCADE,
    status          text NOT NULL
                    CHECK (status IN ('held', 'submitted', 'confirming',
                                      'confirmed', 'failed', 'review')),
    held_until      bigint NOT NULL,
    locked_at       timestamptz,
    attempts        integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_at timestamptz,
    decision        text,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX blockchain_outbox_ready_idx
    ON blockchain_outbox (status, next_attempt_at, held_until);

CREATE TABLE reconciliation_events (
    id          uuid PRIMARY KEY,
    tx_id       text REFERENCES transactions (tx_id) ON DELETE CASCADE,
    event_type  text NOT NULL,
    from_state  text,
    to_state    text,
    actor_user  uuid REFERENCES users (id) ON DELETE SET NULL,
    detail      jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX reconciliation_events_tx_idx
    ON reconciliation_events (tx_id, created_at);
