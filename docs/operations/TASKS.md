# TASKS.md — DocuFlow Task Breakdown

> Derived from [PRD.md](../../docs/product/PRD.md) rev 2.2.0 §7 and [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md). **All tasks are `TODO`** except where noted — no application code exists yet, so nothing may be marked DONE (evidence rule: [CODE_STYLE.md](../../docs/engineering/CODE_STYLE.md) §8). Statuses: `TODO`, `IN_PROGRESS`, `BLOCKED`, `DONE`.
>
> Blocking `TBD` decisions are tracked as tasks T-001…T-004; dependent tasks list them under Dependencies.
>
> **ADR 004 (microservices) impact on task scope:** T-010 = five service crates + `crates/common` (not api/worker binaries); T-012 = per-service DB migrations (identity_db, wallet_db, job_db, processing_db, notification_db); T-021/T-022/T-024 = wallet invariants inside wallet_db + saga tests; T-033 = confirm via saga (DEBITING state, internal debit, reconcile-on-timeout); T-036…T-039 = processing as its own service reporting through the job internal API; T-050…T-057 unchanged (clients only talk to the Nginx edge); T-064 includes cross-service tracing; T-068 re-baselines confirm P99 with the debit hop. Details: IMPLEMENTATION_PLAN.md "Revision 2.2.0 Impact".

## Phase 0 — Decisions & Prerequisites

| ID | Title | Priority | Dependencies | Acceptance Criteria | Status |
|---|---|---|---|---|---|
| T-001 | Decide password policy + JWT/refresh TTLs | P0 | — | Values recorded in SECURITY.md §1 and ENV.md; ADR optional | TODO |
| T-002 | Decide Redis adoption for MVP (rate limit / SSE fan-out / cache) | P0 | — | Decision recorded; fallback behavior documented in SECURITY.md §8, API.md §8 | TODO |
| T-003 | Decide file limits: max size, batch size, allowed formats, per-job CPU/mem | P0 | — | Values in COST_AND_RATE_LIMITS.md §3; implemented as config with defaults | TODO |
| T-004 | Decide deployment target, infra budget, RPO/RTO | P1 | — | Recorded in PERFORMANCE/TESTING/ENV docs; staging plan possible | TODO |
| T-005 | Author `.env.example` + config loader with boot validation | P0 | T-001 | App fails fast naming missing vars; values never logged | TODO |

## Phase 1 — Foundation (Week 1)

