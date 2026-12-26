//! JWT token issuer adapter (manual HS256, no jsonwebtoken dependency).

use crate::application::ports::TokenIssuer;
use crate::domain::DomainError;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::future::Future;
use std::pin::Pin;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::error;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

pub struct JwtIssuer {
    secret: Vec<u8>,
    access_token_ttl_seconds: i64,
}

impl JwtIssuer {
    pub fn new(secret: &str, access_token_ttl_seconds: i64) -> Self {
        Self {
            secret: secret.as_bytes().to_vec(),
            access_token_ttl_seconds,
        }
    }

    fn now_seconds() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn base64url_encode(input: &[u8]) -> String {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        URL_SAFE_NO_PAD.encode(input)
    }

    fn base64url_decode(input: &str) -> Result<Vec<u8>, base64::DecodeError> {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        URL_SAFE_NO_PAD.decode(input)
    }

    fn sign(secret: &[u8], signing_input: &[u8]) -> String {
        let mut mac = HmacSha256::new_from_slice(secret)
            .expect("HMAC can take key of any size");
        mac.update(signing_input);
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    }
}

impl TokenIssuer for JwtIssuer {
    fn issue_access_token(
        &self,
        user_id: Uuid,
        email: &str,
        role: &str,
    ) -> Pin<Box<dyn Future<Output = Result<String, DomainError>> + Send + '_>> {
        let secret = self.secret.clone();
        let user_id = user_id.to_string();
        let email = email.to_string();
        let role = role.to_string();
        let ttl = self.access_token_ttl_seconds;
        Box::pin(async move {
            let iat = JwtIssuer::now_seconds();
            let exp = iat + ttl;

            let header = r#"{"alg":"HS256","typ":"JWT"}"#;
            let payload = format!(
                r#"{{"sub":"{}","email":"{}","role":"{}","exp":{},"iat":{}}}"#,
                user_id, email, role, exp, iat
            );

            let signing_input = format!(
                "{}.{}",
                Self::base64url_encode(header.as_bytes()),
                Self::base64url_encode(payload.as_bytes())
            );
            let signature = Self::sign(&secret, signing_input.as_bytes());

            Ok(format!("{signing_input}.{signature}"))
        })
    }

    fn issue_refresh_token(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<String, DomainError>> + Send + '_>> {
        Box::pin(async move {
            Ok(uuid::Uuid::new_v4().to_string())
        })
    }

    fn verify_access_token(
        &self,
        token: &str,
    ) -> Pin<Box<dyn Future<Output = Result<Uuid, DomainError>> + Send + '_>> {
        let secret = self.secret.clone();
        let token = token.to_string();
        Box::pin(async move {
            let parts: Vec<&str> = token.split('.').collect();
            if parts.len() != 3 {
                return Err(DomainError::InvalidCredentials);
            }

            let signing_input = format!("{}.{}", parts[0], parts[1]);
            let expected_sig = Self::sign(&secret, signing_input.as_bytes());

            if expected_sig != parts[2] {
                return Err(DomainError::InvalidCredentials);
            }

            let payload_bytes = Self::base64url_decode(parts[1]).map_err(|e| {
                error!(error = %e, "jwt payload base64 decode failed");
                DomainError::InvalidCredentials
            })?;

            let payload: serde_json::Value = serde_json::from_slice(&payload_bytes)
                .map_err(|e| {
                    error!(error = %e, "jwt payload json parse failed");
                    DomainError::InvalidCredentials
                })?;

            let sub = payload["sub"]
                .as_str()
                .ok_or(DomainError::InvalidCredentials)?;
            let user_id = Uuid::parse_str(sub).map_err(|e| {
                error!(error = %e, "jwt sub parse failed");
                DomainError::InvalidCredentials
            })?;

            let exp = payload["exp"].as_i64().unwrap_or(0);
            if Self::now_seconds() >= exp {
                return Err(DomainError::RefreshTokenExpired);
            }

            Ok(user_id)
        })
    }
}
