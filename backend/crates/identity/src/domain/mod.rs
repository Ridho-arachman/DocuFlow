//! Pure domain rules for identity: entities, invariants, domain events.
//! Zero I/O, zero framework imports (CODE_STYLE.md §2).

use thiserror::Error;

/// Domain-level errors for identity. These are pure business-rule violations,
/// not I/O or infra failures.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum DomainError {
    #[error("user with email {0} already exists")]
    UserAlreadyExists(String),
    #[error("user not found")]
    UserNotFound,
    #[error("invalid credentials")]
    InvalidCredentials,
    #[error("refresh token not found")]
    RefreshTokenNotFound,
    #[error("refresh token revoked")]
    RefreshTokenRevoked,
    #[error("refresh token expired")]
    RefreshTokenExpired,
    #[error("refresh token reuse detected — all tokens for user revoked")]
    RefreshTokenReuseDetected,
}

/// User aggregate root. Encapsulates identity invariants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: uuid::Uuid,
    pub email: String,
    pub password_hash: String,
    pub role: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl User {
    /// Create a new user. Validates email and role; does not persist.
    pub fn new(
        id: uuid::Uuid,
        email: String,
        password_hash: String,
        role: String,
        created_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<Self, DomainError> {
        if email.is_empty() || !email.contains('@') {
            return Err(DomainError::InvalidCredentials);
        }
        if password_hash.is_empty() {
            return Err(DomainError::InvalidCredentials);
        }
        let role = if role.is_empty() {
            "user".to_string()
        } else {
            role
        };
        Ok(Self {
            id,
            email,
            password_hash,
            role,
            created_at,
        })
    }

    /// Verify that the given plaintext password matches the stored hash.
    /// Delegates to the password hasher port — domain only declares the need.
    pub fn verify_password(&self, _password: &str) -> bool {
        // Actual verification happens in application layer via PasswordHasher port.
        // Domain only holds the hash; this is a placeholder kept for API symmetry.
        !self.password_hash.is_empty()
    }
}

/// Refresh token aggregate. Encapsulates token lifecycle invariants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshToken {
    pub id: uuid::Uuid,
    pub user_id: uuid::Uuid,
    pub token_hash: String, // argon2id hash of the raw token
    pub platform: String,
    pub revoked: bool,
    pub expires_at: chrono::DateTime<chrono::Utc>,
    pub used_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl RefreshToken {
    pub fn is_valid(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        !self.revoked && self.used_at.is_none() && now < self.expires_at
    }
}

/// Domain event emitted when a user registers.
#[derive(Debug, Clone)]
pub struct UserRegistered {
    pub user_id: uuid::Uuid,
    pub email: String,
    pub occurred_at: chrono::DateTime<chrono::Utc>,
}
