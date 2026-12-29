# ADR 003 — Module Boundaries & Dependency Rules (Microservices)

- **Status:** Accepted
- **Date:** 2026-12-29
- **Decision maker:** Agent engineering (implementasi aturan batas modul yang sudah disetujui di ADR 004)
- **Menggantikan:** —

## Konteks

ADR 004 memutuskan arsitektur **microservices dengan database per service**. Keputusan ini berarti:

1. **Tidak ada shared domain** antar service — setiap service owns business logic-nya sendiri
2. **Data tidak boleh cross-service** via database — hanya via internal API atau events
3. **Hexagonal architecture** tetap berlaku **di dalam setiap service**, bukan antar service

Masalah yang harus dipecahkan:
1. Bagaimana memastikan service tidak membaca/menulis tabel service lain?
2. Bagaimana mencegah import crate service lain?
3. Bagaimana menjaga hexagonal architecture (domain ← application ← adapters) di dalam setiap service?
4. Bagaimana memvalidasi aturan ini di CI?

## Keputusan

### 1. Repository layout: one Cargo workspace, no shared domains

```
backend/
├── Cargo.toml                 # Cargo workspace root
├── crates/
│   ├── common/                # NO business logic: event envelope, correlation ID, config helpers
│   ├── identity/              # per-service: modules domain/, application/, adapters/
│   ├── wallet/
│   ├── job/
│   ├── processing/
│   └── notification/
└── apps/                      # thin binaries: one per service
```

**Aturan keras:**
- `crates/common` hanya berisi **transport-level types** (event envelope, correlation ID, error helpers)
- `crates/<service>` masing-masing punya modul `domain/`, `application/`, `adapters/` **internal**
- **Tidak ada crate yang boleh import crate service lain**

### 2. Dependency direction per service (Hexagonal)

```
apps/<svc> (bin)  →  crates/<svc>  ─┬─ domain      (entities, rules, events — zero I/O, zero framework)
                                    ├─ application (use cases, ports, transaction boundaries)
                                    └─ adapters    (SQLx, RabbitMQ, S3, Redis, HTTP clients)

crates/common ← allowed by all (transport types only)
service crates ← forbidden between services
```

**Aturan keras:**

1. **`domain` modules:** zero infrastructure imports
   - Tidak boleh import: Axum, SQLx, Tokio-net, AMQP, Redis, S3, reqwest
   - Hanya: std, serde, uuid, chrono, type definitions

2. **`application` modules:** ports as traits, owns transaction boundary
   - Bisa import: domain, common, async-trait, thiserror
   - Tidak boleh import: SQLx, Axum, RabbitMQ client (hanya via ports)

3. **`adapters` modules:** implements ports, translation only
   - Boleh import: semua (SQLx, Axum, RabbitMQ, S3, Redis, reqwest)
   - Tidak boleh contain business logic (hanya translation)

4. **Cross-service data access:** NEVER via another service's DB
   - Data comes from that service's **internal API** or **events** only
   - Tidak boleh ada cross-DB FK, tidak boleh ada cross-DB JOIN

### 3. Module structure per service

Contoh: `crates/wallet/`

```
crates/wallet/
├── src/
│   ├── lib.rs
│   ├── domain/
│   │   ├── mod.rs
│   │   ├── wallet.rs           # Wallet entity, balance invariant
│   │   ├── ledger.rs           # LedgerEntry entity, append-only rule
│   │   ├── errors.rs           # Domain errors (InsufficientBalance, etc.)
│   │   └── events.rs           # CreditsDebited, CreditsRefunded, TopupCompleted
│   ├── application/
│   │   ├── mod.rs
│   │   ├── ports.rs            # WalletRepository, LedgerRepository, EventPublisher
│   │   ├── use_cases/
│   │   │   ├── debit.rs        # DebitUseCase (wallet_db transaction)
│   │   │   ├── refund.rs       # RefundUseCase (wallet_db transaction)
│   │   │   └── topup.rs        # TopupUseCase (wallet_db transaction)
│   │   └── mod.rs
│   └── adapters/
│       ├── mod.rs
│       ├── sqlx/
│       │   ├── wallet_repository.rs   # implements WalletRepository
│       │   └── ledger_repository.rs   # implements LedgerRepository
│       ├── rabbitmq/
│       │   └── event_publisher.rs     # implements EventPublisher
│       └── http/
│           └── routes.rs              # Axum handlers (call use cases)
```

