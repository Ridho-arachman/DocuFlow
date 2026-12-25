# TRD.md — Technical Requirements Document

> Technology stack is fixed by [PRD.md](../../docs/product/PRD.md) §"Primary Tech Stack" and §3. Library/tool choices below that the PRD does not name are marked **[Recommendation]** or `TBD`.

## 1. Stack Overview

| Layer | Technology | Status |
|---|---|---|
| Backend language | Rust (stable, edition 2021+ — version pin TBD) | Confirmed |
| HTTP framework | Axum | Confirmed |
| Async runtime | Tokio | Confirmed |
| DB access | SQLx (compile-time checked queries) | Confirmed |
| Object storage SDK | AWS SDK for Rust → MinIO (S3-compatible) | Confirmed |
| Tracing/telemetry | OpenTelemetry (logs/metrics/traces) | Confirmed |
| Database | PostgreSQL 16 | Confirmed |
| Cache/rate-limit/pub-sub | Redis 7 — **optional/conditional** (PRD §9 open decision) | Conditional |
| Message broker | RabbitMQ | Confirmed |
| Edge/gateway | Nginx (TLS, CORS, rate limit, X-Correlation-ID) | Confirmed |
| Observability stack | Prometheus, Grafana, Jaeger / OTel Collector | Confirmed |
| Web client | React + TypeScript + Tailwind CSS (Astro only if content-rendering need is real) | Confirmed |
| Desktop client | Tauri + Rust (Phase 2) | Confirmed (phase 2) |
| Mobile client | Flutter **or** React Native/Expo — pick one after MVP (Phase 3) | TBD |
| Local/dev orchestration | Docker Compose | Confirmed |
| Kubernetes/Helm | Deferred until operations justify (PRD §6.3) | Deferred |

Explicitly **not used** at MVP (PRD §6.3): Kafka, gRPC, CDC, Schema Registry, CQRS, Event Sourcing, service mesh, sharding, multi-region.

## 2. Runtime Requirements

- Rust toolchain: stable via `rustup`; workspace pinned in `backend/`.
- Node.js LTS for web client build (version TBD at scaffold time).
- PostgreSQL 16, RabbitMQ (management plugin enabled for ops), SeaweedFS (S3-compatible, ADR 005), optional Redis 7 — all via `docker-compose.yml` + `docker-compose.dev.yml`.
- OS: development on Windows/macOS/Linux; production target: **TBD** (PRD §9 deployment target).

## 3. Backend Implementation Details

### 3.1 Key crates **[Recommendation]**

| Purpose | Crate |
|---|---|
| HTTP server | `axum`, `tower`, `tower-http` (CORS, timeouts, request ID) |
| Async runtime | `tokio` (multi-thread) |
| DB | `sqlx` (postgres, runtime-tokio, macros) |
| Serialization | `serde`, `serde_json` |
| Password hashing | `argon2` (Argon2id) |
| JWT | `jsonwebtoken` |
| S3/MinIO | `aws-sdk-s3` + `aws-config` (endpoint override to MinIO), presigned via `aws-sigv4`/SDK presigning |
| AMQP | `lapin` |
| Redis (conditional) | `redis` (fork of `deadpool`-managed connections) |
| Image processing | `image` (WebP encode, resize) — PRD-named |
| PDF | `lopdf` — PRD-named; Ghostscript only if `lopdf` compression quality is insufficient (PRD lists "lopdf / Ghostscript"; decision after Week 3 spike) |
| Tracing/metrics | `tracing`, `tracing-subscriber`, `opentelemetry`, `metrics-exporter-prometheus` |
| Errors | `thiserror` (libs), `anyhow` (binaries) |
| Config | `config` + env vars per [ENV.md](../../docs/engineering/ENV.md) |
| HTTP client (webhooks) | `reqwest` |
| UUID/time | `uuid` (v4), `chrono` or `time` — pick one, workspace-wide |

### 3.2 Workspace layout (rev 2.2.0 — microservices, ADR 004)

Mirrors [ARCHITECTURE.md](ARCHITECTURE.md) §2: one crate **per service** (`crates/identity`, `crates/wallet`, `crates/job`, `crates/processing`, `crates/notification`), each with internal `domain/`, `application/`, `adapters/` Rust modules; thin binaries in `apps/<service>/`. Shared only: `crates/common` (event envelope, correlation ID, config helpers — **no business logic, no cross-service domain imports**). Observability wiring lives in `crates/common` + each binary's bootstrap.

### 3.3 Worker processing engine

