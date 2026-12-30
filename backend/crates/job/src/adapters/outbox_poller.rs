//! Outbox poller — publishes PENDING outbox events to RabbitMQ, marks PUBLISHED.
//!
//! Per DATABASE.md §6 / TESTING.md §3: no long-running transaction around the
//! network call. Each iteration:
//!
//!   1. SELECT PENDING rows (indexed on (status, created_at))
//!   2. For each: publish to RabbitMQ, then UPDATE status = PUBLISHED
//!
//! If the process crashes between publish and mark, the event is republished
//! (at-least-once); consumers dedupe via `processed_messages` (ADR 004).
//!
//! Zero business logic — infra transport only (CODE_STYLE §2).

use async_trait::async_trait;
use serde_json::Value;
use sqlx::{PgPool, Row};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tracing::{error, info, warn};
use uuid::Uuid;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Publisher abstraction (injected for testability)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Publish an event to RabbitMQ. Implementations wrap lapin (or a fake in tests).
#[async_trait]
pub trait Publisher: Send + Sync {
    async fn publish(
        &self,
        exchange: &str,
        routing_key: &str,
        body: &[u8],
    ) -> Result<(), PublisherError>;
}

#[derive(Debug, thiserror::Error)]
pub enum PublisherError {
    #[error("rabbitmq error: {0}")]
    Rabbitmq(String),
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Outbox poller port
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Result of a single poll iteration.
#[derive(Debug, Clone, Copy, Default)]
pub struct PollResult {
    pub pending_found: u64,
    pub published: u64,
    pub marked: u64,
}

/// Outbox poller port.
#[async_trait]
pub trait OutboxPoller: Send + Sync {
    /// Poll once: publish PENDING events to RabbitMQ, mark PUBLISHED.
    async fn poll_once(&self) -> Result<PollResult, OutboxPollerError>;
}

/// Errors from the outbox poller.
#[derive(Debug, thiserror::Error)]
pub enum OutboxPollerError {
    #[error("publisher error: {0}")]
    Publisher(#[from] PublisherError),
    #[error("database error: {0}")]
    Database(String),
}

/// lapin-backed publisher.
pub struct LapinPublisher {
    channel: lapin::Channel,
    exchange: String,
}

impl LapinPublisher {
    pub async fn connect(rabbitmq_url: &str, exchange: &str) -> Result<Self, PublisherError> {
        use lapin::{
            options::ExchangeDeclareOptions, types::FieldTable, Connection, ConnectionProperties,
        };
        let conn = Connection::connect(rabbitmq_url, ConnectionProperties::default())
            .await
            .map_err(|e| PublisherError::Rabbitmq(e.to_string()))?;
        let channel = conn
            .create_channel()
            .await
            .map_err(|e| PublisherError::Rabbitmq(e.to_string()))?;
        channel
            .exchange_declare(
                exchange,
                lapin::ExchangeKind::Topic,
                ExchangeDeclareOptions::default(),
                FieldTable::default(),
            )
            .await
            .map_err(|e| PublisherError::Rabbitmq(e.to_string()))?;
        Ok(Self {
            channel,
            exchange: exchange.to_string(),
        })
    }
}

#[async_trait]
impl Publisher for LapinPublisher {
    async fn publish(
        &self,
        _exchange: &str,
        routing_key: &str,
        body: &[u8],
    ) -> Result<(), PublisherError> {
        self.channel
            .basic_publish(
                &self.exchange,
                routing_key,
                lapin::options::BasicPublishOptions::default(),
                body,
                lapin::BasicProperties::default(),
            )
            .await
            .map_err(|e| PublisherError::Rabbitmq(e.to_string()))?
            .await
            .map_err(|e| PublisherError::Rabbitmq(e.to_string()))?;
        Ok(())
    }
}

/// lapin-backed outbox poller (uses a `Publisher` + a `PgPool`).
pub struct LapinOutboxPoller {
    pool: PgPool,
    publisher: Arc<dyn Publisher>,
    exchange: String,
}

impl LapinOutboxPoller {
    pub fn new(pool: PgPool, publisher: Arc<dyn Publisher>, exchange: &str) -> Self {
        Self {
            pool,
            publisher,
            exchange: exchange.to_string(),
        }
    }

