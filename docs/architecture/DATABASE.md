# DATABASE.md — DocuFlow Data Layer (PostgreSQL 16)

> Schema below is **confirmed by [PRD.md](../../docs/product/PRD.md) §5**. Additions beyond the PRD are marked **[Proposed]** and need review before implementation. Anything unknown is `TBD`.

## 1. Conventions

- **PostgreSQL 16** is the single source of truth. One database for API and worker (no DB-per-service in MVP).
- All tables use UUID primary keys (`uuid` / generated in application or via `gen_random_uuid()` — **[Recommendation]**: generate in application/domain so IDs exist before insert).
- Timestamps: `TIMESTAMPTZ`, UTC, always `created_at`/`updated_at` where the PRD defines them.
- Money/credits: `BIGINT` integer credits. No floating point, no sub-unit credits.
- Foreign keys are explicit (`REFERENCES`), not implicit by convention.
- Enum-like fields are `VARCHAR` with application-level validation (per PRD), optionally `CHECK` constraints — **[Proposed]** where noted.
- No cascade deletes on financial data. Retention/deletion is an explicit job (PRD §9 open decision: retention policy).

## 2. Entity Relationship Overview

```
users 1──1 wallets
users 1──N refresh_tokens
users 1──N wallet_ledger
users 1──N jobs
users 1──N webhook_deliveries
jobs  1──1 outbox_events (via aggregate_id, event_type='JobCreated')
jobs  1──N wallet_ledger (reference_id = job_id; DEBIT and at most one REFUND)
processed_messages: standalone consumer-dedup table (consumer_name, message_id)
idempotency_keys: standalone, scoped per user+operation+key
```

## 3. Table Schemas (from PRD §5)

### 3.1 `users`
| Column | Type | Notes |
|---|---|---|
| id | UUID | PK |
| email | VARCHAR | UNIQUE, indexed |
| password_hash | VARCHAR | Argon2id hash only |
| role | VARCHAR | `'user'` \| `'admin'` — **[Proposed]** CHECK constraint |
| created_at | TIMESTAMPTZ | |

### 3.2 `refresh_tokens`
| Column | Type | Notes |
|---|---|---|
| id | UUID | PK |
| user_id | UUID | FK → users.id, indexed |
| token_hash | VARCHAR | UNIQUE — hash of token, never plaintext |
| platform | VARCHAR | `'web'` \| `'desktop'` \| `'mobile'` |
| revoked | BOOLEAN | DEFAULT false |
| expires_at | TIMESTAMPTZ | |

### 3.3 `wallets`
| Column | Type | Notes |
|---|---|---|
| user_id | UUID | PK, FK → users.id |
| balance | BIGINT | `CHECK (balance >= 0)` — hard invariant |
| version | INT | DEFAULT 1 |
| updated_at | TIMESTAMPTZ | |

A wallet row is created for every user at registration (inside the same transaction as user creation — **[Proposed]**, enforced by application use case + FK).

### 3.4 `wallet_ledger` (immutable audit trail, **partitioned by month**)
| Column | Type | Notes |
|---|---|---|
| id | UUID | PK |
| user_id | UUID | indexed |
| amount | BIGINT | positive = TOPUP/REFUND, negative = DEBIT |
| transaction_type | VARCHAR | `'TOPUP'` \| `'DEBIT'` \| `'REFUND'` |
| reference_id | VARCHAR | indexed — `payment_ref` or `job_id` |
| created_at | TIMESTAMPTZ | **partition key** |

Rules:
- **Append-only.** No UPDATE/DELETE from application code. Correction = compensating entry (new REFUND row), per PRD §6.4.
- Unique constraint on business reference to prevent duplicate debit/refund per job. PRD constraint note: unique constraints on partitioned tables must include the partition key. **[Proposed]** `UNIQUE (reference_id, transaction_type, created_at)` is not sufficient; use a dedup guard — recommended approach: unique index on `(reference_id, transaction_type)` in a **non-partitioned** `wallet_ledger_dedup` table, or include a generated partition-consistent key. Final choice is an **OPEN DECISION** to settle in Week 2 (see [TASKS.md](../../docs/operations/TASKS.md) T-204).
- Balance invariant (`balance >= 0`, sum(ledger) == balance) is verified by invariant tests — see [TESTING.md](../../docs/engineering/TESTING.md).

