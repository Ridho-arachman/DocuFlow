# IMPLEMENTATION_PLAN.md — DocuFlow Phased Roadmap

> Phases follow the PRD §7 six-week MVP roadmap plus Phase 2/3/growth. Sequencing respects architectural dependencies. Task IDs map 1:1 to [TASKS.md](TASKS.md). No phase may be marked complete without its acceptance criteria and tests passing.

## Revision 2.2.0 Impact — Microservices (ADR 004, owner decision 2026-12-24)

The phase structure (weeks 1–6) is unchanged; the **content** of the money-path and scaffolding phases changes:

- **Week 1 / Phase 1:** workspace now holds five service crates (`identity`, `wallet`, `job`, `processing`, `notification`) + `crates/common`; migrations are per-service database; compose runs 5 services + Nginx edge (already authored in `docker-compose.yml` + `docker-compose.dev.yml`). Auth use case lives in identity; wallet-row creation on registration is an event (`identity.user.registered`).
- **Week 2 / Phase 2:** wallet invariants stay strong **inside wallet_db** (FOR UPDATE + CHECK + ledger unique). The "one global transaction" confirm is replaced by the **saga** (job → wallet internal debit, idempotent by `job_id`, reconcile-on-timeout) — ARCHITECTURE.md §5. The partitioned-ledger dedup ADR (T-021) is now wallet_db-only.
- **Week 3 / Phase 3:** outbox exists per producing service (job_db, wallet_db); processing is its own service consuming `job.created`; result/failure reported via job internal API; refund triggered by `job.failed` → wallet internal refund.
- **Week 5 / Phase 5:** cross-service tracing (correlation ID + traceparent over HTTP & AMQP) becomes a hard gate; internal-token handling per SECURITY.md §7b; load test T-068 re-baselines confirm P99 (now includes the debit hop).
- **New acceptance emphasis:** contract tests for every `/internal/v1` endpoint (TESTING.md §4b) and saga failure-injection suite are part of Phase 2/3 DoD, not later hardening.
- Unchanged: tariff table, PRD financial invariants, SSE/presigned-URL UX, webhooks, security rules, deploy checklist coverage in `README.md`.

## Phase 0 — Prerequisites (blocking decisions)

Decide before/in parallel with Week 1 (PRD §9 open items that block implementation):

| Decision | Blocks |
|---|---|
| Password policy, access/refresh TTLs | Auth implementation (Week 1) |
| Redis in MVP or not (rate limit/fallback design) | Nginx rate limiting (Week 5) |
| Max file size, batch size, allowed formats, per-job CPU/mem limits | Upload validation & worker (Week 3) |
| Deployment target & infra budget | Staging/CI (Week 5–6) |

## Phase 1 — Domain & Backend Foundation (Week 1)

**Objective:** runnable skeleton with correct boundaries.
**Deliverables:**
- Cargo workspace (`domain`, `application`, `adapters`, `observability`, `api`, `worker`).
- docker-compose: PostgreSQL 16, RabbitMQ, MinIO (+ Redis optional profile).
- Migrations: `users`, `refresh_tokens`, `wallets` (+ initial schema for later tables as phased in).
- Registration/login with Argon2id + JWT + refresh rotation; RBAC role column.
- `docs/adr/001-outbox.md`, `002-saga.md` (compensation/refund), ADR for monorepo/module boundaries.
- CI pipeline: fmt, clippy -D warnings, test, build.

**Dependencies:** Phase 0 (password policy, TTLs).
**Acceptance criteria:** app boots via compose; register/login/refresh/logout tested; domain crate has zero infra imports (enforced); ADRs merged.
**Risks:** crate boundary drift — mitigate with CI dependency checks early.

## Phase 2 — Wallet & Financial Correctness (Week 2)

**Objective:** money paths are provably correct before any job spends credits.
**Deliverables:**
- `wallets`, `wallet_ledger` (monthly partitioned), `idempotency_keys` migrations + dedup constraint decision (ADR).
- Use cases: top-up (simulated), debit, refund; pessimistic locking; atomic transactions.
- Invariant tests: balance ≥ 0, sum(ledger) == balance, no double debit/refund per job, concurrent confirm stress.

**Dependencies:** Phase 1.
**Acceptance criteria:** concurrency/failure-injection tests show zero lost/double credits (PRD §1.3); ledger append-only enforced in tests.
**Risks:** partitioned-table unique constraint design (DATABASE.md §3.4) — settle via ADR in this phase.

## Phase 3 — Upload & Async Processing (Week 3)

**Objective:** end-to-end async job pipeline.
**Deliverables:**
- `jobs`, `outbox_events`, `processed_messages` migrations.
- MinIO adapter: presigned PUT/GET, magic-byte validation, lifecycle hooks (retention TBD).
- `jobs/init` + `confirm` with idempotency; outbox poller; RabbitMQ topology + DLQ.
- Worker: consume → dedupe → download → process (`image`, `lopdf`) → upload result → status; 3× staged retry → DLQ + `JobFailed` → refund use case.
- Job state machine validation in domain layer.

