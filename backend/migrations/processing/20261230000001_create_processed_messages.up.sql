-- Migration: create processed_messages table (processing_db)
-- Service: processing
-- Up migration
-- Task: T-030 (DATABASE.md §3.8)
--
-- Consumer idempotency for the processing worker. Primary key (consumer_name,
-- message_id). Insert happens in the same transaction as the job-effect it
-- guards; conflict => skip effect (at-most-once message processing).
-- Other services keep an equivalent table for their own consumers
-- (e.g. notification_db).

CREATE TABLE processed_messages (
    consumer_name VARCHAR(100) NOT NULL,
    message_id UUID NOT NULL,
    processed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),

    PRIMARY KEY (consumer_name, message_id)
);

COMMENT ON TABLE processed_messages IS 'Consumer idempotency records for the processing worker';
COMMENT ON COLUMN processed_messages.consumer_name IS 'Consumer name (PK part 1)';
COMMENT ON COLUMN processed_messages.message_id IS 'Message id (PK part 2)';
COMMENT ON COLUMN processed_messages.processed_at IS 'Timestamp when the message was processed';
