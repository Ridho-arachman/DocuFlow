//! Pure domain rules for wallet: entities, invariants, domain events.
//! Zero I/O, zero framework imports (CODE_STYLE.md §2).

pub mod tariff;
pub mod wallet;

pub use tariff::Tariff;
pub use wallet::{DomainError, LedgerEntry, TransactionType, Wallet};
