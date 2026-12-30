//! Wallet domain entities and invariants.
//! Pure business rules: zero I/O, zero framework imports (CODE_STYLE.md §2).

use serde::{Deserialize, Serialize};
use std::str::FromStr;
use thiserror::Error;
use uuid::Uuid;

/// Domain-level errors for wallet operations.
/// These are pure business-rule violations, not I/O or infra failures.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum DomainError {
    #[error("wallet not found for user {0}")]
    WalletNotFound(Uuid),
    #[error("insufficient balance: balance {balance}, required {required}")]
    InsufficientBalance { balance: i64, required: i64 },
    #[error("wallet already exists for user {0}")]
    WalletAlreadyExists(Uuid),
    #[error("invalid amount: {0}")]
    InvalidAmount(i64),
    #[error("ledger entry already exists for reference {0} and type {1}")]
    LedgerEntryExists(String, String),
    #[error("idempotency key already used: {0}")]
    IdempotencyKeyConflict(String),
    #[error("database error: {0}")]
    Database(String),
}

/// Transaction types for wallet ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum TransactionType {
    /// Top-up: positive amount (credits added)
    Topup,
    /// Debit: negative amount (job processing charge)
    Debit,
    /// Refund: positive amount (job failed, refund debit)
    Refund,
}

impl TransactionType {
    /// Convert to database string representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            TransactionType::Topup => "TOPUP",
            TransactionType::Debit => "DEBIT",
            TransactionType::Refund => "REFUND",
        }
    }

    /// Check if this transaction type increases balance (positive amount).
    pub fn is_credit(&self) -> bool {
        matches!(self, TransactionType::Topup | TransactionType::Refund)
    }

    /// Check if this transaction type decreases balance (negative amount).
    pub fn is_debit(&self) -> bool {
        matches!(self, TransactionType::Debit)
    }
}

impl FromStr for TransactionType {
    type Err = ();

    /// Parse from database string representation.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "TOPUP" => Ok(TransactionType::Topup),
            "DEBIT" => Ok(TransactionType::Debit),
            "REFUND" => Ok(TransactionType::Refund),
            _ => Err(()),
        }
    }
}

/// Wallet aggregate root. Encapsulates wallet invariants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wallet {
    pub user_id: Uuid,
    pub balance: i64,
    pub version: i32,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl Wallet {
    /// Create a new wallet with zero balance.
    pub fn new(user_id: Uuid, created_at: chrono::DateTime<chrono::Utc>) -> Self {
        Self {
            user_id,
            balance: 0,
            version: 1,
            updated_at: created_at,
        }
    }

    /// Check if wallet has sufficient balance for a debit.
    /// Returns Ok(()) if balance >= amount, Err otherwise.
    pub fn check_balance(&self, amount: i64) -> Result<(), DomainError> {
        if self.balance < amount {
            Err(DomainError::InsufficientBalance {
                balance: self.balance,
                required: amount,
            })
        } else {
            Ok(())
        }
    }

    /// Apply a top-up (credit) to the wallet.
    /// Returns new balance after credit.
    pub fn apply_topup(&mut self, amount: i64) -> Result<(), DomainError> {
        if amount <= 0 {
            return Err(DomainError::InvalidAmount(amount));
        }
        self.balance += amount;
        self.version += 1;
        Ok(())
    }

    /// Apply a debit (charge) to the wallet.
    /// Checks balance >= 0 invariant before applying.
    /// Returns new balance after debit.
    pub fn apply_debit(&mut self, amount: i64) -> Result<(), DomainError> {
        if amount <= 0 {
            return Err(DomainError::InvalidAmount(amount));
        }
        self.check_balance(amount)?;
        self.balance -= amount;
        self.version += 1;
        Ok(())
    }

    /// Apply a refund (credit back) to the wallet.
    /// Returns new balance after refund.
    pub fn apply_refund(&mut self, amount: i64) -> Result<(), DomainError> {
        if amount <= 0 {
            return Err(DomainError::InvalidAmount(amount));
        }
        self.balance += amount;
        self.version += 1;
        Ok(())
    }
}