**Contoh: domain tidak boleh import SQLx**

```rust
// ❌ WRONG: domain/wallet.rs
use sqlx::PgPool;  // FORBIDDEN

// ✅ CORRECT: domain/wallet.rs
#[derive(Debug, Clone)]
pub struct Wallet {
    pub user_id: Uuid,
    pub balance: i64,
}

impl Wallet {
    pub fn debit(&mut self, amount: i64) -> Result<(), DomainError> {
        if self.balance < amount {
            return Err(DomainError::InsufficientBalance);
        }
        self.balance -= amount;
        Ok(())
    }
}
```

**Contoh: application menggunakan ports**

```rust
// ✅ CORRECT: application/use_cases/debit.rs
use crate::domain::{Wallet, DomainError};
use crate::application::ports::{WalletRepository, LedgerRepository, EventPublisher};
use async_trait::async_trait;

#[derive(Clone)]
pub struct DebitUseCase<R: WalletRepository, L: LedgerRepository, P: EventPublisher> {
    wallet_repo: R,
    ledger_repo: L,
    event_publisher: P,
}

#[async_trait]
impl<R: WalletRepository, L: LedgerRepository, P: EventPublisher> DebitUseCase<R, L, P> {
    pub async fn execute(&self, user_id: Uuid, job_id: Uuid, amount: i64) 
        -> Result<(), DomainError> 
    {
        // Business logic here, NOT in domain or adapters
        let mut wallet = self.wallet_repo.lock(user_id).await?;
        wallet.debit(amount)?;
        self.wallet_repo.update(wallet).await?;
        
        let entry = LedgerEntry::debit(user_id, job_id, amount);
        self.ledger_repo.insert(entry).await?;
        
        Ok(())
    }
}
```

### 4. Shared types: crates/common

`crates/common` hanya berisi **transport-level types**:

```rust
// crates/common/src/lib.rs

pub mod event;
pub mod correlation;
pub mod error;

// event.rs
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub id: Uuid,
    pub event_type: String,
    pub payload: serde_json::Value,
    pub correlation_id: String,
    pub timestamp: DateTime<Utc>,
}

// correlation.rs
pub fn extract_correlation_id(headers: &HeaderMap) -> String {
    // ...
}

// error.rs
#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("database error")]
    Database(#[from] sqlx::Error),
    #[error("broker error")]
    Broker(String),
    // ...
}
```

**Tidak boleh ada business logic di common:**
- ❌ Wallet balance calculation
- ❌ Job state machine
- ✅ Event envelope, correlation ID, error helpers

### 5. Cross-service communication: internal API + events

**Synchronous (internal HTTP):**

```rust
// job service calls wallet service
// crates/job/src/adapters/http/wallet_client.rs

#[derive(Clone)]
pub struct WalletClient {
    base_url: String,
    internal_token: String,
    client: reqwest::Client,
}

impl WalletClient {
    pub async fn debit(&self, user_id: Uuid, job_id: Uuid, amount: i64) 
        -> Result<DebitResponse, WalletError> 
    {
        let resp = self.client
            .post(format!("{}/internal/v1/debit", self.base_url))
            .header("X-Internal-Token", &self.internal_token)
            .header("Idempotency-Key", job_id.to_string())
            .json(&DebitRequest { user_id, job_id, amount })
            .send()
            .await?;
        // ...
    }
}
```

**Asynchronous (RabbitMQ events):**

