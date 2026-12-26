//! identity use cases. Traits define the contract; structs implement it.
//! No HTTP types here.

use crate::application::ports::{
    Clock, EventPublisher, PasswordHasher, RefreshTokenRepository, TokenIssuer, UserRepository,
};
use crate::domain::{DomainError, RefreshToken, User, UserRegistered};
use chrono::{Duration, Utc};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use uuid::Uuid;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Use-case traits (object-safe for Axum state)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

pub trait RegisterUserUseCase: Send + Sync {
    fn execute(
        &self,
        input: RegisterInput,
    ) -> Pin<Box<dyn Future<Output = Result<RegisterOutput, DomainError>> + Send + '_>>;
}

pub trait LoginUserUseCase: Send + Sync {
    fn execute(
        &self,
        input: LoginInput,
    ) -> Pin<Box<dyn Future<Output = Result<LoginOutput, DomainError>> + Send + '_>>;
}

pub trait RefreshTokensUseCase: Send + Sync {
    fn execute(
        &self,
        input: RefreshInput,
    ) -> Pin<Box<dyn Future<Output = Result<RefreshOutput, DomainError>> + Send + '_>>;
}

pub trait LogoutUseCase: Send + Sync {
    fn execute(
        &self,
        input: LogoutInput,
    ) -> Pin<Box<dyn Future<Output = Result<(), DomainError>> + Send + '_>>;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Input / output DTOs
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

pub struct RegisterInput {
    pub email: String,
    pub password: String,
    pub platform: String,
}

pub struct RegisterOutput {
    pub user_id: Uuid,
    pub access_token: String,
    pub refresh_token: String,
}

pub struct LoginInput {
    pub email: String,
    pub password: String,
    pub platform: String,
}

pub struct LoginOutput {
    pub user_id: Uuid,
    pub access_token: String,
    pub refresh_token: String,
}

pub struct RefreshInput {
    pub refresh_token: String,
    pub platform: String,
}

pub struct RefreshOutput {
    pub access_token: String,
    pub refresh_token: String,
}

pub struct LogoutInput {
    pub refresh_token: String,
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Implementations
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

pub struct RegisterUser {
    pub users: Arc<dyn UserRepository + Send + Sync>,
    pub tokens: Arc<dyn RefreshTokenRepository + Send + Sync>,
    pub hasher: Arc<dyn PasswordHasher + Send + Sync>,
    pub issuer: Arc<dyn TokenIssuer + Send + Sync>,
    pub events: Arc<dyn EventPublisher + Send + Sync>,
    pub clock: Arc<dyn Clock + Send + Sync>,
}

impl RegisterUserUseCase for RegisterUser {
    fn execute(
        &self,
        input: RegisterInput,
    ) -> Pin<Box<dyn Future<Output = Result<RegisterOutput, DomainError>> + Send + '_>> {
        let users = Arc::clone(&self.users);
        let tokens = Arc::clone(&self.tokens);
        let hasher = Arc::clone(&self.hasher);
        let issuer = Arc::clone(&self.issuer);
        let events = Arc::clone(&self.events);
        let clock = Arc::clone(&self.clock);
        let email = input.email.clone();
        let platform = input.platform.clone();

