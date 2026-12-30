-- Migration: create jobs table (job_db)
-- Service: job
-- Up migration
-- Task: T-030 (DATABASE.md §3.7)
--
-- Job lifecycle table owned by job_service (database per service, ADR 004).
-- status follows the saga-aware state machine (DATABASE.md §4):
--   CREATED → UPLOAD_PENDING → UPLOADED → DEBITING → QUEUED → PROCESSING → SUCCEEDED
--   with FAILED reachable from DEBITING/QUEUED and CANCELLED/EXPIRED before DEBITING.
-- source_object_key is UNIQUE (one raw-upload object per job).
-- result_object_key nullable (set when processing completes).
-- index (user_id, created_at DESC) serves job-history queries per user.

CREATE TABLE jobs (
    id UUID NOT NULL,
    user_id UUID NOT NULL,
    operation_code VARCHAR(50) NOT NULL,
    status VARCHAR(30) NOT NULL,
    source_object_key VARCHAR(500) NOT NULL,
    result_object_key VARCHAR(500),
    input_size_bytes BIGINT NOT NULL DEFAULT 0,
    credits_charged BIGINT NOT NULL DEFAULT 0,
    failure_code VARCHAR(100),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    completed_at TIMESTAMPTZ,

    PRIMARY KEY (id),
    CONSTRAINT jobs_status_check CHECK (status IN (
        'CREATED', 'UPLOAD_PENDING', 'UPLOADED', 'DEBITING', 'QUEUED',
        'PROCESSING', 'SUCCEEDED', 'FAILED', 'CANCELLED', 'EXPIRED'
    ))
);

CREATE UNIQUE INDEX uq_jobs_source_object_key ON jobs (source_object_key);
CREATE INDEX idx_jobs_user_id_created_at ON jobs (user_id, created_at DESC);

COMMENT ON TABLE jobs IS 'Job lifecycle records owned by the job service (saga-aware state machine)';
COMMENT ON COLUMN jobs.id IS 'Job primary key (UUID, generated in application)';
COMMENT ON COLUMN jobs.user_id IS 'Logical reference to identity_db users.id (no cross-DB FK)';
COMMENT ON COLUMN jobs.operation_code IS 'Tariff operation code (e.g. IMG_TO_WEBP, PDF_COMPRESS)';
COMMENT ON COLUMN jobs.status IS 'Job status per DATABASE.md §4 state machine';
COMMENT ON COLUMN jobs.source_object_key IS 'UNIQUE MinIO raw-uploads object key';
COMMENT ON COLUMN jobs.result_object_key IS 'Nullable MinIO processed-files object key';
COMMENT ON COLUMN jobs.input_size_bytes IS 'Size of the uploaded input in bytes';
COMMENT ON COLUMN jobs.credits_charged IS 'Credits charged at confirm time';
COMMENT ON COLUMN jobs.failure_code IS 'Nullable coarse failure code (no sensitive detail)';
COMMENT ON COLUMN jobs.created_at IS 'Job creation timestamp';
COMMENT ON COLUMN jobs.updated_at IS 'Last status-update timestamp';
COMMENT ON COLUMN jobs.completed_at IS 'Terminal-state timestamp (nullable)';
COMMENT ON INDEX uq_jobs_source_object_key IS 'Ensures one job per raw-upload object';
COMMENT ON INDEX idx_jobs_user_id_created_at IS 'Serves per-user job history ordered by created_at DESC';
