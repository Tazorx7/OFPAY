-- OFPAY core identity tables.
--
-- Money is BIGINT pesewas with CHECK >= 0 and no floating point anywhere.
-- Server timestamps are timestamptz (UTC). Caps live in the service config.

CREATE TABLE users (
    id            uuid PRIMARY KEY,
    phone_e164    text NOT NULL UNIQUE,
    password_hash text NOT NULL,
    display_name  text,
    created_at    timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT users_phone_e164_chk
        CHECK (phone_e164 ~ '^\+[1-9][0-9]{6,14}$')
);

CREATE TABLE wallets (
    id              uuid PRIMARY KEY,
    user_id         uuid NOT NULL UNIQUE REFERENCES users (id) ON DELETE CASCADE,
    available_minor bigint NOT NULL CHECK (available_minor >= 0),
    reserved_minor  bigint NOT NULL DEFAULT 0 CHECK (reserved_minor >= 0),
    version         bigint NOT NULL DEFAULT 0,
    created_at      timestamptz NOT NULL DEFAULT now()
);

-- Only the SHA-256 of the opaque token is stored.
CREATE TABLE sessions (
    id         uuid PRIMARY KEY,
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz
);

CREATE INDEX sessions_user_idx ON sessions (user_id);
CREATE INDEX sessions_expiry_idx ON sessions (expires_at);