**Dependencies:** Phase 2 (debit/refund use cases), Phase 0 (file limits).
**Acceptance criteria:** all four operations succeed E2E on a sample file; duplicate message produces one effect; worker crash mid-job recovers without double debit; DLQ replay is safe.
**Risks:** `lopdf` compression quality vs Ghostscript (PRD allows both) — spike early, record decision in ADR.

## Phase 4 — Web MVP (Week 4)

**Objective:** usable web product for the core journey.
**Deliverables:**
- React+TS+Tailwind app per [DESIGN_SYSTEM.md](../../docs/product/DESIGN_SYSTEM.md): dashboard, balance, simulated top-up, dropzone upload, SSE progress + polling fallback, ledger table, job history, authorized download.
- BFF routes `/v1/web/*`; CSRF + cookie auth wired.
- OpenAPI spec + generated client types.

**Dependencies:** Phase 3.
**Acceptance criteria:** PRD §8 DoD met for the full journey on Web; a11y basics (keyboard, focus, contrast) verified.
**Risks:** SSE across replicas needs Redis — single-replica MVP avoids this until Redis decision.

## Phase 5 — Security & Operations (Week 5)

**Objective:** production readiness gates (PRD §6.2).
**Deliverables:**
- Webhook signing/delivery + SSRF validation; rate limiting at Nginx (per-platform limits); secrets handling per [ENV.md](../../docs/engineering/ENV.md).
- Observability: correlation ID end-to-end, metrics, traces, dashboards, alerts, health checks.
- Backup/restore test with evidence; runbooks; CI/CD deploy + documented rollback; load test establishing baselines.

**Dependencies:** Phase 4, Phase 0 (deployment target).
**Acceptance criteria:** security checklist passes; restore drill documented; dashboards + symptom-based alerts live; load test baseline recorded (feeds PERFORMANCE.md TBDs).
**Risks:** Redis-dependent rate limiting blocked if Redis decision slips — fallback: Nginx native limit module (document trade-off).

## Phase 6 — Hardening & Release Candidate (Week 6)

**Objective:** release candidate for first (paid) users.
**Deliverables:**
- Failure-path tests: worker crash/restart, duplicate messages, broker outage, DB failover behavior, DLQ flood.
- Security review (authz matrix, SSRF, idempotency replay, secret leakage in logs).
- UX polish; documentation completeness audit (this knowledge base vs reality); staging deployment + rollback drill.
- SLO measurement window defined; job reliability targets set from baseline (PRD §6.5).

**Dependencies:** Phase 5.
**Acceptance criteria:** PRD §8 DoD fully satisfied; 0% balance discrepancy under load test; rollback drill executed successfully.

## Phase 2 (Project) — Desktop (Tauri)

**After:** API + worker stable (post Week 6).
**Deliverables:** shared UI reuse, Tauri Rust bridge, batch folder processing (max 3 parallel uploads), auto-save, native OS notifications, keychain token storage.
**Acceptance criteria:** 20-file batch completes with correct per-file billing; OS notifications fire; no duplicate debits on retry.

## Phase 3 (Project) — Mobile

**After:** desktop decision point; framework chosen (Flutter vs RN/Expo — **TBD**, PRD §9).
**Deliverables:** secure token storage, camera/gallery, scan-to-PDF + instant compress, `/v1/mobile/*` compact payloads, background lifecycle.

## Growth Phase (evidence-driven, PRD §6.3/§7)

Redis mandatory evaluation, CDN for public assets, read replicas, autoscaling, Kubernetes, microservice extraction, blue-green/canary, feature flags — each only with measured triggers.

## Definition of Done (project-wide, PRD §8)

1. Functional acceptance criteria + input validation met.
2. Success, failure, timeout, retry, duplicate-request paths tested per risk.
3. Financial operations preserve balance invariants with consistent ledger audit.
4. Logs/metrics/traces carry sufficient context, zero sensitive data.
5. Migration, config, API docs, rollback procedure updated.
6. Private file access verified; temp files follow retention policy.
7. Architecture-affecting changes recorded as ADRs.

Plus: task marked DONE in [TASKS.md](TASKS.md) with evidence link, CHANGELOG entry added, CI green.

## Technical Risk Register (top items)

| Risk | Phase | Mitigation |
|---|---|---|
| Double-spend under concurrency | 2 | Locking + idempotency + ledger unique ref + stress tests |
| Partitioned ledger dedup design | 2 | ADR before coding; test both directions |
| At-least-once duplicates in worker | 3 | `processed_messages` + replay-safe DLQ procedure |
| PDF compression quality/limits | 3 | lopdf vs Ghostscript spike; limits TBD from PRD §9 |
| SSE fan-out at scale | 4/5 | Single replica MVP; Redis Pub/Sub gated on decision |
| Open operational decisions stall Week 5 | 0/5 | Phase 0 decision gate; documented fallbacks |

## Related Documents

[PRD.md](../../docs/product/PRD.md) · [TASKS.md](TASKS.md) · [ARCHITECTURE.md](../../docs/architecture/ARCHITECTURE.md) · [TESTING.md](../../docs/engineering/TESTING.md) · [DATABASE.md](../../docs/architecture/DATABASE.md)