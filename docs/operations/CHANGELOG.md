# Changelog

All notable changes to the DocuFlow project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Project knowledge base: PRD v2.1.0 plus agent documentation set (ARCHITECTURE, DATABASE, API, SECURITY, CODE_STYLE, DESIGN_SYSTEM, TRD, APP_FLOW, IMPLEMENTATION_PLAN, TESTING, RESPONSIVE, PERFORMANCE, ERROR_STATES, COST_AND_RATE_LIMITS, ENV, TASKS, AGENTS, and AI-scope documents marked NOT_APPLICABLE). Documents organized under `docs/{product,architecture,engineering,operations,ai}/`.
- Brand assets (logo, icon, favicon archive) under `clients/`.
- Development Docker stack (root): `docker-compose.yml` (base: PostgreSQL 16, RabbitMQ, SeaweedFS + 5 service binaries + Kong API gateway) + `docker-compose.dev.yml` (dev override: optional `redis`/`monitoring` profiles), multi-stage non-root `Dockerfile`, `.env.dev.example` / `.env.example`, `docker/kong/kong.yml`, `docker/postgres/init/01-databases.sql`, `scripts/backup-db.sh`, `README.md` mapping the production Docker checklist (non-root, runtime secrets, named volumes, restart policies, resource limits, log rotation, healthchecks, monitoring) to its implementation. Refs T-011.
- CI workflow `.github/workflows/ci.yml`: automated QA gate implementing the T-016 contract — `check` (rustfmt + clippy `-D warnings`), `test` (workspace tests + release build), `scan` (`cargo-audit` advisory scan, no ignores); Rust pinned to 1.85 to match `Dockerfile`. Triggers on pull requests and pushes to `main`. Refs T-016 (activates once committed together with the backend workspace, T-010).
- T-021 (2026-12-29): ledger dedup mechanism resolved — **Option A: non-partitioned `wallet_ledger_dedup` table (`PRIMARY KEY (reference_id, transaction_type)`) + `AFTER INSERT` trigger** on `wallet_ledger`; duplicate key raises `unique_violation` (23505) and the ledger INSERT is rejected — at-most-once DEBIT/REFUND per `job_id`, enforced across partitions and concurrency. Recorded in [ADR 006](../adr/006-wallet-ledger-dedup.md); DATABASE.md §3.4 OPEN DECISION (T-204) resolved; rejected alternative (partition-consistent generated key) documented there. Integration tests `backend/crates/wallet/tests/ledger_dedup.rs` (PostgreSQL 16, fresh migrations per isolated schema; skip when `DOCUFLOW_TEST_DATABASE_URL` unset): duplicate DEBIT/REFUND/TOPUP rejection incl. **cross-partition** duplicate, DEBIT→REFUND same job allowed, distinct references not blocked; CI `test` job gains a `postgres:16-alpine` service + `DOCUFLOW_TEST_DATABASE_URL` (DATABASE.md §7 contract). Refs T-021.

### Changed

