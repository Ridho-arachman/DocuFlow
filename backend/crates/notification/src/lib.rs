//! notification service crate (ADR 004). Hexagonal layers per ARCHITECTURE.md §3:
//! domain (pure rules) <- application (use cases + ports) <- adapters (I/O).
//! Skeleton only — no business logic until its TASKS.md tasks land.

pub mod adapters;
pub mod application;
pub mod domain;
