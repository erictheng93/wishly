-- Each guest ticket can have one pending email proof and one active browser session.
-- Keeping only digests on the ticket also expires credentials when the ticket is purged.
ALTER TABLE support_requests
    ADD COLUMN guest_proof_hash bytea,
    ADD COLUMN guest_proof_until timestamptz,
    ADD COLUMN guest_session_hash bytea,
    ADD COLUMN guest_session_until timestamptz;
