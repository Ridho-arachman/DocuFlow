-- Migration: create idempotency_keys table (job_db)
-- Service: job
-- Up migration
-- Task: T-030 (DATABASE.md §3.5), T-023 (request_hash)
--
-- Idempotency keys for job-service operations (e.g. jobs/{id}/confirm).
-- Scope: (user_id, operation, key) per PRD §5 / DATABASE.md §3.5.
-- request_hash (hex SHA-256 of the request body, T-023) detects idempotency-key
-- reuse with a different body and answers with 409 IDEMPOTENCY_KEY_REUSED.
--
-- Ownership: job_db (client Idempotency-Key for confirm).
-- Internal money calls (job → wallet debit/refund) do NOT use this table:
-- their idempotency is the ledger unique constraint on job_id (wallet_ledger_dedup).

CREATE TABLE idempotency_keys (
    user_id UUID NOT NULL,
    operation VARCHAR(50) NOT NULL,
    key VARCHAR(255) NOT NULL,
    response_status INT NOT NULL,
    response_body JSONB NOT NULL,
    request_hash VARCHAR(64) NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,

    PRIMARY KEY (user_id, operation, key)
);

CREATE INDEX idx_idempotency_keys_expires_at ON idempotency_keys (expires_at);

COMMENT ON TABLE idempotency_keys IS 'Cached responses for idempotent job-service operations';
COMMENT ON COLUMN idempotency_keys.user_id IS 'User id scoping the idempotency key';
COMMENT ON COLUMN idempotency_keys.operation IS 'Operation type (e.g. "confirm")';
COMMENT ON COLUMN idempotency_keys.key IS 'Client-provided Idempotency-Key header value';
COMMENT ON COLUMN idempotency_keys.response_status IS 'Cached HTTP status for replay';
COMMENT ON COLUMN idempotency_keys.response_body IS 'Cached response body for replay';
COMMENT ON COLUMN idempotency_keys.request_hash IS 'Hex SHA-256 fingerprint of the request body (T-023)';
COMMENT ON COLUMN idempotency_keys.created_at IS 'Row creation timestamp';
COMMENT ON COLUMN idempotency_keys.expires_at IS 'TTL expiry; key treated as new request after this';
COMMENT ON INDEX idx_idempotency_keys_expires_at IS 'Supports expiry-sweep cleanup job';
