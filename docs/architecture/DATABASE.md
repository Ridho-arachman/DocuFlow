# DATABASE.md — DocuFlow Data Layer (PostgreSQL 16, microservices rev 2.2.0)

> Table schemas are **confirmed by [PRD.md](../product/PRD.md) §5**. Per [ADR 004](../adr/004-microservices-architecture.md), tables are now owned by five service databases. Additions beyond the PRD are marked **[Proposed]**; anything unknown is `TBD`.

## 0. Service Database Mapping (rev 2.2.0 — replaces "one database")

Dev: ONE PostgreSQL 16 instance, five logical databases (created by `docker/postgres/init/01-databases.sql`). Prod may split into separate instances later — services only see their own `DATABASE_URL`.

| Database | Owner service | Tables |
|---|---|---|
| `identity_db` | identity | `users`, `refresh_tokens` |
| `wallet_db` | wallet | `wallets`, `wallet_ledger`, `wallet_ledger_dedup` (dedup guard, §3.4 / ADR 006), `idempotency_keys`, `outbox_events`, `tariffs` **[Proposed — PRD §2 admin tariff setting needs an owner; wallet is the money domain]** |
| `job_db` | job | `jobs`, `outbox_events`, `idempotency_keys` |
| `processing_db` | processing | `processed_messages` |
| `notification_db` | notification | `webhook_deliveries`, `webhook_endpoints` **[Proposed — user webhook URL+secret storage]** |

**Cross-service rule:** a service NEVER reads/writes another service's tables. Data comes from that service's internal API or events only. Tables listed twice (`outbox_events`, `idempotency_keys`, `processed_messages`) exist **per owning service** with the same structure.

## 1. Conventions

- **PostgreSQL 16**; each service owns its database (database per service — ADR 004). No cross-DB joins, ever.
- All tables use UUID primary keys (`uuid` / generated in application or via `gen_random_uuid()` — **[Recommendation]**: generate in application/domain so IDs exist before insert).
- Timestamps: `TIMESTAMPTZ`, UTC, always `created_at`/`updated_at` where the PRD defines them.
- Money/credits: `BIGINT` integer credits. No floating point, no sub-unit credits.
- Foreign keys are explicit (`REFERENCES`), not implicit by convention.
- Enum-like fields are `VARCHAR` with application-level validation (per PRD), optionally `CHECK` constraints — **[Proposed]** where noted.
- No cascade deletes on financial data. Retention/deletion is an explicit job (PRD §9 open decision: retention policy).

## 2. Entity Relationship Overview

Relations below are **logical** (cross-service links are by ID/event, not FK — there are no cross-DB foreign keys anymore):