- **Architecture decision (owner, 2026-12-24): Modular Monolith → Microservices with database per service.** Recorded in `docs/adr/004-microservices-architecture.md`; PRD bumped to rev 2.2.0 with an override revision section (financial invariants, tariffs, and security rules unchanged; confirm flow becomes saga-based with `DEBITING` state and reconciliation).
- `docker-compose.yml` + `docker-compose.dev.yml` restructured for five services (base + dev override): base runs `postgres:16` (5 logical DBs via `docker/postgres/init/01-databases.sql`), `rabbitmq`, SeaweedFS + 5 service binaries (internal-only, tidak dipublish ke host) + **Kong API Gateway** (`kong:3.9`, DB-less mode, port 8000) routing `/v1/*` per service via `docker/kong/kong.yml`; dev override has optional `redis`/`monitoring` profiles only; `backup-db.sh` dumps all five DBs; `.env.dev.example` / `.env.example` gain `DOCUFLOW_JWT_SECRET` + `DOCUFLOW_INTERNAL_TOKEN`. Folder `deploy/` removed; Docker configs now at root + `docker/`.
- Docs updated for the service split: ARCHITECTURE.md (rewritten), DATABASE.md (§0 DB mapping, saga transactions, invariants 7–8), API.md (§0 routing, §10 internal APIs), TRD.md (§3.2, §5, §8), SECURITY.md (§7b internal auth), TESTING.md (§4b saga tests, contract tests), PERFORMANCE.md (confirm P99 measurement set), ERROR_STATES.md (INTERNAL_* codes), APP_FLOW.md (confirm saga), ENV.md (§2.1/2.1b), TASKS.md + IMPLEMENTATION_PLAN.md (rev 2.2.0 impact), AGENTS.md (§1, §3, §6).
- Lead architecture review of ADR 004 (2026-12-25): approved and locked.
- `ADR 005` (owner, 2026-12-25): dev object storage switched **MinIO → SeaweedFS** (`chrislusf/seaweedfs:4.59`, S3-compatible) because the MinIO community image is no longer distributed (Docker Hub 404, `dl.min.io` 410). S3 endpoint/interface unchanged — AWS SDK + `DOCUFLOW_S3_ENDPOINT` override. S3 bucket/identity config via SeaweedFS S3 config file; preset bucket created by `seaweedfs-init` job.
- T-002 (owner decision 2026-12-25): Redis self-host (`redis:7-alpine`, AOF, password) activated via compose profile `redis` — free, unlocks rate-limit cache + future distributed locks.
- T-010/T-011 verified live: `docker compose -f docker-compose.yml -f docker-compose.dev.yml --profile redis up -d --build` builds all 5 service images + Kong and brings the stack healthy — identity/wallet/job/notification/processing + postgres/rabbitmq/redis/seaweedfs/kong. Kong exposed on `127.0.0.1:8000` routing `/v1/auth`→identity, `/v1/wallet|ledger|admin/tariffs`→wallet, `/v1/jobs`→job, `/v1/webhooks`→notification (404 = app skeleton, not 502). Services internal-only (tidak dipublish ke host). Implementation notes incorporated — mandatory `DEBITING`-before-debit ordering + restart sweep for orphaned debits (ARCHITECTURE.md §5, ADR 004), stuck-`DEBITING` alert in T-064, crash-restart saga test in TESTING.md §4b (scenario 3b), T-021 gate before any debit/refund code.
- T-012 (2026-12-26): SQLx migrations created for T-010/T-011 foundation — `backend/migrations/identity/` (`users`, `refresh_tokens`) and `backend/migrations/wallet/` (`wallets`). All reversible (`.up.sql` + `.down.sql` pairs). Per DATABASE.md §7: per-service migration directories, numbered `YYYYMMDDHHMMSS_name.sql`. `wallets.balance` has `CHECK (balance >= 0)` hard invariant. No cross-DB foreign keys; `wallets.user_id` is a logical reference to identity_db users.
- T-013 (2026-12-26): Auth service implemented — register/login/refresh/logout with Argon2id password hashing, JWT access tokens (15-min TTL), Argon2id-hashed refresh tokens stored in DB, refresh rotation + reuse detection (replay revokes all user tokens), HttpOnly cookie for refresh token. Identity service crate built with hexagonal architecture (domain/application/adapters), Axum HTTP routes under `/v1/auth/*` via Kong gateway.
- T-014 (2026-12-26): RBAC middleware — `authenticate` extracts JWT from Authorization header or HttpOnly cookie, verifies signature, looks up user. `require_admin` gates admin-only routes; `require_ownership` checks resource ownership vs JWT subject. Applied to `/v1/auth/refresh` and `/v1/auth/logout`. Register/login remain public.
- T-015 (2026-12-26): Observability bootstrap — correlation ID propagation via `X-Correlation-ID` header into tracing spans; `/healthz` liveness + `/readyz` readiness (DB + RabbitMQ checks); `/metrics` Prometheus endpoint. All wired into identity service via common::tracing, common::health, common::metrics.
- T-016 (2026-12-29): CI pipeline verified — `cargo fmt --all --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace --all-features`, `cargo audit --ignore RUSTSEC-2024-0436` (paste maintenance advisory, not CVE). All checks pass; PRs gated, scan reports clean.
- T-017 (2026-12-29): ADRs created — 001-outbox (transactional outbox per service), 002-saga-refund (saga pattern + refund policy), 003-module-boundaries (dependency rules + hexagonal per service). All align with ADR 004 and docs.
- T-020 (2026-12-29): Wallet migrations — `wallet_ledger` partitioned by month (initial partitions 2026-12, 2027-01, 2027-02) + dedup guard (`wallet_ledger_dedup` table + trigger), `idempotency_keys` with `(user_id, operation, key)` scope. Tested via docker postgres:16: partition routing verified, unique constraints prevent duplicate DEBIT/REFUND per job_id, both migrations reversible.
- Owner policy (2026-12-25): portfolio + learning project — maximize quality with **free options only**; paid services are skipped. Recorded in `docs/operations/ARCH_COVERAGE.md` (136-term pattern audit vs the DocuFlow setup, with free-tier adoption list and SKIP list). New growth tasks T-101…T-108 added (Toxiproxy fault injection, Cloudflare free WAF/CDN, R2 off-site backups, Tailscale admin access, kind/k3s experiment, gRPC decision, Unleash flags).

### Fixed

- T-021 (2026-12-29): `wallet_ledger_dedup_trigger()` no longer swallows duplicates — the T-020 trigger used `ON CONFLICT (reference_id, transaction_type) DO NOTHING`, so a duplicate ledger INSERT was **committed** (verified live on postgres:16: two DEBIT rows / sum −1000 for one `job_id`, i.e. double spend; the T-020 CHANGELOG claim "unique constraints prevent duplicate DEBIT/REFUND per job_id" was incorrect — only the dedup table's own PK was unique). Fix (in-place in migration `20261229000004`, pre-release/same-cycle, rollback note in ADR 006 §3): drop the `ON CONFLICT` clause so the dedup PK violation (23505) aborts the ledger INSERT. Regression-test-first: `ledger_dedup.rs` rejection scenarios FAILED before the fix (4/5), 7/7 PASS after. Refs T-021, ADR 006.

### Notes

- No application code exists yet. Implementation begins per [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md) Phase 1.
- Version `0.0.0` until first release; the first tagged release will be recorded here with date and scope.

<!--
Rules for future entries:
- One "## [x.y.z] - YYYY-MM-DD" section per release; Unreleased accumulates between releases.
- Categories: Added / Changed / Deprecated / Removed / Fixed / Security / Docs.
- Every entry references the task ID from TASKS.md and/or the PR/commit.
- Never write an entry for work without implementation evidence.
-->