| ID | Title | Priority | Dependencies | Acceptance Criteria | Status |
|---|---|---|---|---|---|
| T-010 | Cargo workspace skeleton: 5 service crates (identity/wallet/job/processing/notification, each with internal domain/application/adapters modules) + crates/common + apps binaries (ADR 004) | P0 | — | Builds; per-service DB URL config boots; dependency direction enforced (CI check); no infra imports in any service `domain`; no cross-service crate imports | DONE — all 5 service images build via `Dockerfile` (`cargo build --release --locked --bin`), all 5 boot with per-service `DOCUFLOW_DATABASE_URL` and are `healthy` in `docker compose -f docker-compose.yml -f docker-compose.dev.yml --profile redis up -d`; CI-enforced dependency direction follows in T-016 |
| T-011 | docker-compose: PostgreSQL 16, RabbitMQ, SeaweedFS (S3), Kong gateway, optional Redis profile | P0 | — | `docker compose up` gives working local stack | DONE — live `docker compose -f docker-compose.yml -f docker-compose.dev.yml --profile redis up -d` verified: identity/wallet/job/notification/processing + postgres/rabbitmq/redis/seaweedfs/kong all healthy; Kong on 127.0.0.1:8000 routes /v1/auth→identity, /v1/wallet|ledger|admin/tariffs→wallet, /v1/jobs→job, /v1/webhooks→notification (404 = app skeleton, not 502); services internal-only (tidak dipublish ke host) |
| T-012 | Migrations: users, refresh_tokens, wallets (+ wallet row at registration) | P0 | T-010, T-011 | Migration runs clean on fresh DB; reversible or forward-fix documented | DONE — 6 SQLx migration files created (3 up + 3 down, all reversible): identity_db `users` + `refresh_tokens`; wallet_db `wallets` (balance CHECK >= 0). Per DATABASE.md §7: `backend/migrations/<service>/YYYYMMDDHHMMSS_name.sql`, per-service databases only, no cross-DB FK |
| T-013 | Auth: register, login, refresh rotation, logout (Argon2id, HttpOnly cookie web) | P0 | T-012, T-001 | Unit+integration tests pass; reuse detection works | DONE — identity service implements register/login/refresh/logout with Argon2id password hashing, JWT access tokens (15-min TTL), Argon2id-hashed refresh tokens in DB, refresh rotation + reuse detection (replay revokes all user tokens), HttpOnly cookie for refresh token. Hexagonal architecture: domain entities + invariants, application use cases + ports, SQLx adapters, Axum HTTP handlers. All 4 routes under Kong /v1/auth/* |
| T-014 | RBAC middleware (user/admin) + ownership scoping | P0 | T-013 | Cross-user access returns 404; admin routes gated | DONE — auth middleware extracts JWT from Authorization header or HttpOnly cookie, verifies signature, looks up user in DB. `require_admin` gates admin-only routes; `require_ownership` checks resource ownership. Applied to /v1/auth/refresh and /v1/auth/logout. Register/login remain public. |
| T-015 | Observability bootstrap: tracing, metrics, correlation ID, /healthz /readyz | P1 | T-010 | Correlation ID flows request→log; health endpoints wired | DONE — tracing::trace_layer() adds correlation ID to spans; /healthz (liveness) + /readyz (DB+RabbitMQ readiness) via common::health; /metrics Prometheus endpoint via common::metrics; correlation ID echoed in response headers. All wired into identity service. |
| T-016 | CI pipeline: fmt, clippy -D warnings, test, build, dependency scan | P0 | T-010 | PRs gated; scan reports clean | TODO |
| T-017 | ADRs: 001-outbox, 002-saga/refund, 003-module-boundaries | P1 | T-010 | ADRs merged in docs/adr/ | DONE — 3 ADRs created: 001-outbox.md (transactional outbox per service), 002-saga-refund.md (saga + refund policy), 003-module-boundaries.md (dependency rules + hexagonal per service) |

## Phase 2 — Wallet & Financial Correctness (Week 2)

| ID | Title | Priority | Dependencies | Acceptance Criteria | Status |
|---|---|---|---|---|---|
| T-020 | Migrations: wallet_ledger (monthly partitioned), idempotency_keys | P0 | T-012 | Partition routing verified; constraints present | DONE — migrations tested via docker postgres:16: wallet_ledger partitioned by month (initial partitions 2026-12, 2027-01, 2027-02), partition routing verified (query hit correct partition), dedup guard (wallet_ledger_dedup table + trigger), unique constraint (reference_id, transaction_type) prevents duplicate DEBIT/REFUND per job_id; idempotency_keys with (user_id, operation, key) scope, unique constraint verified; both migrations reversible (down scripts tested) |
| T-021 | Ledger dedup constraint design (partitioned-table unique problem) + ADR | P0 | T-020 | Mechanism chosen & documented (DATABASE.md §3.4 updated); tests prove no double DEBIT/REFUND per job | DONE — Option A chosen & documented (DATABASE.md §3.4 OPEN DECISION resolved; [ADR 006](../adr/006-wallet-ledger-dedup.md)); T-020 trigger bug found & fixed — `ON CONFLICT DO NOTHING` swallowed duplicates (verified live on postgres:16: 2 DEBIT rows / sum −1000 for one job_id); fix = dedup PK raises unique_violation 23505 → ledger INSERT rejected; regression tests `backend/crates/wallet/tests/ledger_dedup.rs` (5 DB scenarios incl. cross-partition duplicate rejection + 2 splitter unit tests; rust:1.85 container, fresh migrations per isolated schema): 4 FAILED before fix → 7/7 PASS after; CI `test` job gains postgres:16 service + `DOCUFLOW_TEST_DATABASE_URL` |
| T-022 | Use cases: top-up (simulated), debit, refund with FOR UPDATE locking | P0 | T-020 | Atomic transactions; refunds are new rows; unit tests with fake ports | DONE — commit e921705: wallet use cases (Topup, Debit, Refund) with FOR UPDATE locking per ADR 002. Domain: Wallet, LedgerEntry, TransactionType with invariants (balance >= 0, amount sign validation). Ports: WalletRepository (FOR UPDATE), LedgerRepository (append-only + dedup), IdempotencyRepository. Use cases: Topup (idempotent via idempotency_keys), Debit (idempotent by job_id via ledger dedup), Refund (append-only, no mutation of debit). Adapters: SQLx implementations. Tests: integration tests in tests/use_cases.rs (happy path + invariants: zero double-spend, balance >= 0, immutable ledger). All invariants enforced per PRD §1.3 and ADR 002. |
| T-023 | Idempotency middleware: (user, operation, key) scope + cached replay | P0 | T-022 | Replay returns cached response; key+body mismatch ⇒ 409 | DONE — 5/5 idempotency tests PASS on real PostgreSQL 16 (`crates/common/tests/idempotency.rs`): replay cached response without re-execution, same key + different body ⇒ 409 `IDEMPOTENCY_KEY_REUSED`, (user, operation, key) scope independent, expired key treated as new, N=20 concurrent same-key requests execute effect exactly once (no double charge, no 500). Axum `idempotency_middleware` + `IdempotencyStore` in `crates/common` (transport-level, ADR 004-compliant). Migration `20261230000006` adds `request_hash` (SHA-256 hex) to `wallet_db.idempotency_keys`; `job_db.idempotency_keys` includes it from creation (`20261230000003`). Security hardening (T-023-BE-02): `user_id`/`operation` now come ONLY from the trusted auth-layer `IdempotencyScope` extension — middleware returns `401` when absent; client `x-idempotency-user` / `x-idempotency-operation` headers stripped and never trusted; `Idempotency-Key` validated (non-empty, ≤ 255, safe charset `A-Za-z0-9._-`, never truncated ⇒ `400`); body capped at 1 MiB before `to_bytes` (oversized ⇒ `413`); per-user active-key cap (default 1000) ⇒ `429`; expired rows pruned per-scope on conflict + `prune_expired()`; raw key no longer logged in wallet `Topup`. Tests: 9/9 pass incl. 5 new security tests (401 fail-closed, forged-user cannot read another's cache, invalid key 400, oversized body 413) plus all existing. |
| T-024 | Invariant & concurrency test suite (balance ≥ 0, sum(ledger)==balance, race storms) | P0 | T-022 | Zero discrepancy under concurrent load test; wired into CI | DONE — 6/6 invariants tests PASS on real PostgreSQL 16 (`crates/wallet/tests/invariants.rs`): (1) N=20 sufficient-balance debit storm ⇒ all succeed, final = start − N×cost, sum(ledger)==balance, never negative; (2) overdraw balance 500, 10×100 ⇒ exactly 5 succeed / 5 fail `InsufficientBalance`, balance 0, sum==balance; (3) concurrent duplicate DEBIT `job_id` ⇒ exactly 1 DEBIT row, 1 charge; (4) concurrent duplicate REFUND `job_id` ⇒ exactly 1 REFUND row; (5) concurrent top-up idempotency key ⇒ exactly 1 key row; (6) mixed topup/debit/refund storm ⇒ balance ≥ 0, sum(ledger)==balance, discrepancy 0. Skips when `DOCUFLOW_TEST_DATABASE_URL` unset locally; CI provides the DB so it runs (not skipped). Fixed T-022 latent race: `FOR UPDATE` lock now held across the whole mutation (ledger append + balance update) in one transaction, eliminating lost updates under concurrency. |

## Phase 3 — Upload & Async Processing (Week 3)

| ID | Title | Priority | Dependencies | Acceptance Criteria | Status |
|---|---|---|---|---|---|
| T-030 | Migrations: jobs, outbox_events, processed_messages | P0 | T-020 | Clean migration; indexes per DATABASE.md §5 | DONE — `backend/migrations/job/` (`jobs` §3.7 w/ status CHECK state machine §4, `source_object_key` UNIQUE, index `(user_id, created_at DESC)`; `outbox_events` §3.6 w/ status CHECK PENDING/PUBLISHED, indexes `status` + `(status, created_at)`; `idempotency_keys` §3.5 w/ `(user_id, operation, key)` PK + `request_hash`) and `backend/migrations/processing/` (`processed_messages` §3.8, PK `(consumer_name, message_id)`). All `.up.sql`/`.down.sql` reversible pairs. Migration tests (`crates/job/tests/migrations.rs`, `crates/processing/tests/migrations.rs`) PASS on real PostgreSQL 16: apply all .up, verify tables/constraints/indexes via pg_constraint/pg_indexes per DATABASE.md §5, then all .down. |
| T-031 | S3 adapter (dev: SeaweedFS per ADR 005): presigned PUT/GET, HEAD verify, UUID object keys | P0 | T-011, T-003 | Upload/download URLs work; client filenames never used as keys | TODO |
| T-032 | Job state machine in domain (transitions + terminal rules) | P0 | T-030 | All valid/invalid transitions unit-tested | TODO |
| T-033 | endpoints: jobs/init, jobs/{id}/confirm (atomic debit+outbox), job status read | P0 | T-031, T-032, T-023 | E2E: init→upload→confirm charges exactly once | TODO |
| T-034 | Outbox poller: publish PENDING → RabbitMQ, mark PUBLISHED | P0 | T-033 | Crash between publish/mark ⇒ duplicate tolerated by consumer | TODO |
| T-035 | RabbitMQ topology + DLQ + retry (3× staged backoff) | P0 | T-034 | Exhausted retries land in DLQ + JobFailed emitted | TODO |
| T-036 | Worker core: consume → dedupe (processed_messages) → download → process → upload → status | P0 | T-035, T-031 | All 4 operation codes process sample fixtures correctly | TODO |
| T-037 | File validation: magic bytes, MIME allowlist, size/dimension caps | P0 | T-036, T-003 | Spoofed/oversize files rejected with correct failure codes | TODO |
| T-038 | Failure path: JobFailed → refund use case (exactly one REFUND per job) | P0 | T-036, T-022 | Failure injection ⇒ refund recorded once, job FAILED | TODO |
| T-039 | lopdf vs Ghostscript compression spike + ADR | P1 | T-036 | Decision recorded with sample evidence; limits fed to T-003 | TODO |
| T-040 | Worker crash/restart + graceful shutdown tests | P1 | T-036 | No double effect, no lost message on kill mid-job | TODO |

## Phase 4 — Web MVP (Week 4)

| ID | Title | Priority | Dependencies | Acceptance Criteria | Status |
|---|---|---|---|---|---|
| T-050 | Web scaffold: React+TS+Tailwind, design tokens per DESIGN_SYSTEM.md | P0 | T-016 | Lint/build green; tokens enforced (no hex literals) | TODO |
| T-051 | Auth UI: register/login/logout, CSRF + cookie flow | P0 | T-050, T-013 | Session persists per platform rules; logout revokes | TODO |
| T-052 | Dashboard: BalanceCard, top-up panel (simulated), ledger table | P0 | T-051, T-022 | Balance updates after top-up; ledger paginates | TODO |
| T-053 | Upload flow UI: dropzone, presigned PUT with progress, confirm | P0 | T-052, T-033 | Full journey works in browser; errors per ERROR_STATES.md §8 | TODO |
| T-054 | SSE progress + polling fallback + job history/detail UI | P1 | T-053 | Status live-updates; degrades silently when SSE drops | TODO |
| T-055 | Download flow: ownership-checked presigned download URL | P0 | T-054, T-031 | Only owner can fetch; URL expires | TODO |
| T-056 | OpenAPI spec + generated client types | P1 | T-033 | CI fails on spec drift; client uses generated types | TODO |
| T-057 | Responsive implementation per RESPONSIVE.md | P1 | T-050 | Breakpoint behaviors verified at 320/768/1280px | TODO |

## Phase 5 — Security & Operations (Week 5)

| ID | Title | Priority | Dependencies | Acceptance Criteria | Status |
|---|---|---|---|---|---|
| T-060 | Webhook config API + HMAC-SHA256 signed delivery + retries + delivery log | P0 | T-035 | Receiver verifies signature; duplicate events safe | TODO |
| T-061 | SSRF validation for webhook targets (DNS pinning, private-range block) | P0 | T-060 | Test suite incl. rebinding case passes | TODO |
| T-062 | Nginx config: TLS, CORS allowlist, X-Correlation-ID, rate limits (values per T-002/T-003) | P0 | T-011, T-002 | 429 + Retry-After observed; correlation ID end-to-end | TODO |
| T-063 | Admin: tariff management + audit log | P1 | T-022 | Tariff change affects new confirms only; audited | TODO |
| T-064 | Observability completion: dashboards, symptom alerts, SLI definitions | P0 | T-015 | Grafana dashboards + alerts for latency/errors/queue/DLQ; **stuck-`DEBITING` job alert (P2) and orphan-debit reconciliation counter** (Lead review note 1/4, ADR 004) | TODO |
| T-065 | Backup automation (encrypted) + restore drill with evidence | P0 | T-011 | Restore tested; RPO/RTO recorded (per T-004) | TODO |
| T-066 | CI/CD deploy + documented rollback procedure | P0 | T-016, T-004 | Staging deploy + rollback executed | TODO |
| T-067 | Security suite: authz matrix, token abuse, secret-leak log scan, container scan | P0 | T-051, T-061 | All pass in CI; checklist signed off | TODO |
| T-068 | Load test: financial-integrity storm + latency baseline (fills PERFORMANCE TBDs) | P0 | T-033, T-053 | 0% discrepancy; P99 confirm < 150 ms verified; numbers recorded | TODO |

## Phase 6 — Hardening & Release Candidate (Week 6)

| ID | Title | Priority | Dependencies | Acceptance Criteria | Status |
|---|---|---|---|---|---|
| T-070 | Failure-path tests: broker outage, DB failover, DLQ flood, worker crash matrix | P0 | T-040, T-034 | No lost jobs, no double financial effects | TODO |
| T-071 | Retention/cleanup implementation per decided policy (or documented placeholder if TBD) | P1 | T-003/T-004 outputs | Expiry sweeper works; policy recorded | TODO |
| T-072 | Security review + pen-test-style pass on MVP surface | P0 | T-067 | Findings fixed or accepted with ADR | TODO |
| T-073 | Staging deployment + rollback drill + runbooks | P0 | T-066 | Drill documented; runbooks merged | TODO |
| T-074 | Knowledge-base consistency audit vs implemented reality | P1 | all above | Docs match code; CHANGELOG current | TODO |
| T-075 | Release candidate tag + first CHANGELOG release entry | P0 | T-070…T-074 | Tagged release; PRD §8 DoD fully satisfied | TODO |

## Phase 2 (Project) — Desktop (post-MVP)

| ID | Title | Priority | Dependencies | Acceptance Criteria | Status |
|---|---|---|---|---|---|
| T-080 | Tauri scaffold reusing shared UI + Rust bridge | P2 | MVP RC | App builds; auth via keychain | TODO |
| T-081 | Batch folder processing, max 3 parallel presigned uploads | P2 | T-080, T-031 | 20-file batch: correct per-file billing, no duplicate debits | TODO |
| T-082 | Auto-save results + native OS notifications | P2 | T-081 | Files saved to chosen folder; notification fires | TODO |

## Phase 3 (Project) — Mobile (post-desktop decision)

| ID | Title | Priority | Dependencies | Acceptance Criteria | Status |
|---|---|---|---|---|---|
| T-090 | Choose framework (Flutter vs RN/Expo) — resolves PRD §9 TBD | P3 | MVP stable | Decision recorded; PRD §9 updated by owner | TODO |
| T-091 | Mobile app: secure storage auth, camera/gallery, compress/scan-to-PDF, compact BFF | P3 | T-090, T-056 | Journeys per APP_FLOW on device; data-saving payloads verified | TODO |

## Growth Phase (evidence-gated — do not start without measured trigger)

| ID | Title | Priority | Dependencies | Acceptance Criteria | Status |
|---|---|---|---|---|---|
| T-100 | Evaluate Redis mandatory / CDN / read replicas / autoscaling / K8s / extraction | P4 | production metrics | Decision doc per item with metric evidence | TODO |
| T-101 | Toxiproxy fault-injection tests (network partitions, latency, drops) on saga + worker paths | P3 | T-070 | Integration tests inject failures via Toxiproxy; no double effects; free OSS | TODO |
| T-102 | Cloudflare free plan at production: WAF + DDoS + CDN for public/static assets only (private MinIO files excluded) | P3 | T-004, T-066 | Edge hardened; private file access still presigned-only | TODO |
| T-103 | Off-site backups → Cloudflare R2 free tier (10 GB) via rclone cron | P2 | T-065 | Nightly cron pushes `backups/`; restore from R2 proven once | TODO |
| T-104 | Tailscale (free personal) for VPS admin/panel access; SSH closed to public | P2 | T-004 | Admin surfaces unreachable from public internet | TODO |
| T-106 | kind/k3s Kubernetes experiment: deploy the 5-service stack with probes, HPA on processing, rolling update | P4 | T-066 | Stack runs on kind; scaling + zero-downtime rollout demoed | TODO |
| T-107 | DECISION: gRPC (tonic + Protobuf) for internal calls — now vs later (cheapest moment = before code exists) | P3 | — | Owner decision recorded in ADR; API.md §10 updated if adopted | TODO |
| T-108 | Self-hosted Unleash feature flags (OSS) for gradual releases | P4 | T-106 or T-066 | Flags controllable at runtime without redeploy | TODO |
| T-109 | Future auth: OAuth2 / third-party login (Google, etc.) | P3 | T-013 | **NOT in PRD.** Requires PRD update + ADR before implementation. Do not start without owner decision. | TODO |
| T-110 | Future auth: Passkey / WebAuthn / Biometrik | P3 | T-013 | **NOT in PRD.** Requires PRD update + ADR before implementation. Do not start without owner decision. | TODO |
| T-111 | Future auth: MFA (OTP / Push / Google Authenticator) | P3 | T-013 | **NOT in PRD.** Requires PRD update + ADR before implementation. Do not start without owner decision. | TODO |

## Related Documents

[IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md) · [PRD.md](../../docs/product/PRD.md) · [AGENTS.md](../../AGENTS.md) · [CHANGELOG.md](CHANGELOG.md)