```
[identity_db]  users 1──1 wallets [wallet_db]        (wallet row created via internal event on registration)
[identity_db]  users 1──N refresh_tokens
[wallet_db]    wallets 1──N wallet_ledger
[wallet_db]    wallet_ledger.reference_id = job_id   (logical link → jobs.job_id in job_db; DEBIT + at most one REFUND)
[job_db]       jobs 1──1 outbox_events (aggregate_id, 'JobCreated')
[job_db]       jobs.status includes DEBITING (saga state — §4)
[notification_db] webhook_deliveries.user_id (logical → identity users.id)
[processing_db] processed_messages (consumer_name, message_id)
Each DB has its own idempotency_keys where the service mutates money/state (§3.5)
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
| user_id | UUID | PK; logical reference → identity_db users.id (no cross-DB FK) |
| balance | BIGINT | `CHECK (balance >= 0)` — hard invariant |
| version | INT | DEFAULT 1 |
| updated_at | TIMESTAMPTZ | |

A wallet row is created for every user at registration. Cross-service in 2.2.0: identity commits the user, emits `identity.user.registered`; wallet consumes it and creates the wallet row (idempotent by `user_id`). No FK across DBs — `user_id` is a logical reference.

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
- Unique constraint on business reference to prevent duplicate debit/refund per job. PRD constraint note: unique constraints on partitioned tables must include the partition key, so a ledger-local `UNIQUE (reference_id, transaction_type[, created_at])` is impossible/insufficient (`created_at` is execution time — duplicates at different timestamps, including in a **different monthly partition**, would slip through). **Resolved (T-021, [ADR 006](../adr/006-wallet-ledger-dedup.md)):** dedup guard = **non-partitioned** `wallet_ledger_dedup` table with `PRIMARY KEY (reference_id, transaction_type)` + `AFTER INSERT` trigger on `wallet_ledger` that inserts the new row's key; a duplicate raises `unique_violation` (SQLSTATE 23505) and the ledger INSERT is rejected — at-most-once DEBIT/REFUND per `job_id` is enforced structurally, across partitions and concurrency. The trigger must not swallow the conflict (`ON CONFLICT DO NOTHING` was a T-020 bug fixed in T-021; proven by `backend/crates/wallet/tests/ledger_dedup.rs`). The rejected alternative (partition-consistent generated key) cannot express cross-partition uniqueness without abandoning time-based partitioning.
- Balance invariant (`balance >= 0`, sum(ledger) == balance) is verified by invariant tests — see [TESTING.md](../../docs/engineering/TESTING.md).

### 3.5 `idempotency_keys`
| Column | Type | Notes |
|---|---|---|
| key | VARCHAR | PK **only within scope** — see below |
| user_id | UUID | |
| operation | VARCHAR | added (T-023); completes the `(user_id, operation, key)` scope |
| response_status | INT | cached HTTP status |
| response_body | JSONB | cached response body |
| request_hash | VARCHAR(64) | added (T-023); hex SHA-256 fingerprint of the request body; detects idempotency-key reuse with a different body → `409 IDEMPOTENCY_KEY_REUSED` |
| expires_at | TIMESTAMPTZ | TTL; prune expired rows (job — **[Proposed]**) |

**Constraint (PRD §5, mandatory):** unique scope = `(user_id, operation, key)` → `PRIMARY KEY (user_id, operation, key)`. The PRD's `key VARCHAR PK` alone is insufficient; **[Proposed]** schema refinement flagged in ADR/CHANGELOG.

**Enforcement (crates/common, idempotency middleware — T-023/T-024):**
- **Trusted identity, fail closed:** `user_id`/`operation` come ONLY from the auth-layer `IdempotencyScope` extension (resolved server-side from JWT + route). The middleware returns `401` when the trusted scope is absent; client `x-idempotency-user` / `x-idempotency-operation` headers are stripped and never trusted (fixes IDOR / broken access control).
- **`Idempotency-Key` validation:** non-empty, length ≤ `VARCHAR(255)`, safe charset `[A-Za-z0-9._-]`; invalid ⇒ `400`, never silently truncated.
- **Body cap:** request body buffered at most 1 MiB before `to_bytes`; oversized ⇒ `413 PAYLOAD_TOO_LARGE`.
- **Per-user key cap:** `MAX_ACTIVE_KEYS_PER_USER` (default 1000) enforced in `SqlxIdempotencyStore::reserve`; exceeded ⇒ `429`. Expired rows purged per-scope on conflict and via `prune_expired()`.
- Nginx-level rate limiting remains a separate concern (tracked in T-062); it is not enforced in the app.

**Ownership (2.2.0):** the table exists in **`job_db`** (client `Idempotency-Key` for confirm) and **`wallet_db`** (top-up). Internal money calls (`job → wallet` debit/refund) do not use this table: their idempotency is the ledger unique constraint on `job_id` (§3.4) — at-most-once effect guaranteed structurally.

**T-023 refinement:** `request_hash` (NOT NULL, default `''` for backfill safety) was added to `wallet_db.idempotency_keys` via migration `20261230000006_add_request_hash_to_idempotency_keys` (reversible). `job_db.idempotency_keys` includes `request_hash` from creation (migration `20261230000003_create_idempotency_keys`). The idempotency middleware (crates/common, T-023) writes the hash on cache and compares it on replay.

### 3.6 `outbox_events` (Transactional Outbox)
| Column | Type | Notes |
|---|---|---|
| id | UUID | PK |
| aggregate_type | VARCHAR | `'JOB'` \| `'WALLET'` |
| aggregate_id | UUID | job_id / wallet user scope |
| event_type | VARCHAR | job_db: `'JobCreated'`; wallet_db: `'CreditsDebited'`, `'CreditsRefunded'`, `'TopupCompleted'`; identity event `'UserRegistered'` consumed by wallet (§3.3) — full catalog in ARCHITECTURE.md §4.2 |
| payload | JSONB | |
| status | VARCHAR | `'PENDING'` \| `'PUBLISHED'`, indexed |
| created_at | TIMESTAMPTZ | |

**Ownership (2.2.0):** one outbox per producing service (`job_db`, `wallet_db`), each inside that service's own transaction. Poller selects `PENDING` rows (indexed), publishes to RabbitMQ, then updates status. Publisher crash between publish and mark ⇒ duplicate delivery; consumers must dedupe (PRD §6.4). Prune/mark old PUBLISHED rows — retention TBD.

### 3.7 `jobs` (owned by `job_db`)
| Column | Type | Notes |
|---|---|---|
| id | UUID | PK |
| user_id | UUID | logical reference → identity_db users.id, indexed |
| operation_code | VARCHAR | from tariff table (PRD §4.1) — **[Proposed]** CHECK against allowed codes |
| status | VARCHAR | validated state machine, see §4 |
| source_object_key | VARCHAR | UNIQUE — MinIO `raw-uploads` key |
| result_object_key | VARCHAR | nullable — MinIO `processed-files` key |
| input_size_bytes | BIGINT | |
| credits_charged | BIGINT | tariff at confirm time |
| failure_code | VARCHAR | nullable; coarse code only, no sensitive detail |
| created_at / updated_at / completed_at | TIMESTAMPTZ | |

### 3.8 `processed_messages` (consumer idempotency — owned by `processing_db`; other services keep an equivalent table for their own consumers, e.g. notification_db)
| Column | Type | Notes |
|---|---|---|
| consumer_name | VARCHAR | PK part 1 |
| message_id | UUID | PK part 2 |
| processed_at | TIMESTAMPTZ | |

Primary key `(consumer_name, message_id)`. Insert happens **in the same transaction** as the job-effect it guards; conflict ⇒ skip effect.

### 3.9 `webhook_deliveries` (owned by `notification_db`)
| Column | Type | Notes |
|---|---|---|
| id | UUID | PK |
| user_id | UUID | logical reference → identity_db users.id, indexed |
| event_id | UUID | indexed |
| target_url | TEXT | must pass SSRF validation before delivery |
| status | VARCHAR | `PENDING` \| `DELIVERED` \| `FAILED` |
| attempt_count | INT | |
| next_attempt_at | TIMESTAMPTZ | backoff scheduling |
| last_http_status | INT | nullable |
| created_at / updated_at | TIMESTAMPTZ | |

## 4. Job Status State Machine (rev 2.2.0 — saga-aware)

Statuses (PRD §6.4 + `DEBITING` added by ADR 004): `CREATED`, `UPLOAD_PENDING`, `UPLOADED`, `DEBITING`, `QUEUED`, `PROCESSING`, `SUCCEEDED`, `FAILED`, `CANCELLED`, `EXPIRED`.

Valid transitions **[Proposed — validate in job-service application/domain layer]**:

```
CREATED → UPLOAD_PENDING → UPLOADED → DEBITING → QUEUED → PROCESSING → SUCCEEDED
                │              │          │  │      │          │
                │              │          │  │      │          └→ FAILED (→ REFUND if debited)
                │              │          │  │      └→ EXPIRED is NOT reachable from QUEUED
                │              │          │  └→ FAILED (INSUFFICIENT_BALANCE / debit rejected)
                │              │          └→ EXPIRED happens only before DEBITING (upload window lapsed)
                │              └───────────┴→ CANCELLED (user-initiated, before debit; refund policy TBD)
