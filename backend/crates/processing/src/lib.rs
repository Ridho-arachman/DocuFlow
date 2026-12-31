//! processing service crate (ADR 004). Hexagonal layers per ARCHITECTURE.md §3:
//! domain (pure rules) <- application (use cases + ports) <- adapters (I/O).

pub mod adapters;
pub mod application;
pub mod domain;

pub use domain::OperationCode;
