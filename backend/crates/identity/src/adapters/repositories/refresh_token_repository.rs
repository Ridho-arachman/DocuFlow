//! SQLx implementation of RefreshTokenRepository.

use crate::application::ports::RefreshTokenRepository;
use crate::domain::{DomainError, RefreshToken};
use chrono::Utc;
use sqlx::PgPool;
use sqlx::Row;
use std::future::Future;
use std::pin::Pin;
use tracing::{error, instrument};

pub struct SqlxRefreshTokenRepository {
    pool: PgPool,
}

impl SqlxRefreshTokenRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl RefreshTokenRepository for SqlxRefreshTokenRepository {
    fn find_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<RefreshToken>, DomainError>> + Send + '_>> {
        let pool = self.pool.clone();
        let token_hash = token_hash.to_string();
        Box::pin(async move {
            let row = sqlx::query(
                r#"SELECT id, user_id, token_hash, platform, revoked, expires_at, used_at FROM refresh_tokens WHERE token_hash = $1"#,
            )
            .bind(&token_hash)
            .fetch_optional(&pool)
            .await
            .map_err(|e| {
                error!(error = %e, "db query failed");
                DomainError::RefreshTokenNotFound
            })?;

            Ok(row.map(|r| RefreshToken {
                id: r.try_get("id").unwrap(),
                user_id: r.try_get("user_id").unwrap(),
                token_hash: r.try_get("token_hash").unwrap_or_default(),
                platform: r.try_get("platform").unwrap_or_default(),
                revoked: r.try_get("revoked").unwrap_or(false),
                expires_at: r.try_get("expires_at").unwrap(),
                used_at: r.try_get("used_at").ok(),
            }))
        })
    }

    fn save(
        &self,
        token: &RefreshToken,
    ) -> Pin<Box<dyn Future<Output = Result<(), DomainError>> + Send + '_>> {
        let pool = self.pool.clone();
        let token = token.clone();
        Box::pin(async move {
            sqlx::query(
                r#"INSERT INTO refresh_tokens (id, user_id, token_hash, platform, revoked, expires_at, used_at)
                   VALUES ($1, $2, $3, $4, $5, $6, $7)"#,
            )
            .bind(token.id)
            .bind(token.user_id)
            .bind(&token.token_hash)
            .bind(&token.platform)
            .bind(token.revoked)
            .bind(token.expires_at)
            .bind(token.used_at)
            .execute(&pool)
            .await
            .map_err(|e| {
                error!(error = %e, "db insert failed");
                DomainError::RefreshTokenNotFound
            })?;

            Ok(())
        })
    }

    fn revoke_all_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> Pin<Box<dyn Future<Output = Result<(), DomainError>> + Send + '_>> {
        let pool = self.pool.clone();
        Box::pin(async move {
            sqlx::query(
                r#"UPDATE refresh_tokens SET revoked = true WHERE user_id = $1 AND revoked = false"#,
            )
            .bind(user_id)
            .execute(&pool)
            .await
            .map_err(|e| {
                error!(error = %e, "db update failed");
                DomainError::RefreshTokenRevoked
            })?;

            Ok(())
        })
    }

    fn mark_used(
        &self,
        token_id: uuid::Uuid,
        used_at: chrono::DateTime<Utc>,
    ) -> Pin<Box<dyn Future<Output = Result<(), DomainError>> + Send + '_>> {
        let pool = self.pool.clone();
        Box::pin(async move {
            sqlx::query(
                r#"UPDATE refresh_tokens SET used_at = $1 WHERE id = $2"#,
            )
            .bind(used_at)
            .bind(token_id)
            .execute(&pool)
            .await
            .map_err(|e| {
                error!(error = %e, "db update failed");
                DomainError::RefreshTokenRevoked
            })?;

            Ok(())
        })
    }
}
