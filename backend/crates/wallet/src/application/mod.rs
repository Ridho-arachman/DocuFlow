//! wallet use cases and ports (traits). Owns the service-local transaction
//! boundary; no HTTP/queue types in signatures (CODE_STYLE.md §2).

pub mod ports;
pub mod use_cases;

pub use ports::{
    CachedResponse, Clock, IdempotencyRepository, LedgerRepository, SystemClock, WalletRepository,
};
pub use use_cases::{
    Debit, DebitInput, DebitOutput, DebitUseCase, Refund, RefundInput, RefundOutput, RefundUseCase,
    Topup, TopupInput, TopupOutput, TopupUseCase,
};
