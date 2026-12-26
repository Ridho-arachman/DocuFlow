//! identity adapters implementing application ports: SQLx, Argon2id, JWT.
//! Translation only — no business rules (CODE_STYLE.md §2).

pub mod repositories;
pub mod auth;
pub mod http;