### 3.5 `idempotency_keys`
| Column | Type | Notes |
|---|---|---|
| key | VARCHAR | PK **only within scope** — see below |
| user_id | UUID | |
| response_status | INT | cached HTTP status |
| response_body | JSONB | cached response body |
| expires_at | TIMESTAMPTZ | TTL; prune expired rows (job — **[Proposed]**) |

**Constraint (PRD §5, mandatory):** unique scope = `(user_id, operation, key)`. The PRD's `key VARCHAR PK` alone is insufficient; **[Proposed]** schema: `PRIMARY KEY (user_id, operation, key)` with an added `operation VARCHAR` column. Marked as schema refinement of the PRD — flag in ADR/CHANGELOG.

### 3.6 `outbox_events` (Transactional Outbox)
| Column | Type | Notes |
|---|---|---|
| id | UUID | PK |
| aggregate_type | VARCHAR | `'JOB'` (MVP) |
| aggregate_id | UUID | job_id |
| event_type | VARCHAR | `'JobCreated'` (MVP); `JobFailed` emitted from worker path — **[Proposed]** confirm event catalog |
| payload | JSONB | |
| status | VARCHAR | `'PENDING'` \| `'PUBLISHED'`, indexed |
| created_at | TIMESTAMPTZ | |

Poller selects `PENDING` rows (indexed), publishes to RabbitMQ, then updates status. Publisher crash between publish and mark ⇒ duplicate delivery; consumers must dedupe (PRD §6.4). Prune/mark old PUBLISHED rows — retention TBD.

### 3.7 `jobs`
| Column | Type | Notes |
|---|---|---|
| id | UUID | PK |
| user_id | UUID | FK → users.id, indexed |
| operation_code | VARCHAR | from tariff table (PRD §4.1) — **[Proposed]** CHECK against allowed codes |
| status | VARCHAR | validated state machine, see §4 |
| source_object_key | VARCHAR | UNIQUE — MinIO `raw-uploads` key |
| result_object_key | VARCHAR | nullable — MinIO `processed-files` key |
| input_size_bytes | BIGINT | |
| credits_charged | BIGINT | tariff at confirm time |
| failure_code | VARCHAR | nullable; coarse code only, no sensitive detail |
| created_at / updated_at / completed_at | TIMESTAMPTZ | |

### 3.8 `processed_messages` (consumer idempotency)
| Column | Type | Notes |
|---|---|---|
| consumer_name | VARCHAR | PK part 1 |
| message_id | UUID | PK part 2 |
| processed_at | TIMESTAMPTZ | |

Primary key `(consumer_name, message_id)`. Insert happens **in the same transaction** as the job-effect it guards; conflict ⇒ skip effect.

### 3.9 `webhook_deliveries`
| Column | Type | Notes |
|---|---|---|
| id | UUID | PK |
| user_id | UUID | FK → users.id, indexed |
| event_id | UUID | indexed |
| target_url | TEXT | must pass SSRF validation before delivery |
| status | VARCHAR | `PENDING` \| `DELIVERED` \| `FAILED` |
| attempt_count | INT | |
| next_attempt_at | TIMESTAMPTZ | backoff scheduling |
| last_http_status | INT | nullable |
| created_at / updated_at | TIMESTAMPTZ | |

## 4. Job Status State Machine

Statuses (PRD §6.4): `CREATED`, `UPLOAD_PENDING`, `UPLOADED`, `QUEUED`, `PROCESSING`, `SUCCEEDED`, `FAILED`, `CANCELLED`, `EXPIRED`.

Valid transitions **[Proposed — validate in application/domain layer]**:

```
CREATED → UPLOAD_PENDING → UPLOADED → QUEUED → PROCESSING → SUCCEEDED
                │              │          │           │
                │              │          │           └→ FAILED (→ REFUND ledger entry)
                │              │          └→ EXPIRED (presign/upload window lapsed)
                └──────────────┴→ CANCELLED (user-initiated, before processing)
```

