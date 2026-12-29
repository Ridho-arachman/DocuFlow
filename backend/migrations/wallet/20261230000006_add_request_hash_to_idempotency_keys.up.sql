-- Migration: add request_hash to idempotency_keys (wallet_db)
-- Service: wallet
-- Up migration
-- Task: T-023 (DATABASE.md §3.5)
--
-- Adds request_hash (hex SHA-256 of the request body) so idempotency-key reuse
-- with a different body can be detected and answered with
-- 409 IDEMPOTENCY_KEY_REUSED (API.md §7, ERROR_STATES.md §3).
--
-- Added as NOT NULL with an empty-string default so existing rows remain valid;
-- the idempotency store always writes the real hash for newly cached responses.
-- Reversible: see 20261230000006_add_request_hash_to_idempotency_keys.down.sql

ALTER TABLE idempotency_keys
    ADD COLUMN request_hash VARCHAR(64) NOT NULL DEFAULT '';

COMMENT ON COLUMN idempotency_keys.request_hash IS
    'Hex SHA-256 fingerprint of the request body, used to detect idempotency key reuse with a different body (T-023)';
