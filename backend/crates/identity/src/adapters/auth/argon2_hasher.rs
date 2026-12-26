//! Argon2id password hashing adapter.

use crate::application::ports::PasswordHasher as AppPasswordHasher;
use crate::domain::DomainError;
use argon2::password_hash::{PasswordHasher as Argon2PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use std::future::Future;
use std::pin::Pin;

pub struct Argon2idHasher;

impl Argon2idHasher {
    pub fn new() -> Self {
        Self
    }
}

impl Default for Argon2idHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl AppPasswordHasher for Argon2idHasher {
    fn hash(
        &self,
        password: &str,
    ) -> Pin<Box<dyn Future<Output = Result<String, DomainError>> + Send + '_>> {
        let password = password.to_string();
        Box::pin(async move {
            let salt = SaltString::generate(&mut argon2::password_hash::rand_core::OsRng);
            let argon2 = Argon2::default();
            let hash = Argon2PasswordHasher::hash_password(&argon2, password.as_bytes(), &salt)
                .map_err(|e| {
                    tracing::error!(error = %e, "argon2 hash failed");
                    DomainError::InvalidCredentials
                })?
                .to_string();
            Ok(hash)
        })
    }

    fn verify(
        &self,
        password: &str,
        hash: &str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, DomainError>> + Send + '_>> {
        let password = password.to_string();
        let hash = hash.to_string();
        Box::pin(async move {
            let parsed_hash = argon2::password_hash::PasswordHash::new(&hash).map_err(|e| {
                tracing::error!(error = %e, "argon2 parse hash failed");
                DomainError::InvalidCredentials
            })?;
            let argon2 = Argon2::default();
            Ok(
                PasswordVerifier::verify_password(&argon2, password.as_bytes(), &parsed_hash)
                    .is_ok(),
            )
        })
    }
}
