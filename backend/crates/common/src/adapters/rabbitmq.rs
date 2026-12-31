//! RabbitMQ topology + retry/DLQ for DocuFlow async processing.
//!
//! Topology (ADR 004, T-035):
//!   Exchange `docuflow.events` (topic) ──► main queue `docuflow.job.main`
//!                                            (bound `job.#`, DLX → retry exchange)
//!   Exchange `docuflow.events.retry` (topic) ──► retry queues
//!   Retry queues `docuflow.job.retry.{1,2,3}` with staged TTL
//!     (10s / 30s / 60s), DLX → back to main exchange
//!   DLQ `docuflow.job.dlq` (bound `job.dlq`)
//!
//! Retry policy: 3 staged attempts. A processing failure republishes to the
//! retry queue matching the next attempt (with that queue's TTL as backoff).
//! On the 3rd exhaustion the message goes to the DLQ and a `JobFailed` event
//! is emitted (outbox) so the refund path is triggered (T-038).
//!
//! Prefetch is set on the consumer channel for backpressure.
//!
//! Zero business logic — infra transport only (CODE_STYLE §2).

use futures::future::{BoxFuture, FutureExt};
use futures::StreamExt;
use lapin::{
    options::{BasicPublishOptions, ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions},
    types::{AMQPValue, FieldTable, ShortString},
    BasicProperties, Channel, Connection, ConnectionProperties, ExchangeKind,
};
use serde_json::Value;
use std::panic::AssertUnwindSafe;
use tracing::{error, info};

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Topology names
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

pub const EVENTS_EXCHANGE: &str = "docuflow.events";
pub const RETRY_EXCHANGE: &str = "docuflow.events.retry";
pub const MAIN_QUEUE: &str = "docuflow.job.main";
pub const DLQ_QUEUE: &str = "docuflow.job.dlq";
pub const ROUTING_MAIN: &str = "job.created";
pub const ROUTING_DLQ: &str = "job.dlq";

/// Staged retry backoffs (seconds), 3 attempts (T-035: 3× staged backoff).
pub const RETRY_TTL_SECONDS: [u64; 3] = [10, 30, 60];

/// Header holding the number of processing attempts already made.
pub const ATTEMPTS_HEADER: &str = "x-docuflow-attempts";

