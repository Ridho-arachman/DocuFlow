-- Migration: create outbox_events table (job_db)
-- Service: job
-- Up migration
-- Task: T-030 (DATABASE.md §3.6)
--
-- Transactional outbox for the job service. One outbox per producing service
-- (job_db), committed in the same transaction as the state change it describes.
-- Poller selects PENDING rows (indexed), publishes to RabbitMQ, then marks PUBLISHED.
-- index (status, created_at) serves the poller's PENDING poll query.

CREATE TABLE outbox_events (
    id UUID NOT NULL,
    aggregate_type VARCHAR(30) NOT NULL,
    aggregate_id UUID NOT NULL,
    event_type VARCHAR(50) NOT NULL,
    payload JSONB NOT NULL,
    status VARCHAR(20) NOT NULL DEFAULT 'PENDING',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),

    PRIMARY KEY (id),
    CONSTRAINT outbox_events_status_check CHECK (status IN ('PENDING', 'PUBLISHED'))
);

CREATE INDEX idx_outbox_events_status ON outbox_events (status);
CREATE INDEX idx_outbox_events_status_created_at ON outbox_events (status, created_at);

COMMENT ON TABLE outbox_events IS 'Transactional outbox events produced by the job service';
COMMENT ON COLUMN outbox_events.id IS 'Outbox row primary key (UUID)';
COMMENT ON COLUMN outbox_events.aggregate_type IS 'Aggregate type (e.g. JOB)';
COMMENT ON COLUMN outbox_events.aggregate_id IS 'Aggregate ID (job_id / user scope)';
COMMENT ON COLUMN outbox_events.event_type IS 'Event type (e.g. JobCreated)';
COMMENT ON COLUMN outbox_events.payload IS 'Event payload (JSONB)';
COMMENT ON COLUMN outbox_events.status IS 'PENDING or PUBLISHED';
COMMENT ON COLUMN outbox_events.created_at IS 'Outbox row creation timestamp';
COMMENT ON INDEX idx_outbox_events_status IS 'Supports PENDING status filter for the poller';
COMMENT ON INDEX idx_outbox_events_status_created_at IS 'Serves poller query: pending events ordered by created_at';
