-- OFPAY offline allowances (P0 #5/#8).
--
-- The backend reserves the full cap when it issues an allowance. Signed
-- `not_before`/`expires_at` are Unix seconds because they live inside the
-- engine's canonical payload; the row's `created_at` is a server timestamp.
-- Unused reserve is released at `expires_at + contest_window` by the
-- reserve-release worker (`services/api/src/release.rs`).

CREATE TABLE offline_allowances (
    allowance_id     uuid PRIMARY KEY,
    nonce            bytea NOT NULL UNIQUE CHECK (octet_length(nonce) = 32),
    wallet_id        uuid NOT NULL REFERENCES wallets (id) ON DELETE CASCADE,
    device_id        uuid NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    key_id           bytea NOT NULL REFERENCES device_public_keys (key_id)
                     CHECK (octet_length(key_id) = 8),
    issuer_key_id    bytea NOT NULL CHECK (octet_length(issuer_key_id) = 8),
    max_amount_minor bigint NOT NULL CHECK (max_amount_minor > 0),
    consumed_minor   bigint NOT NULL DEFAULT 0 CHECK (consumed_minor >= 0),
    mode             text NOT NULL CHECK (mode IN ('multi_spend', 'single_use')),
    currency         text NOT NULL DEFAULT 'GHS' CHECK (currency = 'GHS'),
    not_before       bigint NOT NULL,
    expires_at       bigint NOT NULL,
    signature        bytea NOT NULL CHECK (octet_length(signature) = 64),
    status           text NOT NULL DEFAULT 'active'
                     CHECK (status IN ('active', 'exhausted', 'expired',
                                       'released', 'review')),
    created_at       timestamptz NOT NULL DEFAULT now(),
    released_at      timestamptz,
    CONSTRAINT offline_allowances_consumed_chk
        CHECK (consumed_minor <= max_amount_minor),
    CONSTRAINT offline_allowances_expiry_chk
        CHECK (expires_at > not_before)
);

CREATE INDEX offline_allowances_wallet_idx
    ON offline_allowances (wallet_id, status);
CREATE INDEX offline_allowances_device_idx
    ON offline_allowances (device_id, status);
CREATE INDEX offline_allowances_expiry_idx ON offline_allowances (expires_at);
