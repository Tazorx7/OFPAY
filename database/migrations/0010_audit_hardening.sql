-- OFPAY audit hardening: release quarantine and immutable audit references.
--
-- B6: a release row that persistently fails validation (for example a wallet
-- whose reserved_minor is below the computed release) is quarantined instead
-- of being selected on every tick and starving later allowances. Operators can
-- clear release_failed_at to retry after fixing the underlying invariant.
--
-- B10: admin, vote and reconciliation audit rows must not disappear when a
-- user is deleted. Foreign keys from audit history now RESTRICT user deletion
-- instead of cascading or nulling the actor/target. There is no user-delete
-- endpoint today; a future soft-delete flow must preserve these records.

ALTER TABLE offline_allowances
    ADD COLUMN release_failed_at timestamptz,
    ADD COLUMN release_error text;

ALTER TABLE admins
    DROP CONSTRAINT admins_user_id_fkey,
    ADD CONSTRAINT admins_user_id_fkey
        FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT,
    DROP CONSTRAINT admins_added_by_fkey,
    ADD CONSTRAINT admins_added_by_fkey
        FOREIGN KEY (added_by) REFERENCES users (id) ON DELETE RESTRICT;

ALTER TABLE admin_events
    DROP CONSTRAINT admin_events_target_user_fkey,
    ADD CONSTRAINT admin_events_target_user_fkey
        FOREIGN KEY (target_user) REFERENCES users (id) ON DELETE RESTRICT,
    DROP CONSTRAINT admin_events_actor_user_fkey,
    ADD CONSTRAINT admin_events_actor_user_fkey
        FOREIGN KEY (actor_user) REFERENCES users (id) ON DELETE RESTRICT;

ALTER TABLE review_votes
    DROP CONSTRAINT review_votes_admin_user_id_fkey,
    ADD CONSTRAINT review_votes_admin_user_id_fkey
        FOREIGN KEY (admin_user_id) REFERENCES users (id) ON DELETE RESTRICT;

ALTER TABLE reconciliation_events
    DROP CONSTRAINT reconciliation_events_actor_user_fkey,
    ADD CONSTRAINT reconciliation_events_actor_user_fkey
        FOREIGN KEY (actor_user) REFERENCES users (id) ON DELETE RESTRICT;
