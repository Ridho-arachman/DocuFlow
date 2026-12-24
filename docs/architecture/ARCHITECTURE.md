# ARCHITECTURE.md — DocuFlow System Architecture

> Source of truth: [PRD.md](../../docs/product/PRD.md) §3, §6. This document expands the PRD into implementation-level architecture rules. Where it goes beyond the PRD, items are marked **[Recommendation]** or **[TBD]**.

## 1. Architectural Decision: Modular Monolith First

DocuFlow MVP is a **Modular Monolith** with one Rust backend codebase, one PostgreSQL database as source of truth, and strict domain module boundaries.

- The **API** and the **worker** run as separate processes/containers, but they share one codebase, one domain model, and one database. They are **not** independent microservices.
- No database-per-service, no service mesh, no Kubernetes at MVP (see [PRD.md](../../docs/product/PRD.md) §6.3).
- Extraction to microservices happens only with measured evidence: divergent worker/API scaling, independent team ownership, domain-specific availability/security needs, or a proven bottleneck that in-system process scaling cannot fix.

## 2. Repository Layout

Monorepo `docuflow-platform/` (directories already exist in this repo root: `backend/`, `clients/`, `deploy/`, `docs/`):

```text
backend/
├── Cargo.toml                 # Cargo workspace root
├── crates/
│   ├── domain/                # Entities, value objects, domain rules/events. NO I/O.
│   ├── application/           # Use cases, ports (traits), transaction boundaries
│   ├── adapters/              # SQLx, RabbitMQ, Redis, S3/MinIO, email/webhook adapters
│   └── observability/         # Structured logs, metrics, tracing (OpenTelemetry)
└── apps/
    ├── api/                   # Axum HTTP API, auth, BFF routes, SSE
    └── worker/                # RabbitMQ consumers, file processing engine
clients/
├── web-desktop/               # Shared UI (React + TypeScript + Tailwind) + src-tauri/ bridge
└── mobile/                    # Flutter OR React Native/Expo — framework TBD (PRD §9)
deploy/
├── docker-compose.yml         # API + worker + PostgreSQL + RabbitMQ + MinIO (+ optional Redis)
├── nginx/nginx.conf           # Reverse proxy, TLS, CORS, rate limiting
└── k8s/                       # Only when operations justify it
docs/
├── product/                   # PRD.md, DESIGN_SYSTEM.md, APP_FLOW.md
├── architecture/              # ARCHITECTURE.md, DATABASE.md, API.md, TRD.md
├── engineering/               # CODE_STYLE.md, SECURITY.md, TESTING.md, PERFORMANCE.md, RESPONSIVE.md
├── operations/                # IMPLEMENTATION_PLAN.md
└── adr/                       # Architecture Decision Records (001-outbox, 002-saga, ...) — dibuat saat implementasi
```

## 3. Dependency Rules (Hexagonal / Ports & Adapters)

Dependency direction is strictly inward. Enforce with Cargo workspace crate boundaries:

```
apps/api, apps/worker  →  application  →  domain
        adapters       →  application (implements ports)
adapters               →  domain (allowed, for value types only)
domain                 →  NOTHING external
```

Hard rules:

1. `domain` has **no** dependencies on Axum, SQLx, Tokio networking, RabbitMQ, Redis, MinIO, or any framework. It contains entities, value objects, domain rules, and domain events only.
2. `application` defines **ports** as Rust traits (`WalletPort`, `JobRepositoryPort`, `EventPublisherPort`, `ObjectStoragePort`, `ClockPort`, ...). It contains use cases and transaction boundaries.
3. `adapters` **implements** ports (SQLx repositories, RabbitMQ publisher/consumer, S3 client, webhook sender).
4. `apps/api` and `apps/worker` are thin composition roots: they wire adapters into application use cases and start servers/consumers. Business logic never lives here.
5. The worker calls wallet/ledger changes **through the same application use cases** as the API — never by writing SQL directly.

