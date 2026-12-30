-- Migration: create outbox_events table (job_db)
-- Service: job
-- Down migration
-- Task: T-030

DROP INDEX IF EXISTS idx_outbox_events_status_created_at;
DROP INDEX IF EXISTS idx_outbox_events_status;
DROP TABLE IF EXISTS outbox_events;
