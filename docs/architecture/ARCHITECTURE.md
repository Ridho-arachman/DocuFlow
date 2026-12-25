# ARCHITECTURE.md — DocuFlow System Architecture (Microservices, rev 2.2.0)

> Source of truth: [PRD.md](../product/PRD.md) rev 2.2.0 + [ADR 004](../adr/004-microservices-architecture.md). ADR 004 (owner decision, 2026-12-24) replaces the v2.1.0 Modular Monolith decision. Items beyond the PRD are marked **[Recommendation]** or `TBD`.

## 1. Architectural Decision: Microservices with Database per Service

DocuFlow is split into **five independent services** along the PRD's domain modules, each owning its data:

| Service | Domain | Database (dev: logical DB in one PG 16 instance) |
|---|---|---|
| `identity` | Registration, authentication, sessions/tokens, RBAC | `identity_db` (users, refresh_tokens) |
| `wallet` | Balance, top-up, debit, refund, immutable ledger, credit tariffs | `wallet_db` (wallets, wallet_ledger, idempotency_keys, tariffs) |
| `job` | Job lifecycle, init/confirm, presigned URLs, SSE progress, outbox | `job_db` (jobs, outbox_events, idempotency_keys) |
| `processing` | RabbitMQ consumer, image/PDF conversion & compression, resource limits | `processing_db` (processed_messages only) |
| `notification` | Webhook delivery + log, event fan-out | `notification_db` (webhook_deliveries) |

Edge: **Nginx** routes `/v1/*` per service, terminates TLS, enforces CORS allowlist + rate limiting, injects `X-Correlation-ID`.

Consequences accepted by the owner (ADR 004): no cross-service atomic transactions → **Saga compensation + reconciliation** for money paths; eventual consistency between job and wallet state; more dev components; cross-service tracing mandatory.

## 2. Repository Layout (monorepo, one Cargo workspace)

```text
backend/
├── Cargo.toml                 # Cargo workspace root
├── crates/
│   ├── common/                # NO business logic: event envelope, correlation ID, config helpers
│   ├── identity/              # per-service: modules domain/, application/, adapters/
│   ├── wallet/
│   ├── job/
│   ├── processing/
│   └── notification/
└── apps/                      # thin binaries: one per service (identity, wallet, job, processing, notification)
clients/
├── web-desktop/               # Shared UI (React + TypeScript + Tailwind) + src-tauri/ (Phase 2)
└── mobile/                    # Flutter OR React Native/Expo — TBD (PRD §9)
docker-compose.yml         # base: 5 services + infra (pg, rabbitmq, seaweedfs) + Kong API gateway; no host ports on services
docker-compose.dev.yml     # dev override: optional redis/monitoring profiles only
Dockerfile                 # multi-stage non-root; all 5 service binaries via DOCUFLOW_BIN arg
docker/
├── kong/
│   └── kong.yml           # Kong declarative config (DB-less): routes /v1/* per service
├── nginx/
│   └── nginx.conf         # disimpan untuk nanti (gateway FE). Tidak dipakai di dev BE saat ini.
└── postgres/
    └── init/
        └── 01-databases.sql  # creates the five logical databases (dev)
.env.dev.example           # dev env example (copy to .env.dev, git-ignored)
.env.example               # env example (safe to commit)
scripts/
└── backup-db.sh           # dumps ALL service DBs
docs/
├── product/PRD.md  ├── adr/  ├── architecture/  ├── engineering/  ├── operations/  └── ai/
```

**Domains are NOT shared.** Each `crates/<service>` keeps its own `domain/`, `application/`, `adapters/` as internal Rust modules. `crates/common` carries only transport-level types (event envelope, correlation ID, error envelope helpers). No crate may import another service's crate.

## 3. Dependency Rules per Service (Hexagonal still applies)

```
apps/<svc> (bin)  →  crates/<svc>  ─┬─ domain      (entities, rules, events — zero I/O, zero framework)
                                    ├─ application (use cases, ports, transaction boundaries — per-service DB txn)
                                    └─ adapters    (SQLx, RabbitMQ, S3, Redis, HTTP clients)
crates/common ← allowed by all (transport types only); service crates ← forbidden between services
```

Rules:
1. `domain` modules: no Axum/SQLx/Tokio-net/AMQP/Redis/S3/reqwest imports.
2. `application`: ports as traits; owns the **service-local** transaction boundary.
3. `adapters`: implements ports; translation only.
4. Cross-service data access is **never** via another service's DB — only via its internal HTTP API or events.
5. **[Recommendation]** CI check: `cargo` module dependency lint rejects cross-service crate imports.

## 4. Topology & Data Flow

