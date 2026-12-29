-- Migration: create jobs table (job_db)
-- Service: job
-- Down migration
-- Task: T-030

DROP INDEX IF EXISTS idx_jobs_user_id_created_at;
DROP INDEX IF EXISTS uq_jobs_source_object_key;
DROP TABLE IF EXISTS jobs;
