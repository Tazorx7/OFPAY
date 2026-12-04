-- OFPAY idempotency keys (P1-1).
--
-- Scope is `(user_id, device_id, route, key)`. The stored body is the domain
-- `data` object, so a replay can regenerate the envelope with a fresh
-- `meta.server_time`. Retention is 7 days; cleanup is left to the worker that
-- will also release expired allowance reserves.

CREATE TABLE idempotency_keys (
    id           uuid PRIMARY KEY,
    user_id      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    device_id    uuid NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    scope        text NOT NULL,
    key          text NOT NULL,
    request_hash bytea NOT NULL CHECK (octet_length(request_hash) = 32),
    status_code  smallint,
    response     text,
    created_at   timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz NOT NULL,
    CONSTRAINT idempotency_keys_scope_unique
        UNIQUE (user_id, device_id, scope, key),
    CONSTRAINT idempotency_keys_response_chk
        CHECK ((status_code IS NULL) = (response IS NULL))
);

CREATE INDEX idempotency_keys_expiry_idx ON idempotency_keys (expires_at);