```rust
// job service publishes JobCreated event
// crates/job/src/application/use_cases/confirm.rs

let event = EventEnvelope {
    id: Uuid::new_v4(),
    event_type: "JobCreated".to_string(),
    payload: serde_json::to_value(&JobCreatedEvent { job_id })?,
    correlation_id: correlation_id.to_string(),
    timestamp: Utc::now(),
};

// Insert to outbox (same transaction as job status update)
sqlx::query!(
    "INSERT INTO outbox_events (id, aggregate_type, aggregate_id, event_type, payload, status)
     VALUES ($1, 'JOB', $2, $3, $4, 'PENDING')",
    event.id, job_id, event.event_type, serde_json::to_value(&event.payload)?
).execute(&mut *tx).await?;
```

### 6. CI validation: dependency direction lint

**Tambahkan CI check untuk menolak cross-service imports:**

```yaml
# .github/workflows/ci.yml
- name: Check dependency direction
  run: |
    # Check that no service crate imports another service crate
    for service in identity wallet job processing notification; do
      if cargo tree -p $service 2>/dev/null | grep -E "identity|wallet|job|processing|notification" | grep -v "^$service"; then
        echo "ERROR: $service imports another service crate"
        exit 1
      fi
    done
    
    # Check that domain modules don't import infrastructure
    for service in identity wallet job processing notification; do
      if grep -r "use sqlx\|use axum\|use tokio::net\|use lapin\|use redis\|use aws_sdk_s3" \
         crates/$service/src/domain/ 2>/dev/null; then
        echo "ERROR: $service/domain/ imports infrastructure"
        exit 1
      fi
    done
```

**Alternatif: cargo-deny atau custom lint**

```toml
# deny.toml
[advisories]
# ...

[bans]
# Prevent cross-service imports
multiple-versions = "deny"
wildcards = "deny"

# Custom rule: no service imports another service
[[bans.deny]]
name = "identity"
# ... (butuh custom tooling atau script)
```

### 7. Database per service: no cross-DB FK

**Aturan keras:**
- Setiap service owns database-nya sendiri
- **Tidak ada cross-DB foreign key**
- **Tidak ada cross-DB JOIN**
- Data cross-service via logical reference (ID) + events

**Contoh: wallet_db dan identity_db terpisah**

```sql
-- identity_db
CREATE TABLE users (
    id UUID PRIMARY KEY,
    email VARCHAR UNIQUE NOT NULL,
    password_hash VARCHAR NOT NULL
);

-- wallet_db (TERPISAH, tidak ada FK ke identity_db.users)
CREATE TABLE wallets (
    user_id UUID PRIMARY KEY,  -- logical reference → identity_db.users.id
    balance BIGINT NOT NULL CHECK (balance >= 0),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Wallet row created via event, bukan FK
-- identity service emits UserRegistered event
-- wallet service consumes it and creates wallet row (idempotent by user_id)
```

## Konsekuensi

### Positif

- **Clear boundaries:** Setiap service owns business logic-nya
- **Independent deploy:** Service bisa di-deploy/scale independent
- **Testable:** Setiap service bisa di-test independent (unit + integration)
- **Fault isolation:** Bug di satu service tidak crash service lain

### Negatif

- **No shared domain:** Ada duplicate code (event envelope, correlation ID) — tapi hanya transport types
- **More complex:** Cross-service communication via API + events
- **Eventual consistency:** Data tidak sinkron real-time antar service

### Trade-off diterima

- **Duplication vs independence:** Duplicate transport types di common, tapi business logic tetap independent
- **Complexity vs scalability:** More complex, tapi scalable dan maintainable

## Referensi

- [ADR 004](004-microservices-architecture.md) — Microservices architecture decision
- [ARCHITECTURE.md](../architecture/ARCHITECTURE.md) §2-3 — Repository layout + dependency rules
- [DATABASE.md](../architecture/DATABASE.md) §0 — Service database mapping
- [CODE_STYLE.md](../engineering/CODE_STYLE.md) — Coding conventions

## Trigger evaluasi ulang

- Jika duplicate code di common terlalu banyak → evaluasi shared library (tapi hati-hati, jangan buat shared domain)
- Jika cross-service import tidak sengaja terjadi → tighten CI lint
-Jika boundaries terlalu rigid → review apakah ada domain yang memang shared (mis. notification templates)