```
                        ┌───────────┐
 Web/Desktop/Mobile ──► │   Nginx   │  TLS, CORS allowlist (web + tauri://localhost),
                        │  (edge)   │  rate limit per platform, X-Correlation-ID
                        └─────┬─────┘
        /v1/auth/* ┌──────────┼──────────┬─────────────┬──────────────┐
                   ▼          ▼          ▼             ▼              ▼
              identity:8081 wallet:8082 job:8083  notification:8084   (processing: no HTTP)
                   │          │  ▲       │  │            ▲
                   │          │  │debit  │  └──SSE────►  │ events
                   │          │  │refund │               │
                   │          ▼  │(internal, X-Internal-Token)      │
                   │      ┌─────────────────────────────────────────┐│
                   │      │                RabbitMQ                 ││
                   │      │  job.created → processing               ││
                   │      │  job.progress/succeeded/failed → job    ││
                   │      │  wallet.credits.* / wallet.topup.* ─────┼┘→ notification
                   │      └────────▲────────────────────────────────┘
                   │               │ consume (competing, prefetch, DLQ)
                   │          ┌────┴─────┐     presigned PUT/GET
                   │          │processing│──────────────► MinIO (raw-uploads / processed-files, private)
                   │          └──────────┘
                   ▼
   PostgreSQL 16 (single dev instance): identity_db | wallet_db | job_db | processing_db | notification_db
   Redis 7 (OPTIONAL — PRD §9): rate-limit tokens, SSE fan-out across replicas
```

### 4.1 Synchronous internal calls

- `job → wallet`: `POST /internal/v1/debit`, `POST /internal/v1/refund`, `GET /internal/v1/debits/{job_id}` (reconciliation), tariff read. All money-mutating calls carry `Idempotency-Key = job_id` and `X-Internal-Token`. Network policy: timeout + bounded retry + circuit breaker (PRD §6.1 resilience rules — now genuinely needed across a network hop).
- Service-to-service auth: JWT access tokens are validated locally by each service (stateless, shared issuer = identity); internal endpoints additionally require the shared internal token. `/internal/*` is never published through Nginx.
- Clients never call services directly except through Nginx.

### 4.2 Asynchronous events (RabbitMQ, at-least-once)

| Event | Producer | Consumers |
|---|---|---|
| `job.created` | job (outbox) | processing |
| `job.progress` | processing | job (relayed to client SSE) |
| `job.succeeded` / `job.failed` | processing | job (status), wallet (refund on failed), notification (webhook) |
| `wallet.credits.debited` / `wallet.credits.refunded` / `wallet.topup.completed` | wallet (outbox) | notification (webhook) |

All consumers dedupe via their service-local `processed_messages`-style table. Trace context + correlation ID travel in message headers (PRD §6.1 observability).

### 4.3 Outbox (per producing service)

`job_db.outbox_events` and `wallet_db.outbox_events` follow the PRD §6.1 pattern **within each service's single transaction**: state change + outbox row commit together; a per-service poller publishes and marks `PUBLISHED`. Duplicates tolerated; consumers dedupe. ADR `docs/adr/001-outbox.md` applies per service.

## 5. Financial Consistency: Saga, not one transaction

The PRD's invariants (§1.3 zero discrepancy, §6.4 rules) are preserved, relocated:

**Hard invariants (strong, inside wallet_db transaction):** `SELECT wallets FOR UPDATE` → `CHECK balance >= 0` → insert `wallet_ledger` (append-only) → insert outbox event. Ledger unique constraint on `(reference_id, transaction_type)` ⇒ **at most one DEBIT and one REFUND per `job_id`, forever**, regardless of caller behavior.

**Saga koreografis — confirm flow:**
1. `POST /v1/{platform}/jobs/{job_id}/confirm` (Idempotency-Key from client) → job-service validates state and **commits the `UPLOADED → DEBITING` transition to job_db BEFORE calling wallet** (mandatory ordering — Lead review note 1). A debit can therefore never exist without a `DEBITING` job record to reconcile against. Tariff is fetched from wallet.
2. job-service → `wallet POST /internal/v1/debit {user_id, job_id, amount}` (idempotent by `job_id`).
3. Debit OK → job-service local txn: job `QUEUED` + outbox `JobCreated` → poller publishes → processing consumes.
4. Debit rejected (insufficient) → job `FAILED(INSUFFICIENT_BALANCE)`, no refund (never charged).
5. **Debit timeout/unknown, or crash between steps 2 and 3** → job-service retries debit with the SAME key (safe), then `GET /internal/debits/{job_id}` to reconcile: debited ⇒ finish to `QUEUED` + outbox; if the job can never proceed ⇒ `POST /internal/refund` (idempotent by `job_id`). **On startup, job-service sweeps `DEBITING` jobs older than the reconciliation window and resolves each the same way** (attach-or-refund). Job stays `DEBITING` (visible, alertable) until resolved — a stuck `DEBITING` job is a P2 ops signal (T-064).
6. Gate: no debit/refund code ships before T-021 settles the partitioned-ledger dedup mechanism (DATABASE.md §3.4) — Lead review note 2.