```

Simplification of the above (authoritative):
- `DEBITING` is entered only from `UPLOADED`; exits to `QUEUED` (debit OK) or `FAILED` (rejected/unknown-after-reconciliation).
- `DEBITING` is **non-terminal**: a job stuck in `DEBITING` must be reconciled (retry debit with same key → reconcile via `GET /internal/debits/{job_id}` → refund if orphaned). Stuck `DEBITING` beyond reconciliation window = P2 ops alert.
- Terminal states: `SUCCEEDED`, `FAILED`, `CANCELLED`, `EXPIRED`. A terminal status must never return to an active status without an explicit compensating operation (PRD §6.4).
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

## 6. Transactions & Locking (rev 2.2.0 — per-service atomicity + saga)

- **Wallet mutations (wallet_db, strong):** `SELECT ... FOR UPDATE` on the wallet row (pessimistic locking, PRD §3.3/§6.1), then ledger insert + balance update + outbox insert in **one wallet_db transaction**. This remains the hard double-spend defense together with the ledger dedup guard on `(reference_id, transaction_type)` (`wallet_ledger_dedup` + trigger — §3.4, ADR 006).
- **Confirm flow (no longer one global transaction):** job-service calls wallet `/internal/debit` (idempotent by `job_id`) → on success, a **job_db transaction** = job status `QUEUED` + outbox `JobCreated`. Cross-service consistency is saga-based with reconciliation for timeout/unknown outcomes (ARCHITECTURE.md §5). A failed enqueue after successful debit is compensated by an idempotent refund.
- **Refund:** new ledger transaction (`REFUND`, positive amount) in wallet_db, never mutation/deletion of the debit; idempotent by `job_id` via the same dedup guard (§3.4).
- Isolation level: default (`READ COMMITTED`) is sufficient with row locks on wallets — **[Recommendation]**, revisit if invariant tests show anomalies.
- No long-running transactions around network calls (MinIO/RabbitMQ/other services) — every transaction is DB-local to its owning service.

## 7. Migration Strategy

- Tool: SQLx migrations, per service (`backend/migrations/<service>/`, numbered `YYYYMMDDHHMMSS_name.sql`) — **[Recommendation]**; PRD does not name a tool. Each service migrates only its own database.
- Migrations are additive-first; destructive changes require a separate expand/contract migration and an ADR.
- Every migration must be reversible or have a documented forward-fix; rollback procedure documented per [IMPLEMENTATION_PLAN.md](../../docs/operations/IMPLEMENTATION_PLAN.md).
- CI runs migrations against a fresh PostgreSQL 16 container ([TESTING.md](../../docs/engineering/TESTING.md).

## 8. Data Integrity & Invariants (testable)

1. `wallets.balance >= 0` always (DB CHECK + transactional locking).
2. `wallets.balance == SUM(wallet_ledger.amount)` per user (invariant test; drift = P0 bug).
3. At most one `DEBIT` ledger row per `job_id`; at most one `REFUND` per `job_id` — enforced by the `wallet_ledger_dedup` guard + trigger (§3.4, ADR 006); proven by `backend/crates/wallet/tests/ledger_dedup.rs`.
4. Job status transitions follow §4 (domain validation + test).
5. No duplicate business effect per `processed_messages` key.
6. Zero negative balance and zero lost credits under concurrency/load tests (PRD §1.3) — now also across the saga path: concurrent confirm + debit timeout + reconciliation must never yield debit-without-job or double-refund.
7. No job may remain in `DEBITING` past the reconciliation window without an alert (§4); every `DEBITING` job resolves to `QUEUED` or `FAILED`.
8. Each service's outbox rows are committed in the same transaction as the state change they describe (per-DB, testable).

## 9. Retention, Backup, Cleanup

- **Retention of raw uploads, results, ledger, logs, and account deletion policy: TBD** (PRD §9 open decision). Until decided, do not build auto-deletion; document placeholder cleanup hooks only.
- Presigned upload URLs: 5-minute validity (PRD §4.2); jobs stuck in `UPLOAD_PENDING` beyond window → `EXPIRED` — sweep interval TBD.
- Backup: automated, encrypted, retention defined, **restore tested** before paid users (PRD §6.2). RPO/RTO: **TBD** (PRD §9).

## 10. Related Documents

[ARCHITECTURE.md](ARCHITECTURE.md) · [API.md](API.md) · [SECURITY.md](../../docs/engineering/SECURITY.md) · [TESTING.md](../../docs/engineering/TESTING.md) · [COST_AND_RATE_LIMITS.md](../../docs/operations/COST_AND_RATE_LIMITS.md) · [ERROR_STATES.md](../../docs/engineering/ERROR_STATES.md)