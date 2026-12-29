//! wallet service crate (ADR 004). Hexagonal layers per ARCHITECTURE.md §3:
//! domain (pure rules) <- application (use cases + ports) <- adapters (I/O).
//! 
//! T-022: Use cases for top-up, debit, refund with FOR UPDATE locking (ADR 002).

pub mod adapters;
pub mod application;
pub mod domain;