        Box::pin(async move {
            if users.find_by_email(&email).await?.is_some() {
                return Err(DomainError::UserAlreadyExists(email));
            }

            let password_hash = hasher.hash(&input.password).await?;

            let user_id = Uuid::new_v4();
            let now = clock.now().await;
            let user = User::new(
                user_id,
                email.clone(),
                password_hash,
                "user".to_string(),
                now,
            )?;
            users.save(&user).await?;

            let (access_token, refresh_token_raw, refresh_token_hash) =
                Self::issue_pair(&issuer, &hasher, &user, &platform, now).await?;

            let token_id = Uuid::new_v4();
            let expires_at = now + Duration::days(7);
            let rt = RefreshToken {
                id: token_id,
                user_id,
                token_hash: refresh_token_hash,
                platform,
                revoked: false,
                expires_at,
                used_at: None,
            };
            tokens.save(&rt).await?;

            events
                .publish(UserRegistered {
                    user_id,
                    email,
                    occurred_at: now,
                })
                .await?;

            Ok(RegisterOutput {
                user_id,
                access_token,
                refresh_token: refresh_token_raw,
            })
        })
    }
}

impl RegisterUser {
    async fn issue_pair(
        issuer: &Arc<dyn TokenIssuer + Send + Sync>,
        hasher: &Arc<dyn PasswordHasher + Send + Sync>,
        user: &User,
        _platform: &str,
        _now: chrono::DateTime<Utc>,
    ) -> Result<(String, String, String), DomainError> {
        let access_token = issuer
            .issue_access_token(user.id, &user.email, &user.role)
            .await?;
        let refresh_token_raw = issuer.issue_refresh_token().await?;
        let refresh_token_hash = hasher.hash(&refresh_token_raw).await?;
        Ok((access_token, refresh_token_raw, refresh_token_hash))
    }
}

pub struct LoginUser {
    pub users: Arc<dyn UserRepository + Send + Sync>,
    pub tokens: Arc<dyn RefreshTokenRepository + Send + Sync>,
    pub hasher: Arc<dyn PasswordHasher + Send + Sync>,
    pub issuer: Arc<dyn TokenIssuer + Send + Sync>,
    pub events: Arc<dyn EventPublisher + Send + Sync>,
    pub clock: Arc<dyn Clock + Send + Sync>,
}

impl LoginUserUseCase for LoginUser {
    fn execute(
        &self,
        input: LoginInput,
    ) -> Pin<Box<dyn Future<Output = Result<LoginOutput, DomainError>> + Send + '_>> {
        let users = Arc::clone(&self.users);
        let tokens = Arc::clone(&self.tokens);
        let hasher = Arc::clone(&self.hasher);
        let issuer = Arc::clone(&self.issuer);
        let clock = Arc::clone(&self.clock);
        let email = input.email.clone();
        let platform = input.platform.clone();
        let password = input.password.clone();

        Box::pin(async move {
            let user = users
                .find_by_email(&email)
                .await?
                .ok_or(DomainError::InvalidCredentials)?;

            let valid = hasher.verify(&password, &user.password_hash).await?;
            if !valid {
                return Err(DomainError::InvalidCredentials);
            }

            tokens.revoke_all_for_user(user.id).await?;

            let now = clock.now().await;
            let (access_token, refresh_token_raw, refresh_token_hash) =
                Self::issue_pair(&issuer, &hasher, &user, &platform, now).await?;

            let token_id = Uuid::new_v4();
            let expires_at = now + Duration::days(7);
            let rt = RefreshToken {
                id: token_id,
                user_id: user.id,
                token_hash: refresh_token_hash,
                platform,
                revoked: false,
                expires_at,
                used_at: None,
            };
            tokens.save(&rt).await?;

            Ok(LoginOutput {
                user_id: user.id,
                access_token,
                refresh_token: refresh_token_raw,
            })
        })
    }
}

impl LoginUser {
    async fn issue_pair(
        issuer: &Arc<dyn TokenIssuer + Send + Sync>,
        hasher: &Arc<dyn PasswordHasher + Send + Sync>,
        user: &User,
        _platform: &str,
        _now: chrono::DateTime<Utc>,
    ) -> Result<(String, String, String), DomainError> {
        let access_token = issuer
            .issue_access_token(user.id, &user.email, &user.role)
            .await?;
        let refresh_token_raw = issuer.issue_refresh_token().await?;
        let refresh_token_hash = hasher.hash(&refresh_token_raw).await?;
        Ok((access_token, refresh_token_raw, refresh_token_hash))
    }
}