- Terminal states: `SUCCEEDED`, `FAILED`, `CANCELLED`, `EXPIRED`.
- A terminal status must never return to an active status without an explicit compensating operation (PRD §6.4).
- Transition validation lives in the domain layer, not in SQL or handlers.

## 5. Indexing

Confirmed by PRD: `users.email` (unique), `refresh_tokens.user_id`, `wallet_ledger.user_id`, `wallet_ledger.reference_id`, `jobs.user_id`, `outbox_events.status`, `webhook_deliveries.user_id`, `webhook_deliveries.event_id`.

**[Proposed]** additions (justify in review before adding):
- `wallet_ledger (user_id, created_at DESC)` — history pagination per user.
- `jobs (user_id, created_at DESC)` — job history.
- `outbox_events (status, created_at)` — poller query.
- `refresh_tokens (expires_at)` — cleanup job.
- `webhook_deliveries (status, next_attempt_at)` — delivery worker query.

Every index added must appear in a migration with a comment stating the query it serves.

## 6. Transactions & Locking

- **Wallet mutations:** `SELECT ... FOR UPDATE` on the wallet row (pessimistic locking, PRD §3.3/§6.1), then ledger insert + balance update + related writes in **one transaction**.
- **Confirm flow:** one transaction = idempotency check + wallet debit + ledger row + job status update + outbox insert. Atomicity is the double-spend defense together with the ledger unique constraint.
- **Refund:** new ledger transaction (`REFUND`, positive amount), never mutation/deletion of the debit.
- Isolation level: default (`READ COMMITTED`) is sufficient with row locks on wallets — **[Recommendation]**, revisit if invariant tests show anomalies.
- No long-running transactions around network calls (MinIO/RabbitMQ) — keep transactions DB-local.

## 7. Migration Strategy

- Tool: SQLx migrations (`backend/migrations/`, numbered `YYYYMMDDHHMMSS_name.sql`) — **[Recommendation]**; PRD does not name a tool.
- Migrations are additive-first; destructive changes require a separate expand/contract migration and an ADR.
- Every migration must be reversible or have a documented forward-fix; rollback procedure documented per [IMPLEMENTATION_PLAN.md](../../docs/operations/IMPLEMENTATION_PLAN.md).
- CI runs migrations against a fresh PostgreSQL 16 container ([TESTING.md](../../docs/engineering/TESTING.md).

## 8. Data Integrity & Invariants (testable)

1. `wallets.balance >= 0` always (DB CHECK + transactional locking).
2. `wallets.balance == SUM(wallet_ledger.amount)` per user (invariant test; drift = P0 bug).
3. At most one `DEBIT` ledger row per `job_id`; at most one `REFUND` per `job_id` (unique constraint — final mechanism TBD, §3.4).
4. Job status transitions follow §4 (domain validation + test).
5. No duplicate business effect per `processed_messages` key.
6. Zero negative balance and zero lost credits under concurrency/load tests (PRD §1.3).

## 9. Retention, Backup, Cleanup

- **Retention of raw uploads, results, ledger, logs, and account deletion policy: TBD** (PRD §9 open decision). Until decided, do not build auto-deletion; document placeholder cleanup hooks only.
- Presigned upload URLs: 5-minute validity (PRD §4.2); jobs stuck in `UPLOAD_PENDING` beyond window → `EXPIRED` — sweep interval TBD.
- Backup: automated, encrypted, retention defined, **restore tested** before paid users (PRD §6.2). RPO/RTO: **TBD** (PRD §9).

## 10. Related Documents

[ARCHITECTURE.md](ARCHITECTURE.md) · [API.md](API.md) · [SECURITY.md](../../docs/engineering/SECURITY.md) · [TESTING.md](../../docs/engineering/TESTING.md) · [COST_AND_RATE_LIMITS.md](../../docs/operations/COST_AND_RATE_LIMITS.md) · [ERROR_STATES.md](../../docs/engineering/ERROR_STATES.md)