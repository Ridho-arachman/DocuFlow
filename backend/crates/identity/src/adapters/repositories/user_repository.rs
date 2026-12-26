//! SQLx implementation of UserRepository.

use crate::application::ports::UserRepository;
use crate::domain::{DomainError, User};
use sqlx::PgPool;
use sqlx::Row;
use std::future::Future;
use std::pin::Pin;
use tracing::{error, instrument};

pub struct SqlxUserRepository {
    pool: PgPool,
}

impl SqlxUserRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl UserRepository for SqlxUserRepository {
    fn find_by_email(
        &self,
        email: &str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<User>, DomainError>> + Send + '_>> {
        let pool = self.pool.clone();
        let email = email.to_string();
        Box::pin(async move {
            let row = sqlx::query(
                r#"SELECT id, email, password_hash, role, created_at FROM users WHERE email = $1"#,
            )
            .bind(&email)
            .fetch_optional(&pool)
            .await
            .map_err(|e| {
                error!(error = %e, "db query failed");
                DomainError::UserNotFound
            })?;

            Ok(row.map(|r| User {
                id: r.try_get("id").unwrap(),
                email: r.try_get("email").unwrap_or_default(),
                password_hash: r.try_get("password_hash").unwrap_or_default(),
                role: r.try_get("role").unwrap_or_default(),
                created_at: r.try_get("created_at").unwrap(),
            }))
        })
    }

    fn find_by_id(
        &self,
        id: uuid::Uuid,
    ) -> Pin<Box<dyn Future<Output = Result<Option<User>, DomainError>> + Send + '_>> {
        let pool = self.pool.clone();
        Box::pin(async move {
            let row = sqlx::query(
                r#"SELECT id, email, password_hash, role, created_at FROM users WHERE id = $1"#,
            )
            .bind(id)
            .fetch_optional(&pool)
            .await
            .map_err(|e| {
                error!(error = %e, "db query failed");
                DomainError::UserNotFound
            })?;

            Ok(row.map(|r| User {
                id: r.try_get("id").unwrap(),
                email: r.try_get("email").unwrap_or_default(),
                password_hash: r.try_get("password_hash").unwrap_or_default(),
                role: r.try_get("role").unwrap_or_default(),
                created_at: r.try_get("created_at").unwrap(),
            }))
        })
    }

    fn save(
        &self,
        user: &User,
    ) -> Pin<Box<dyn Future<Output = Result<(), DomainError>> + Send + '_>> {
        let pool = self.pool.clone();
        let user = user.clone();
        Box::pin(async move {
            sqlx::query(
                r#"INSERT INTO users (id, email, password_hash, role, created_at)
                   VALUES ($1, $2, $3, $4, $5)"#,
            )
            .bind(user.id)
            .bind(&user.email)
            .bind(&user.password_hash)
            .bind(&user.role)
            .bind(user.created_at)
            .execute(&pool)
            .await
            .map_err(|e| {
                error!(error = %e, "db insert failed");
                DomainError::UserAlreadyExists(user.email.clone())
            })?;

            Ok(())
        })
    }
}