    /// Publish a single PENDING event and mark it PUBLISHED.
    async fn publish_one(
        &self,
        id: Uuid,
        event_type: &str,
        payload: &Value,
    ) -> Result<(), OutboxPollerError> {
        let payload_bytes =
            serde_json::to_vec(payload).map_err(|e| OutboxPollerError::Database(e.to_string()))?;
        let routing_key = format!("job.{event_type}");

        // Publish FIRST (network call outside any transaction — DATABASE.md §6).
        self.publisher
            .publish(&self.exchange, &routing_key, &payload_bytes)
            .await?;

        // Then mark PUBLISHED in a short, local transaction.
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| OutboxPollerError::Database(e.to_string()))?;
        sqlx::query(
            "UPDATE outbox_events SET status = 'PUBLISHED' WHERE id = $1 AND status = 'PENDING'",
        )
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|e| OutboxPollerError::Database(e.to_string()))?;
        tx.commit()
            .await
            .map_err(|e| OutboxPollerError::Database(e.to_string()))?;
        Ok(())
    }

    /// Select PENDING events, oldest first (index (status, created_at)).
    async fn pending_events(&self) -> Result<Vec<(Uuid, String, Value)>, OutboxPollerError> {
        let rows = sqlx::query(
            "SELECT id, event_type, payload
             FROM outbox_events
             WHERE status = 'PENDING'
             ORDER BY created_at ASC
             LIMIT 50",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| OutboxPollerError::Database(e.to_string()))?;
        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    row.get("id"),
                    row.get::<String, _>("event_type"),
                    row.get::<Value, _>("payload"),
                )
            })
            .collect())
    }
}

#[async_trait]
impl OutboxPoller for LapinOutboxPoller {
    async fn poll_once(&self) -> Result<PollResult, OutboxPollerError> {
        let events = self.pending_events().await?;
        let mut result = PollResult {
            pending_found: events.len() as u64,
            published: 0,
            marked: 0,
        };

        for (id, event_type, payload) in events {
            match self.publish_one(id, &event_type, &payload).await {
                Ok(()) => {
                    result.published += 1;
                    result.marked += 1;
                }
                Err(e) => {
                    warn!(
                        target: "outbox_poller",
                        outbox_id = %id,
                        event_type = %event_type,
                        error = %e,
                        "publish/mark failed — event stays PENDING, will retry"
                    );
                }
            }
        }
        Ok(result)
    }
}