**[Recommendation]** Enforce with `cargo deny` / layer checks in CI; a PR that makes `domain` depend on an infrastructure crate must be rejected in review (see [CODE_STYLE.md](../../docs/engineering/CODE_STYLE.md).

## 4. Domain Modules

| Module | Responsibilities | Notes |
|---|---|---|
| Identity & Access | Registration, authentication, sessions/tokens, RBAC (`user`, `admin`) | Argon2id, JWT + refresh rotation |
| Wallet & Ledger | Balance, top-up, debit, refund, immutable ledger | Strong consistency; pessimistic locking |
| Jobs | Job lifecycle, validation, credit reservation/debit, status & results | Validated state transitions |
| File Processing | File validation, image/PDF conversion & compression, worker resource limits | `image` crate, `lopdf`; CPU-bound, worker-only |
| Notifications & Integrations | SSE progress streams, webhook delivery | HMAC-SHA256 signed webhooks |

Module boundaries are enforced at the crate/package level in MVP, not by network. Modules communicate through application-layer use case calls (in-process), never by reaching into another module's tables directly. **[Recommendation]**: cross-module data access goes through the owning module's port interface.

## 5. Processes & Deployment Topology (MVP)

```
                       ┌────────────┐
  Web/Desktop/Mobile → │   Nginx    │  TLS, CORS allowlist, rate limit,
                       │ (edge)     │  injects X-Correlation-ID
                       └─────┬──────┘
                             │ HTTP
                    ┌────────▼────────┐        ┌──────────────┐
                    │   API process   │◄──────►│ PostgreSQL 16│ (source of truth)
                    │  (Axum, BFF)    │        └──────────────┘
                    └───┬─────────┬───┘               ▲
     presigned URLs     │         │ outbox poller     │ same use cases
                        │         ▼                   │
                ┌───────▼───┐  ┌──────────────┐       │
                │   MinIO   │  │  RabbitMQ    │       │
                │ raw-uploads│  │  (+ DLQ)    │       │
                │ processed │  └──────┬───────┘       │
                └───────▲───┘         │ consume       │
                        │             ▼               │
                        │      ┌─────────────┐        │
                        └──────│ worker (N×) │────────┘
                               │ competing  │
                               │ consumers  │
                               └─────────────┘
              Redis 7 (OPTIONAL — PRD §9 open decision):
              cache / rate-limit tokens / SSE fan-out across API replicas
```

- **API process:** HTTP API, auth, BFF routes (`/v1/web/*`, `/v1/mobile/*`, `/v1/desktop/*`), presigned URLs, SSE, credit debit at confirm (via Wallet use case).
- **Worker process:** RabbitMQ consumer + file processing. Scales independently (multiple containers, competing consumers, prefetch-based backpressure). Can run 1..N replicas.
- **Infrastructure:** PostgreSQL 16, RabbitMQ, MinIO. Redis is optional/conditional — do not make MVP functionality depend on it without the PRD §9 decision.

## 6. Data Flow

### 6.1 Synchronous path (API request)

Client → Nginx → API handler → application use case → adapters (PostgreSQL) → response. Binary file content **never** passes through the API process; large files go directly client → MinIO via presigned URL.

### 6.2 Asynchronous path (job processing)

1. `POST /v1/{platform}/jobs/init` → validate balance, create job (`CREATED`/`UPLOAD_PENDING`), return `job_id` + `presigned_upload_url` (5-minute validity).
2. Client `PUT`s binary directly to MinIO `raw-uploads` bucket.
3. `POST /v1/{platform}/jobs/{job_id}/confirm` with `Idempotency-Key` header → verify object exists in MinIO → **one PostgreSQL transaction**: debit wallet + insert ledger row + update job status + insert `outbox_events` row.
4. Outbox poller (in API process) publishes `JobCreated` to RabbitMQ, marks outbox row `PUBLISHED`.
5. Worker consumes (at-least-once), deduplicates via `processed_messages`, downloads input from MinIO, processes (`image`/`lopdf`), uploads result to `processed-files`, records success/failure via application use cases.
6. On permanent failure: retry 3× with staged backoff → publish to DLQ → emit `JobFailed` → **refund recorded as a new ledger transaction** (never by deleting/altering the debit).
7. Progress reaches the client via SSE (API) or polling fallback; webhook delivery fires for subscribers.

### 6.3 Sync vs async communication rules

- Synchronous (in-request): validation, balance checks, confirm/debit, status reads.
- Asynchronous (queue): all CPU-bound file processing. Never process files inside an HTTP request.
- Cross-process events are **at-least-once**. Every consumer must be idempotent (PRD §6.4).

## 7. Transactional Outbox

- Job/ledger state changes and their events are written in **one** PostgreSQL transaction (`outbox_events`, status `PENDING`).
- An outbox poller publishes pending events to RabbitMQ and marks them `PUBLISHED`. Publisher may deliver duplicates — consumers dedupe.
- Outbox rows are only ever inserted and status-updated; never mutated in a way that changes event content.
- Poll interval: **[TBD]** — **[Recommendation]** start at 1s with jitter; tune by queue lag metrics.
- ADR required: `docs/adr/001-outbox.md` (PRD §8 DoD item 7).

## 8. Idempotency

| Layer | Mechanism |
|---|---|
| HTTP confirm/top-up | `Idempotency-Key` header; stored in `idempotency_keys` scoped by **(user, operation, key)** — never global key alone (PRD §5 constraint). Cached response (`response_status`, `response_body`) is replayed. |
| Wallet effects | `wallet_ledger` unique constraint on business reference (e.g., `job_id` + type) prevents double debit/refund. |
| Worker consumption | `processed_messages (consumer_name, message_id)` primary key; effect processed at most once per message. |
| Retries | Processing retries must not create new debit/refund rows; `job_id` is the idempotency key for effects and compensation. |

## 9. Error Handling & Resilience

- **Timeouts, bounded retry (exponential/staged backoff), circuit breaker** apply **only** to external network calls (MinIO, RabbitMQ, webhook endpoints, future payment provider). Never wrap PostgreSQL transactions in blind retries.
- Retry only idempotent-safe operations.
- **Graceful degradation:** non-critical features (webhook delivery, SSE fan-out, optional cache) must never take down wallet/job APIs.
- **DLQ:** after 3 failed processing attempts, message goes to Dead Letter Queue and `JobFailed` is emitted; admin inspects DLQ; replay must be idempotency-safe (PRD §6.2).
- Failure codes on jobs are coarse (`failure_code`); no sensitive detail in DB or logs.
- Full taxonomy: [ERROR_STATES.md](../../docs/engineering/ERROR_STATES.md).

## 10. Observability

- One **correlation ID** per request, injected by Nginx (`X-Correlation-ID`), propagated into outbox payloads and RabbitMQ message headers, and through worker traces.
- Structured logs (JSON), RED/USE metrics via Prometheus, distributed tracing via OpenTelemetry → Jaeger/OTel Collector. See `crates/observability`.
- Health checks: `/healthz` (liveness) and `/readyz` (readiness incl. DB/broker connectivity — **[Recommendation]**).
- Log/metric/trace must never contain tokens, file content, passwords, or presigned URLs in full (PRD §8 item 4).
- SLIs: availability, latency, error rate, queue lag, job success rate. Alert on symptoms, not causes.

## 11. Scalability & Future Extraction Boundaries

- Workers scale horizontally first (add containers; prefetch limits protect them). API scales behind Nginx LB.
- SSE fan-out across multiple API replicas requires Redis Pub/Sub — only if Redis is adopted (PRD §9).
- Extraction candidates when evidence appears (PRD §6.3): file processing worker → separate service; notifications → separate service. Boundaries already exist as modules + event contracts, so extraction reuses them.
- Explicitly **not** at MVP: CQRS/event sourcing, Kafka/gRPC/CDC, sharding, multi-region, read replicas, Kubernetes, service mesh, mTLS.

## 12. Related Documents

[PRD.md](../../docs/product/PRD.md) · [DATABASE.md](DATABASE.md) · [API.md](API.md) · [TRD.md](TRD.md) · [SECURITY.md](../../docs/engineering/SECURITY.md) · [PERFORMANCE.md](../../docs/engineering/PERFORMANCE.md) · [ERROR_STATES.md](../../docs/engineering/ERROR_STATES.md) · [IMPLEMENTATION_PLAN.md](../../docs/operations/IMPLEMENTATION_PLAN.md)