/// Ledger entry representing an immutable transaction record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub id: Uuid,
    pub user_id: Uuid,
    pub amount: i64,
    pub transaction_type: TransactionType,
    pub reference_id: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl LedgerEntry {
    /// Create a new ledger entry.
    /// Validates that amount sign matches transaction type:
    /// - TOPUP/REFUND: positive amount
    /// - DEBIT: negative amount
    pub fn new(
        id: Uuid,
        user_id: Uuid,
        amount: i64,
        transaction_type: TransactionType,
        reference_id: String,
        created_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<Self, DomainError> {
        // Validate amount sign matches transaction type
        if transaction_type.is_credit() && amount <= 0 {
            return Err(DomainError::InvalidAmount(amount));
        }
        if transaction_type.is_debit() && amount >= 0 {
            return Err(DomainError::InvalidAmount(amount));
        }

        Ok(Self {
            id,
            user_id,
            amount,
            transaction_type,
            reference_id,
            created_at,
        })
    }

    /// Check if this entry can be debited (for double-spend prevention).
    /// A DEBIT entry for the same reference_id can only exist once.
    pub fn is_debit(&self) -> bool {
        self.transaction_type == TransactionType::Debit
    }

    /// Check if this entry is a refund.
    pub fn is_refund(&self) -> bool {
        self.transaction_type == TransactionType::Refund
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn wallet_new_starts_with_zero_balance() {
        let user_id = Uuid::new_v4();
        let wallet = Wallet::new(user_id, Utc::now());
        assert_eq!(wallet.balance, 0);
        assert_eq!(wallet.version, 1);
    }

    #[test]
    fn wallet_check_balance_insufficient() {
        let mut wallet = Wallet::new(Uuid::new_v4(), Utc::now());
        wallet.balance = 100;

        let result = wallet.check_balance(150);
        assert!(matches!(
            result,
            Err(DomainError::InsufficientBalance {
                balance: 100,
                required: 150
            })
        ));
    }

    #[test]
    fn wallet_check_balance_sufficient() {
        let mut wallet = Wallet::new(Uuid::new_v4(), Utc::now());
        wallet.balance = 100;

        let result = wallet.check_balance(50);
        assert!(result.is_ok());
    }

    #[test]
    fn wallet_apply_topup_increases_balance() {
        let mut wallet = Wallet::new(Uuid::new_v4(), Utc::now());
        wallet.apply_topup(100).unwrap();
        assert_eq!(wallet.balance, 100);
        assert_eq!(wallet.version, 2);
    }

    #[test]
    fn wallet_apply_topup_rejects_zero() {
        let mut wallet = Wallet::new(Uuid::new_v4(), Utc::now());
        let result = wallet.apply_topup(0);
        assert!(matches!(result, Err(DomainError::InvalidAmount(0))));
    }

    #[test]
    fn wallet_apply_topup_rejects_negative() {
        let mut wallet = Wallet::new(Uuid::new_v4(), Utc::now());
        let result = wallet.apply_topup(-50);
        assert!(matches!(result, Err(DomainError::InvalidAmount(-50))));
    }

    #[test]
    fn wallet_apply_debit_decreases_balance() {
        let mut wallet = Wallet::new(Uuid::new_v4(), Utc::now());
        wallet.balance = 100;
        wallet.apply_debit(50).unwrap();
        assert_eq!(wallet.balance, 50);
        assert_eq!(wallet.version, 2);
    }

    #[test]
    fn wallet_apply_debit_rejects_insufficient_balance() {
        let mut wallet = Wallet::new(Uuid::new_v4(), Utc::now());
        wallet.balance = 100;

        let result = wallet.apply_debit(150);
        assert!(matches!(
            result,
            Err(DomainError::InsufficientBalance {
                balance: 100,
                required: 150
            })
        ));
        assert_eq!(wallet.balance, 100); // Unchanged
    }

    #[test]
    fn wallet_apply_refund_increases_balance() {
        let mut wallet = Wallet::new(Uuid::new_v4(), Utc::now());
        wallet.balance = 100;
        wallet.apply_refund(50).unwrap();
        assert_eq!(wallet.balance, 150);
        assert_eq!(wallet.version, 2);
    }

    #[test]
    fn ledger_entry_new_validates_credit_sign() {
        let result = LedgerEntry::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            -100, // Negative for TOPUP is invalid
            TransactionType::Topup,
            "ref-001".to_string(),
            Utc::now(),
        );
        assert!(matches!(result, Err(DomainError::InvalidAmount(-100))));
    }

    #[test]
    fn ledger_entry_new_validates_debit_sign() {
        let result = LedgerEntry::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            100, // Positive for DEBIT is invalid
            TransactionType::Debit,
            "ref-002".to_string(),
            Utc::now(),
        );
        assert!(matches!(result, Err(DomainError::InvalidAmount(100))));
    }

    #[test]
    fn ledger_entry_new_accepts_valid_credit() {
        let result = LedgerEntry::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            100,
            TransactionType::Topup,
            "ref-003".to_string(),
            Utc::now(),
        );
        assert!(result.is_ok());
    }

    #[test]
    fn ledger_entry_new_accepts_valid_debit() {
        let result = LedgerEntry::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            -100,
            TransactionType::Debit,
            "ref-004".to_string(),
            Utc::now(),
        );
        assert!(result.is_ok());
    }
}