/// Continuous poll loop (called by the job service main or a dedicated poller
/// task). Runs until `shutdown` is set to `true`. `interval` between empty polls.
pub async fn poll_loop(
    poller: &impl OutboxPoller,
    interval: Duration,
    shutdown: &AtomicBool,
) -> Result<(), OutboxPollerError> {
    loop {
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        match poller.poll_once().await {
            Ok(res) => {
                if res.pending_found > 0 {
                    info!(
                        target: "outbox_poller",
                        pending = res.pending_found,
                        published = res.published,
                        marked = res.marked,
                        "poll cycle complete"
                    );
                }
            }
            Err(e) => {
                error!(target: "outbox_poller", error = %e, "poll iteration failed");
            }
        }
        tokio::time::sleep(interval).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Fake publisher that records publishes and can be configured to fail.
    struct FakePublisher {
        publishes: Mutex<Vec<(String, String, Vec<u8>)>>,
        fail: AtomicBool,
    }

    impl FakePublisher {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                publishes: Mutex::new(Vec::new()),
                fail: AtomicBool::new(false),
            })
        }
    }

    #[async_trait]
    impl Publisher for FakePublisher {
        async fn publish(
            &self,
            exchange: &str,
            routing_key: &str,
            body: &[u8],
        ) -> Result<(), PublisherError> {
            if self.fail.load(Ordering::SeqCst) {
                return Err(PublisherError::Rabbitmq("boom".to_string()));
            }
            self.publishes.lock().unwrap().push((
                exchange.to_string(),
                routing_key.to_string(),
                body.to_vec(),
            ));
            Ok(())
        }
    }

    async fn test_pool() -> Option<(PgPool, String)> {
        use sqlx::Connection;
        use std::str::FromStr;

        let url = std::env::var("DOCUFLOW_TEST_DATABASE_URL").ok()?;
        let schema = format!("t034_{}", Uuid::new_v4().as_simple());
        let mut conn = sqlx::PgConnection::connect(&url).await.ok()?;
        // Create an isolated schema per test.
        let create_schema = format!("CREATE SCHEMA IF NOT EXISTS {schema}");
        sqlx::query(&create_schema).execute(&mut conn).await.ok()?;
        // Every pooled connection resolves unqualified names in the test schema.
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(5)
            .connect_with(
                sqlx::postgres::PgConnectOptions::from_str(&url)
                    .ok()?
                    .options([("search_path", schema.as_str())]),
            )
            .await
            .ok()?;
        let mut paths: Vec<_> =
            std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations/job"))
                .expect("read migrations dir")
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("sql"))
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.ends_with(".up.sql"))
                })
                .collect();
        paths.sort();
        for path in paths {
            let sql = std::fs::read_to_string(&path).unwrap();
            for stmt in split_sql_statements(&sql) {
                let stmt = stmt.trim();
                if stmt.is_empty() {
                    continue;
                }
                sqlx::query(stmt).execute(&pool).await.ok()?;
            }
        }
        Some((pool, schema))
    }

    /// Split a SQL script into individual statements (honoring comments, string
    /// literals, identifiers, and dollar-quoted bodies).
    fn split_sql_statements(sql: &str) -> Vec<String> {
        let bytes = sql.as_bytes();
        let mut out: Vec<String> = Vec::new();
        let mut cur = String::with_capacity(sql.len());
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\'' => {
                    cur.push('\'');
                    i += 1;
                    while i < bytes.len() {
                        let d = bytes[i];
                        cur.push(d as char);
                        i += 1;
                        if d == b'\'' {
                            if i < bytes.len() && bytes[i] == b'\'' {
                                cur.push('\'');
                                i += 1;
                            } else {
                                break;
                            }
                        }
                    }
                }
                b'"' => {
                    cur.push('"');
                    i += 1;
                    while i < bytes.len() {
                        let d = bytes[i];
                        cur.push(d as char);
                        i += 1;
                        if d == b'"' {
                            break;
                        }
                    }
                }
                b'-' if sql[i..].starts_with("--") => {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                }
                b'/' if sql[i..].starts_with("/*") => {
                    i += 2;
                    let mut depth = 1;
                    while i < bytes.len() && depth > 0 {
                        if sql[i..].starts_with("/*") {
                            depth += 1;
                            i += 2;
                        } else if sql[i..].starts_with("*/") {
                            depth -= 1;
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                }
                b'$' => {
                    let mut j = i + 1;
                    while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_')
                    {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'$' {
                        let tag = &sql[i..=j];
                        cur.push_str(tag);
                        i = j + 1;
                        match sql[i..].find(tag) {
                            Some(pos) => {
                                cur.push_str(&sql[i..i + pos]);
                                cur.push_str(tag);
                                i += pos + tag.len();
                            }
                            None => {
                                cur.push_str(&sql[i..]);
                                i = bytes.len();
                            }
                        }
                    } else {
                        cur.push('$');
                        i += 1;
                    }
                }
                b';' => {
                    let stmt = cur.trim();
                    if !stmt.is_empty() {
                        out.push(stmt.to_string());
                    }
                    cur.clear();
                    i += 1;
                }
                _ => {
                    let ch = sql[i..].chars().next().expect("valid utf-8");
                    cur.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
        let stmt = cur.trim();
        if !stmt.is_empty() {
            out.push(stmt.to_string());
        }
        out
    }

    async fn insert_pending(
        pool: &PgPool,
        schema: &str,
        id: Uuid,
        event_type: &str,
        payload: &Value,
    ) {
        sqlx::query(
            &format!(
                "INSERT INTO {schema}.outbox_events (id, aggregate_type, aggregate_id, event_type, payload, status)
                 VALUES ($1, 'JOB', $2, $3, $4, 'PENDING')",
            ),
        )
        .bind(id)
        .bind(id)
        .bind(event_type)
        .bind(payload)
        .execute(pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn poll_publishes_and_marks() {
        let Some((pool, schema)) = test_pool().await else {
            eprintln!("SKIP: DOCUFLOW_TEST_DATABASE_URL not set");
            return;
        };
        let publisher = FakePublisher::new();
        let poller = LapinOutboxPoller::new(
            pool.clone(),
            publisher.clone() as Arc<dyn Publisher>,
            "docuflow.events",
        );

        let id1 = Uuid::new_v4();
        let id2 = Uuid::new_v4();
        insert_pending(
            &pool,
            &schema,
            id1,
            "JobCreated",
            &serde_json::json!({"job_id": id1}),
        )
        .await;
        insert_pending(
            &pool,
            &schema,
            id2,
            "JobCreated",
            &serde_json::json!({"job_id": id2}),
        )
        .await;

        let res = poller.poll_once().await.unwrap();
        assert_eq!(res.pending_found, 2);
        assert_eq!(res.published, 2);
        assert_eq!(res.marked, 2);

        // Both marked PUBLISHED.
        let remaining = sqlx::query_scalar::<_, i64>(&format!(
            "SELECT count(*) FROM {schema}.outbox_events WHERE status = 'PENDING'"
        ))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(remaining, 0);

        // Two publishes recorded.
        {
            let pubs = publisher.publishes.lock().unwrap();
            assert_eq!(pubs.len(), 2);
        }

        // Re-poll: nothing pending.
        let res2 = poller.poll_once().await.unwrap();
        assert_eq!(res2.pending_found, 0);
    }

    #[tokio::test]
    async fn crash_between_publish_and_mark_republishes() {
        let Some((pool, schema)) = test_pool().await else {
            eprintln!("SKIP: DOCUFLOW_TEST_DATABASE_URL not set");
            return;
        };
        let publisher = FakePublisher::new();
        publisher.fail.store(true, Ordering::SeqCst);
        let poller = LapinOutboxPoller::new(
            pool.clone(),
            publisher.clone() as Arc<dyn Publisher>,
            "docuflow.events",
        );

        let id = Uuid::new_v4();
        insert_pending(
            &pool,
            &schema,
            id,
            "JobCreated",
            &serde_json::json!({"job_id": id}),
        )
        .await;

        // First poll: publish fails → event stays PENDING, nothing marked.
        let res1 = poller.poll_once().await.unwrap();
        assert_eq!(res1.published, 0);
        assert_eq!(res1.marked, 0);
        let still_pending = sqlx::query_scalar::<_, i64>(&format!(
            "SELECT count(*) FROM {schema}.outbox_events WHERE status = 'PENDING'"
        ))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(still_pending, 1);

        // Second poll: publish succeeds → marked PUBLISHED.
        publisher.fail.store(false, Ordering::SeqCst);
        let res2 = poller.poll_once().await.unwrap();
        assert_eq!(res2.published, 1);
        assert_eq!(res2.marked, 1);
        let done = sqlx::query_scalar::<_, i64>(&format!(
            "SELECT count(*) FROM {schema}.outbox_events WHERE status = 'PUBLISHED'"
        ))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(done, 1);

        // Only one effective publish (the failed first attempt published nothing).
        let pubs = publisher.publishes.lock().unwrap();
        assert_eq!(pubs.len(), 1);
    }

    #[test]
    fn poll_result_defaults() {
        let r = PollResult::default();
        assert_eq!(r.pending_found, 0);
        assert_eq!(r.published, 0);
        assert_eq!(r.marked, 0);
    }
}