**Refund on permanent failure:** `job.failed` event → wallet refund (idempotent by `job_id`) → new `REFUND` ledger row. Never mutates the debit (PRD §6.4 kept).

**Idempotency scopes:** client-facing keys stored per service (`job_db` for confirm, `wallet_db` for top-up), scope `(user_id, operation, key)` — PRD §5 constraint kept per DB. Internal money calls keyed by `job_id`.

## 6. Job Status State Machine (extended for saga)

Statuses: `CREATED`, `UPLOAD_PENDING`, `UPLOADED`, `DEBITING` *(new in 2.2.0)*, `QUEUED`, `PROCESSING`, `SUCCEEDED`, `FAILED`, `CANCELLED`, `EXPIRED`.

```
CREATED → UPLOAD_PENDING → UPLOADED → DEBITING → QUEUED → PROCESSING → SUCCEEDED
                │              │          │  │       │          │
                │              │          │  └──────┴──────────┴→ FAILED (+REFUND if debited)
                │              │          └→ EXPIRED (upload window lapsed; no debit yet)
                └──────────────┴→ CANCELLED (before debit; refund policy TBD — APP_FLOW §5)
```

Terminal: `SUCCEEDED`, `FAILED`, `CANCELLED`, `EXPIRED`. `DEBITING` is non-terminal and must be reconciled (ADR 004 §4). Transitions validated in job-service domain layer.

## 7. Error Handling & Resilience (per PRD §6.1, now cross-network)

- Timeouts, bounded retry (staged/exponential backoff), circuit breaker: **required** on all inter-service HTTP and broker calls. Never blind-retry non-idempotent operations — money calls are idempotent by `job_id`, so retry is safe.
- Graceful degradation: notification/webhook outage must not affect wallet/job APIs; SSE outage → polling fallback; Redis outage → rate-limit fallback policy per SECURITY.md §8.
- DLQ per queue (processing first): 3 attempts → DLQ + `JobFailed` → refund path (PRD §3.3 kept). DLQ replay must be idempotency-safe.
- Failure codes coarse, no sensitive detail (PRD §5.7). Catalog: [ERROR_STATES.md](../engineering/ERROR_STATES.md).

## 8. Observability (cross-service, mandatory)

- One `X-Correlation-ID` from Nginx through every service hop and into message headers; OTel trace context propagated (W3C traceparent) across HTTP and AMQP.
- Per-service: structured JSON logs, RED metrics (Prometheus), traces (Jaeger/OTel Collector). `crates/common` provides the wiring; each binary configures its exporter.
- Health: `/healthz` + `/readyz` per service (Nginx does not aggregate for dev).
- Never log: tokens, passwords, presigned URLs, webhook secrets, file content, `X-Internal-Token` (PRD §8).
- SLIs per PRD §6.5: availability, latency (confirm P99 < 150 ms now includes the wallet debit hop — re-baseline in load test T-068), queue lag, job success rate.

## 9. Scalability & Future Evolution

- Each service scales independently (`docker compose up --scale processing=N`); processing is the expected first scale-out target (CPU-bound).
- Dev runs one PostgreSQL instance with five logical DBs; production extraction to separate instances/engines is an ops decision, not a code change (services only see their own `DATABASE_URL`).
- Deferred unless evidence (PRD §6.3 habits kept): Kubernetes/Helm, service mesh, mTLS internal, Kafka/gRPC/CDC, CQRS/event sourcing, sharding, multi-region. gRPC for internal calls is a candidate upgrade if HTTP internal latency shows up in traces — not before measurement.
- Re-consolidation trigger: if five services prove operationally heavy for actual scale/owner capacity, ADR 004 allows reverting to modular monolith — per-service isolation keeps that cheap.

## 10. Related Documents

[ADR 004](../adr/004-microservices-architecture.md) · [PRD.md](../product/PRD.md) rev 2.2.0 · [DATABASE.md](DATABASE.md) · [API.md](API.md) · [TRD.md](TRD.md) · [SECURITY.md](../engineering/SECURITY.md) · [PERFORMANCE.md](../engineering/PERFORMANCE.md) · [ERROR_STATES.md](../engineering/ERROR_STATES.md) · [IMPLEMENTATION_PLAN.md](../operations/IMPLEMENTATION_PLAN.md)