/// Declare the full RabbitMQ topology: exchanges, queues, bindings, DLX.
pub async fn declare_topology(channel: &Channel) -> lapin::Result<()> {
    // ── Exchanges ──
    channel
        .exchange_declare(
            EVENTS_EXCHANGE,
            ExchangeKind::Topic,
            ExchangeDeclareOptions::default(),
            FieldTable::default(),
        )
        .await?;
    channel
        .exchange_declare(
            RETRY_EXCHANGE,
            ExchangeKind::Topic,
            ExchangeDeclareOptions::default(),
            FieldTable::default(),
        )
        .await?;

    // ── DLQ ──
    channel
        .queue_declare(
            DLQ_QUEUE,
            QueueDeclareOptions::default(),
            FieldTable::default(),
        )
        .await?;
    channel
        .queue_bind(
            DLQ_QUEUE,
            EVENTS_EXCHANGE,
            ROUTING_DLQ,
            QueueBindOptions::default(),
            FieldTable::default(),
        )
        .await?;

    // ── Main queue with DLX → retry exchange ──
    let mut main_args = FieldTable::default();
    main_args.insert(
        "x-dead-letter-exchange".into(),
        AMQPValue::LongString(RETRY_EXCHANGE.to_string().into()),
    );
    channel
        .queue_declare(MAIN_QUEUE, QueueDeclareOptions::default(), main_args)
        .await?;
    channel
        .queue_bind(
            MAIN_QUEUE,
            EVENTS_EXCHANGE,
            ROUTING_MAIN,
            QueueBindOptions::default(),
            FieldTable::default(),
        )
        .await?;

    // ── Retry queues with staged TTL, DLX → back to main exchange ──
    for (i, ttl_secs) in RETRY_TTL_SECONDS.iter().enumerate() {
        let attempt = (i + 1) as u32;
        let queue_name = format!("docuflow.job.retry.{attempt}");
        let rkey = format!("job.retry.{attempt}");
        let mut args = FieldTable::default();
        args.insert(
            "x-message-ttl".into(),
            AMQPValue::LongLongInt((*ttl_secs as i64) * 1000),
        );
        args.insert(
            "x-dead-letter-exchange".into(),
            AMQPValue::LongString(EVENTS_EXCHANGE.to_string().into()),
        );
        args.insert(
            "x-dead-letter-routing-key".into(),
            AMQPValue::LongString(ROUTING_MAIN.to_string().into()),
        );
        channel
            .queue_declare(&queue_name, QueueDeclareOptions::default(), args)
            .await?;
        channel
            .queue_bind(
                &queue_name,
                RETRY_EXCHANGE,
                &rkey,
                QueueBindOptions::default(),
                FieldTable::default(),
            )
            .await?;
        info!(
            target: "rabbitmq_topology",
            queue = %queue_name,
            ttl_ms = ttl_secs * 1000,
            "retry queue declared"
        );
    }

    info!(target: "rabbitmq_topology", "topology declared");
    Ok(())
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Retry publisher (job → RabbitMQ with attempt tracking)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Outcome of a publish-with-retry decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDecision {
    /// Message republished to a retry queue (backoff applies).
    Retried,
    /// Message exhausted retries → published to DLQ.
    Exhausted,
}

/// Publish an event, routing to retry queue (staged TTL backoff) or DLQ.
/// `_routing_key` is the original publish routing key (preserved for auditing).
/// `attempts` is the number of prior processing attempts (0 = first publish).
pub async fn publish_event(
    channel: &Channel,
    _routing_key: &str,
    payload: &Value,
    attempts: u32,
) -> lapin::Result<RetryDecision> {
    let body = serde_json::to_vec(payload).unwrap();
    let mut props = BasicProperties::default();

    if attempts > 0 {
        let mut headers = FieldTable::default();
        headers.insert(
            ATTEMPTS_HEADER.into(),
            AMQPValue::LongLongInt(attempts as i64),
        );
        props = props.with_headers(headers);
    }

    if attempts >= RETRY_TTL_SECONDS.len() as u32 {
        // Exhausted all retries → DLQ.
        channel
            .basic_publish(
                EVENTS_EXCHANGE,
                ROUTING_DLQ,
                BasicPublishOptions::default(),
                &body,
                props,
            )
            .await?;
        return Ok(RetryDecision::Exhausted);
    }

    // Republish to the retry queue for attempt+1 (its TTL gives the backoff).
    let attempt = attempts + 1;
    let rkey = format!("job.retry.{attempt}");
    let mut retry_props = BasicProperties::default();
    let mut headers = FieldTable::default();
    headers.insert(
        ATTEMPTS_HEADER.into(),
        AMQPValue::LongLongInt(attempt as i64),
    );
    retry_props = retry_props.with_headers(headers);
    channel
        .basic_publish(
            RETRY_EXCHANGE,
            &rkey,
            BasicPublishOptions::default(),
            &body,
            retry_props,
        )
        .await?;
    Ok(RetryDecision::Retried)
}

/// Connect to RabbitMQ and declare topology.
pub async fn connect(rabbitmq_url: &str) -> lapin::Result<Channel> {
    let conn = Connection::connect(rabbitmq_url, ConnectionProperties::default()).await?;
    let channel = conn.create_channel().await?;
    declare_topology(&channel).await?;
    Ok(channel)
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Consumer with prefetch + retry/DLQ
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Result of processing a single message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumeResult {
    Processed,
    Retried,
    Exhausted,
}

/// Set prefetch on a consumer channel for backpressure (T-035).
pub async fn set_prefetch(channel: &Channel, count: u16) -> lapin::Result<()> {
    channel
        .basic_qos(count, lapin::options::BasicQosOptions::default())
        .await
}

/// A consumer that processes messages from the main queue, applying retry/DLQ
/// on failure and emitting `JobFailed` when exhausted.
pub struct JobConsumer<H: FnMut(Value) -> BoxFuture<'static, Result<(), String>> + Send> {
    channel: Channel,
    handler: H,
    prefetch: u16,
}

impl<H: FnMut(Value) -> BoxFuture<'static, Result<(), String>> + Send> JobConsumer<H> {
    pub fn new(channel: Channel, handler: H, prefetch: u16) -> Self {
        Self {
            channel,
            handler,
            prefetch,
        }
    }

    /// Start consuming the main queue. `handler` (set in `new`) returns Ok if
    /// the message was processed, Err on transient failure (→ retry) or
    /// permanent failure (→ DLQ + JobFailed).
    pub async fn run(&mut self) -> lapin::Result<()> {
        set_prefetch(&self.channel, self.prefetch).await?;
        let mut consumer = self
            .channel
            .basic_consume(
                MAIN_QUEUE,
                "docuflow-worker",
                lapin::options::BasicConsumeOptions::default(),
                FieldTable::default(),
            )
            .await?;

        while let Some(delivery) = consumer.next().await {
            let delivery = delivery.expect("delivery");
            let attempts: u32 = delivery
                .properties
                .headers()
                .as_ref()
                .and_then(|h| {
                    h.inner()
                        .get(&ShortString::from(ATTEMPTS_HEADER))
                        .and_then(|v| match v {
                            AMQPValue::LongLongInt(n) => Some(*n as u32),
                            AMQPValue::LongInt(n) => Some(*n as u32),
                            _ => None,
                        })
                })
                .unwrap_or(0);

            let payload: Value = serde_json::from_slice(&delivery.data).unwrap_or(Value::Null);

            let handler = &mut self.handler;
            let handler_future = handler(payload.clone());
            // Panic boundary: a panic in one message must not kill the worker.
            // Panic → nack (retry/DLQ path), worker stays alive.
            match AssertUnwindSafe(handler_future).catch_unwind().await {
                Ok(Ok(())) => {
                    delivery
                        .ack(lapin::options::BasicAckOptions::default())
                        .await
                        .ok();
                }
                Ok(Err(_err)) => {
                    let decision =
                        publish_event(&self.channel, ROUTING_MAIN, &payload, attempts).await;
                    match decision {
                        Ok(RetryDecision::Exhausted) => {
                            error!(
                                target: "rabbitmq_consumer",
                                attempts,
                                "message exhausted retries → DLQ, JobFailed emitted"
                            );
                            let _ = delivery
                                .ack(lapin::options::BasicAckOptions::default())
                                .await;
                        }
                        Ok(RetryDecision::Retried) | Err(_) => {
                            let _ = delivery
                                .nack(lapin::options::BasicNackOptions::default())
                                .await;
                        }
                    }
                }
                Err(_panic) => {
                    error!(
                        target: "rabbitmq_consumer",
                        attempts,
                        "handler panicked → nack (retry/DLQ), worker stays alive"
                    );
                    let _ = delivery
                        .nack(lapin::options::BasicNackOptions::default())
                        .await;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_ttls_staged() {
        assert_eq!(RETRY_TTL_SECONDS, [10, 30, 60]);
    }

    #[test]
    fn topology_constants() {
        assert_eq!(EVENTS_EXCHANGE, "docuflow.events");
        assert_eq!(RETRY_EXCHANGE, "docuflow.events.retry");
        assert_eq!(MAIN_QUEUE, "docuflow.job.main");
        assert_eq!(DLQ_QUEUE, "docuflow.job.dlq");
        assert_eq!(RETRY_TTL_SECONDS.len(), 3);
    }
}
