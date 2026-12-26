//! identity use cases and ports (traits). Owns the service-local transaction
//! boundary; no HTTP/queue types in signatures (CODE_STYLE.md §2).

use crate::domain::{DomainError, RefreshToken, User, UserRegistered};
use chrono::Utc;
use std::future::Future;
use std::pin::Pin;

/// Port: persist and query users.
pub trait UserRepository: Send + Sync {
    fn find_by_email(
        &self,
        email: &str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<User>, DomainError>> + Send + '_>>;
    fn find_by_id(
        &self,
        id: uuid::Uuid,
    ) -> Pin<Box<dyn Future<Output = Result<Option<User>, DomainError>> + Send + '_>>;
    fn save(
        &self,
        user: &User,
    ) -> Pin<Box<dyn Future<Output = Result<(), DomainError>> + Send + '_>>;
}

/// Port: persist and query refresh tokens.
pub trait RefreshTokenRepository: Send + Sync {
    fn find_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<RefreshToken>, DomainError>> + Send + '_>>;
    fn save(
        &self,
        token: &RefreshToken,
    ) -> Pin<Box<dyn Future<Output = Result<(), DomainError>> + Send + '_>>;
    fn revoke_all_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> Pin<Box<dyn Future<Output = Result<(), DomainError>> + Send + '_>>;
    fn mark_used(
        &self,
        token_id: uuid::Uuid,
        used_at: chrono::DateTime<Utc>,
    ) -> Pin<Box<dyn Future<Output = Result<(), DomainError>> + Send + '_>>;
}

/// Port: hash and verify passwords (Argon2id).
pub trait PasswordHasher: Send + Sync {
    fn hash(
        &self,
        password: &str,
    ) -> Pin<Box<dyn Future<Output = Result<String, DomainError>> + Send + '_>>;
    fn verify(
        &self,
        password: &str,
        hash: &str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, DomainError>> + Send + '_>>;
}

/// Port: issue and verify JWT access tokens.
pub trait TokenIssuer: Send + Sync {
    fn issue_access_token(
        &self,
        user_id: uuid::Uuid,
        email: &str,
        role: &str,
    ) -> Pin<Box<dyn Future<Output = Result<String, DomainError>> + Send + '_>>;
    fn issue_refresh_token(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<String, DomainError>> + Send + '_>>;
    /// Verify access token and return user_id if valid.
    fn verify_access_token(
        &self,
        token: &str,
    ) -> Pin<Box<dyn Future<Output = Result<uuid::Uuid, DomainError>> + Send + '_>>;
}

/// Port: publish domain events (outbox/AMQP).
pub trait EventPublisher: Send + Sync {
    fn publish(
        &self,
        event: UserRegistered,
    ) -> Pin<Box<dyn Future<Output = Result<(), DomainError>> + Send + '_>>;
}

/// Port: current time (injectable for testing).
pub trait Clock: Send + Sync {
    fn now(&self) -> Pin<Box<dyn Future<Output = chrono::DateTime<Utc>> + Send + '_>>;
}

/// System clock: returns actual UTC now.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Pin<Box<dyn Future<Output = chrono::DateTime<Utc>> + Send + '_>> {
        Box::pin(async move { Utc::now() })
    }
}

/// Event publisher stub: no-op until AMQP outbox is wired (T-013 uses it for
/// UserRegistered; T-030+ will connect it to RabbitMQ).
pub struct EventPublisherStub;

impl EventPublisher for EventPublisherStub {
    fn publish(
        &self,
        _event: UserRegistered,
    ) -> Pin<Box<dyn Future<Output = Result<(), DomainError>> + Send + '_>> {
        Box::pin(async move {
            tracing::info!(event = "UserRegistered", "event published (stub)");
            Ok(())
        })
    }
}