- Competing consumers on RabbitMQ with `prefetch_count` (backpressure) — value TBD by load test (start 1–10 per worker).
- CPU-bound work in `spawn_blocking` or dedicated blocking pool; per-job CPU/memory caps TBD (PRD §9).
- Retry policy: 3 attempts, staged/exponential backoff, then DLQ + `JobFailed` (PRD §3.3 item 4).
- Consumer idempotency via `processed_messages` in the same transaction as the job effect.
- Graceful shutdown: stop consuming, finish in-flight jobs, ack/nack correctly (PRD §6.2 deploy row).

## 4. Frontend Implementation Details

- **Web (`clients/web-desktop/`):** React 18 + TypeScript (Vite — **[Recommendation]** bundler), Tailwind CSS with design tokens from [DESIGN_SYSTEM.md](../../docs/product/DESIGN_SYSTEM.md). State/data-fetching: React Query or plain fetch hooks — decide at scaffold, keep one.
- Auth handling: access token in memory; refresh via HttpOnly cookie + CSRF header (PRD §4.3A).
- SSE via native `EventSource` with polling fallback (PRD §4.3A / [API.md](API.md) §8).
- Shared UI code is written platform-agnostic so Tauri (Phase 2) can reuse it; Tauri-specific code isolated behind the Rust bridge commands.
- **Desktop (Phase 2):** Tauri + Rust bridge: batch folder pick, parallel uploads (max 3 — PRD), auto-save, native OS notifications, refresh token in OS keychain.
- **Mobile (Phase 3):** one framework (TBD); secure storage, camera/gallery, compact payloads (`/v1/mobile/*`), background lifecycle per platform.

## 5. Infrastructure

- **Nginx:** TLS termination, CORS allowlist (web origins + `tauri://localhost`), token-bucket rate limiting (Redis backend when Redis adopted), `X-Correlation-ID` injection, upload body size caps.
- **docker-compose (dev, rev 2.2.0):** `docker-compose.yml` (base: `nginx` edge in dev override + five services `identity`/`wallet`/`job`/`processing`/`notification`; `postgres:16` (5 logical DBs), `rabbitmq`, SeaweedFS) + `docker-compose.dev.yml` (dev override: Nginx edge on 127.0.0.1:8080, `redis`/`monitoring` optional profiles). See `README.md`.
- **CI/CD:** pipeline = lint → test → build → scan (deps + container) → deploy; rollback procedure documented per environment (PRD §6.1 Delivery row). Platform: **TBD** (PRD §9).
- **Observability:** OTel SDK in `crates/observability`; Prometheus scrape endpoints for API/worker; Grafana dashboards (latency, error rate, queue depth, oldest message age, DLQ count, job success rate); Jaeger/OTel Collector for traces with correlation ID propagation through message headers.
- **Backups:** automated encrypted PostgreSQL backups; restore test cadence and RPO/RTO TBD (PRD §6.2, §9).

## 6. Storage

- MinIO buckets: `raw-uploads` (private, presigned PUT, 5-min URL validity), `processed-files` (private, authorized download only).
- Object keys: server-generated UUIDs + safe extension; client filenames stored as metadata only.
- Lifecycle/retention rules: TBD (PRD §9).

## 7. Messaging

- RabbitMQ topology: job exchange/queue (name TBD at Week 3, e.g. `docuflow.jobs`), DLQ per queue, retry via re-publish with backoff headers or delayed-queue mechanism — choose during implementation and record in ADR.
- Events are versioned JSON payloads keyed by `event_type`; outbox is the only producer path for `JobCreated`.
- Message headers carry: correlation ID, trace context (PRD §6.1 Observability row).

## 8. Build & Deployment Tools

- Rust: `cargo` workspace; `cargo fmt`, `clippy`, `cargo test`, `cargo audit` in CI.
- Node: npm workspaces under `clients/`; lockfiles committed.
- Containers: one multi-stage Dockerfile recipe (`Dockerfile`) building all five service binaries via `DOCUFLOW_BIN` arg; images scanned in CI.
- Migrations run as a deploy step (not automatically at app start) — **[Recommendation]**.

## 9. Technology Constraints

1. No new runtime dependency/infrastructure service without justification + ADR when architectural.
2. Domain layer must remain framework-free (see [ARCHITECTURE.md](ARCHITECTURE.md) §3).
3. Redis adoption is gated on the PRD §9 decision; design fallbacks where it's used.
4. Mobile framework choice is gated until after MVP; web code must not embed mobile-only assumptions.
5. File processing limits (size, formats, CPU/mem) are TBD — implement as config values with safe defaults, never hardcoded per-op magic numbers.

## 10. Related Documents

[ARCHITECTURE.md](ARCHITECTURE.md) · [ENV.md](../../docs/engineering/ENV.md) · [DATABASE.md](DATABASE.md) · [API.md](API.md) · [PERFORMANCE.md](../../docs/engineering/PERFORMANCE.md) · [IMPLEMENTATION_PLAN.md](../../docs/operations/IMPLEMENTATION_PLAN.md)