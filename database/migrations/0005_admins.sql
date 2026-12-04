-- OFPAY application admins (P0 #7, P1).
--
-- Admin status is independent of GitHub repository roles. The list is
-- changeable via /admins and every change is recorded as an append-only event.
-- "Added by" is NULL only for the bootstrap rows seeded from configuration.

CREATE TABLE admins (
    user_id      uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    github_login text,
    status       text NOT NULL DEFAULT 'active'
                 CHECK (status IN ('active', 'removed')),
    added_by     uuid REFERENCES users (id) ON DELETE SET NULL,
    added_at     timestamptz NOT NULL DEFAULT now(),
    removed_at   timestamptz,
    CONSTRAINT admins_removed_chk
        CHECK ((status = 'removed') = (removed_at IS NOT NULL))
);

CREATE INDEX admins_status_idx ON admins (status);

CREATE TABLE admin_events (
    id           uuid PRIMARY KEY,
    target_user  uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    action       text NOT NULL CHECK (action IN ('added', 'removed', 'device_revoked')),
    actor_user   uuid REFERENCES users (id) ON DELETE SET NULL,
    github_login text,
    detail       jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at   timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX admin_events_target_idx ON admin_events (target_user, created_at DESC);
