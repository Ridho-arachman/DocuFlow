-- Migration: create idempotency_keys table (wallet_db)
-- Service: wallet
-- Up migration
-- Task: T-020 (DATABASE.md §3.5)
--
-- Idempotency keys for wallet operations (top-up)
-- Scope: (user_id, operation, key) per PRD §5
-- 
-- Ownership: wallet_db (top-up operations)
-- Internal money calls (job → wallet debit/refund) do NOT use this table:
-- their idempotency is the ledger unique constraint on job_id (wallet_ledger_dedup)

CREATE TABLE idempotency_keys (
    user_id UUID NOT NULL,
    operation VARCHAR(50) NOT NULL,
    key VARCHAR(255) NOT NULL,
    response_status INT NOT NULL,
    response_body JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,
    
    PRIMARY KEY (user_id, operation, key)
);

-- Index for cleanup job (prune expired rows)
CREATE INDEX idx_idempotency_keys_expires_at ON idempotency_keys (expires_at);

-- Comments for documentation
COMMENT ON TABLE idempotency_keys IS 'Cached responses for idempotent wallet operations (top-up)';
COMMENT ON COLUMN idempotency_keys.key IS 'Client-provided Idempotency-Key header value';
COMMENT ON COLUMN idempotency_keys.operation IS 'Operation type (e.g., "topup")';
COMMENT ON COLUMN idempotency_keys.response_body IS 'Cached response body for replay';