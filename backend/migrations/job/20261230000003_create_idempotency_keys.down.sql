-- Migration: create idempotency_keys table (job_db)
-- Service: job
-- Down migration
-- Task: T-030

DROP INDEX IF EXISTS idx_idempotency_keys_expires_at;
DROP TABLE IF EXISTS idempotency_keys;