pub struct RefreshTokens {
    pub users: Arc<dyn UserRepository + Send + Sync>,
    pub tokens: Arc<dyn RefreshTokenRepository + Send + Sync>,
    pub hasher: Arc<dyn PasswordHasher + Send + Sync>,
    pub issuer: Arc<dyn TokenIssuer + Send + Sync>,
    pub clock: Arc<dyn Clock + Send + Sync>,
}

impl RefreshTokensUseCase for RefreshTokens {
    fn execute(
        &self,
        input: RefreshInput,
    ) -> Pin<Box<dyn Future<Output = Result<RefreshOutput, DomainError>> + Send + '_>> {
        let users = Arc::clone(&self.users);
        let tokens = Arc::clone(&self.tokens);
        let hasher = Arc::clone(&self.hasher);
        let issuer = Arc::clone(&self.issuer);
        let clock = Arc::clone(&self.clock);
        let refresh_token = input.refresh_token.clone();
        let platform = input.platform.clone();

        Box::pin(async move {
            let now = clock.now().await;

            let token_hash = hasher.hash(&refresh_token).await?;

            let rt = tokens
                .find_by_token_hash(&token_hash)
                .await?
                .ok_or(DomainError::RefreshTokenNotFound)?;

            if rt.used_at.is_some() {
                tokens.revoke_all_for_user(rt.user_id).await?;
                return Err(DomainError::RefreshTokenReuseDetected);
            }

            if !rt.is_valid(now) {
                if rt.revoked {
                    return Err(DomainError::RefreshTokenRevoked);
                }
                return Err(DomainError::RefreshTokenExpired);
            }

            tokens.mark_used(rt.id, now).await?;

            let user = users
                .find_by_id(rt.user_id)
                .await?
                .ok_or(DomainError::UserNotFound)?;

            let (access_token, refresh_token_raw, refresh_token_hash) =
                Self::issue_pair(&issuer, &hasher, &user, &platform, now).await?;

            let token_id = Uuid::new_v4();
            let expires_at = now + Duration::days(7);
            let new_rt = RefreshToken {
                id: token_id,
                user_id: rt.user_id,
                token_hash: refresh_token_hash,
                platform,
                revoked: false,
                expires_at,
                used_at: None,
            };
            tokens.save(&new_rt).await?;

            Ok(RefreshOutput {
                access_token,
                refresh_token: refresh_token_raw,
            })
        })
    }
}

impl RefreshTokens {
    async fn issue_pair(
        issuer: &Arc<dyn TokenIssuer + Send + Sync>,
        hasher: &Arc<dyn PasswordHasher + Send + Sync>,
        user: &User,
        _platform: &str,
        _now: chrono::DateTime<Utc>,
    ) -> Result<(String, String, String), DomainError> {
        let access_token = issuer
            .issue_access_token(user.id, &user.email, &user.role)
            .await?;
        let refresh_token_raw = issuer.issue_refresh_token().await?;
        let refresh_token_hash = hasher.hash(&refresh_token_raw).await?;
        Ok((access_token, refresh_token_raw, refresh_token_hash))
    }
}

pub struct Logout {
    pub tokens: Arc<dyn RefreshTokenRepository + Send + Sync>,
    pub hasher: Arc<dyn PasswordHasher + Send + Sync>,
    pub clock: Arc<dyn Clock + Send + Sync>,
}

impl LogoutUseCase for Logout {
    fn execute(
        &self,
        input: LogoutInput,
    ) -> Pin<Box<dyn Future<Output = Result<(), DomainError>> + Send + '_>> {
        let tokens = Arc::clone(&self.tokens);
        let hasher = Arc::clone(&self.hasher);
        let clock = Arc::clone(&self.clock);
        let refresh_token = input.refresh_token.clone();

        Box::pin(async move {
            let now = clock.now().await;
            let token_hash = hasher.hash(&refresh_token).await?;

            if let Some(rt) = tokens.find_by_token_hash(&token_hash).await? {
                tokens.mark_used(rt.id, now).await?;
                tokens.revoke_all_for_user(rt.user_id).await?;
            }
            Ok(())
        })
    }
}
