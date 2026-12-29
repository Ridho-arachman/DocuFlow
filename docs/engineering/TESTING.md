# TESTING.md — DocuFlow Test Strategy

> Test obligations derive from [PRD.md](../../docs/product/PRD.md) §6.1 (Testing row), §6.4, §8. Financial-integrity tests are the highest priority: PRD §1.3 requires 0% balance discrepancy under load.

## 1. Test Pyramid & Tooling

| Level | Scope | Tooling **[Recommendation]** |
|---|---|---|
| Unit | domain rules, use cases with mock ports, state machine | `cargo test`, `mockall` or hand-rolled fakes |
| Integration | adapters vs real PostgreSQL/RabbitMQ/MinIO in containers | `sqlx` + testcontainers / docker-compose test profile |
| Contract | API ↔ client expectations; **service ↔ service (rev 2.2.0)** | OpenAPI spec tests; consumer-driven checks for webhook payload shape; **internal API contracts (API.md §10) tested on both sides: wallet `/internal/debit|refund|debits/{id}|tariffs`, job `/internal/jobs/*`** |
| E2E | full journey via HTTP + real worker | Rust integration tests or Playwright for web UI flows |
| Load/failure | invariants under concurrency & chaos | `k6`/`oha` for API; scripted failure injection for worker/broker/DB |

CI runs unit + integration on every PR; E2E + load on merge to main / nightly.

## 2. Unit Testing

- **Domain:** job status transitions (every valid + every invalid edge from [DATABASE.md](../../docs/architecture/DATABASE.md) §4), tariff/cost calculation, credit arithmetic (signed amounts), validation rules.
- **Application use cases:** debit/top-up/refund with fake ports — assert ledger entries written, idempotency replay behavior, refund creates new row (never mutates debit).
- Pure functions only; no I/O. Domain tests must run without containers.

## 3. Integration Testing (database)

- Real PostgreSQL 16 container; migrations applied fresh per run.
- DB integration tests read `DOCUFLOW_TEST_DATABASE_URL` (PostgreSQL 16) and **skip when unset**, so unit-only runs stay green; CI provides the service in the `test` job (T-021). First suite: `backend/crates/wallet/tests/ledger_dedup.rs` — dedup-guard rejection of duplicate DEBIT/REFUND per job, incl. duplicates landing in a different monthly partition (T-021, ADR 006).
- Cover: pessimistic locking under concurrent debit (N goroutines/tasks racing on one wallet — final balance must equal start − N×cost, never negative), idempotency key replay, outbox insert+publish atomicity, partition routing of `wallet_ledger`, unique-reference constraint rejection of duplicate DEBIT/REFUND per job.
- Invariant assertions after every financial scenario: `balance >= 0` and `sum(ledger) == balance`.

## 4. API Testing

- Every endpoint: happy path, auth failures (401/403 matrix incl. cross-user access → 404), validation failures (422 field details), idempotent replay (same key ⇒ cached response; same key + different body ⇒ conflict), rate-limit response shape.
- Error codes asserted against the catalog in [ERROR_STATES.md](ERROR_STATES.md) — codes are contract (no drift).
- BFF variants: `/v1/web/*` vs `/v1/mobile/*` compact payload check.

## 4b. Saga & Cross-Service Tests (rev 2.2.0 — ADR 004)

The money path now spans job-service → wallet-service. Required scenarios (failure injection on the internal HTTP hop):

1. Debit succeeds → job reaches `QUEUED`, outbox `JobCreated` published exactly once in effect.
2. Debit rejected (insufficient) → job `FAILED(INSUFFICIENT_BALANCE)`, **no** ledger row, no refund.
3. Debit **timeout/unknown** → job retries with same `job_id` key → reconciles via `GET /internal/debits/{job_id}` → ends `QUEUED` or `FAILED`; never double-debited.
3b. **Crash-restart (Lead note 1):** kill job-service after wallet debit succeeds but before `QUEUED`+outbox write → restart → startup sweep finds the `DEBITING` job → reconciles to `QUEUED` (attach) or refunds; no debit ever exists without a `DEBITING` job record (ordering rule, ARCHITECTURE.md §5).
4. Debit OK but enqueue path broken → compensating refund executes exactly once (`REFUND` unique per `job_id`).
5. `job.failed` → refund → webhook event chain; duplicate `job.failed` delivery causes no second refund.
6. Wallet down during confirm → job stays `DEBITING` (alertable), resolves after wallet recovery; no lost credits.
7. Invariant suite (DATABASE.md §8) runs against wallet_db with concurrent saga storms — 0% discrepancy (PRD §1.3).

## 5. Worker Testing

- Dedup: same `message_id` delivered twice ⇒ one effect (assert via `processed_messages` + single ledger debit).
- Retry: transient failure → 3 attempts with backoff → success; persistent failure → DLQ + `JobFailed` + exactly one REFUND.
- Crash safety: kill worker mid-processing → message requeued/acked correctly on restart → no double debit, no lost job.
- Resource limits: oversize/decoy file (magic-byte mismatch, huge dimensions) rejected without OOM.
- Graceful shutdown: in-flight job completes; unacked messages redelivered.

## 6. End-to-End Tests

Golden journeys (mirror [APP_FLOW.md](../../docs/product/APP_FLOW.md):
1. Register → top-up (simulated) → init → upload → confirm → worker processes → download result. One test per operation code (`IMG_TO_WEBP`, `IMG_RESIZE`, `PDF_COMPRESS`, `PDF_MERGE`).
2. Insufficient balance → 402 → top-up → retry succeeds.
3. Expired presign → EXPIRED → re-init.
4. Webhook receiver (test server) gets signed event; tampered signature rejected; duplicate event handled idempotently.

## 7. Security Testing (pre-launch gate, PRD §6.2)

- Authz matrix test: user A cannot read/act on user B's jobs, wallet, ledger, webhooks; non-admin cannot hit `/v1/admin/*`.
- SSRF suite: webhook URL to localhost/private ranges/metadata endpoint/link-local rejected; DNS rebinding case.
- Token tests: expired/revoked/reused refresh token; reuse revokes family.
- Upload tests: magic-byte spoofing, path-traversal filenames, oversize objects.
- Secret-leak scan: log output of full E2E run contains no tokens, presigned URLs, hashes, file content.
- Dependency + container scanning in CI (tooling per [TRD.md](../../docs/architecture/TRD.md) §8).

## 8. Performance & Load Testing

- Financial integrity load test: high-concurrency confirm/top-up — 0% discrepancy (PRD §1.3) — this is a **correctness** load test, run before paid users.
- Latency baseline: confirm endpoint P99 < 150 ms target (PRD §1.3); queue throughput and worker concurrency baselines feed [PERFORMANCE.md](PERFORMANCE.md) TBDs.
- Soak: sustained queue load to observe queue depth/oldest-message-age behavior and DLQ rate.

## 9. Fixtures & Test Data

- **Fixtures repo layout** `backend/tests/fixtures/`: small valid PNG/JPG/PDF per operation, one large-ish file (~limit), one corrupt file per type, one magic-byte-spoofed file, one multi-page PDF for merge.
- Seed users: `user_alice` (balance), `user_bob` (balance), `admin`; deterministic tariffs.
- Test isolation: truncate/rollback per test or fresh container per suite; no shared mutable state; no tests hitting production-like data.
- Time: injectable clock port for expiry/TTL tests (presign expiry, idempotency TTL, token expiry).

## 10. Coverage Expectations

- No numeric coverage gate invented by this doc (PRD sets none) — **TBD**; **[Recommendation]**: require coverage on `application` and `domain` crates ≥ 80% lines, financial paths 100% branch-covered by named tests, enforced via `cargo llvm-cov` report (threshold decision in Week 1).
- Every bug fix ships with a regression test reproducing the bug first.

## 11. CI Requirements

Pipeline stages (all PRs): `fmt` → `clippy -D warnings` → `unit` → `integration (compose services)` → `build` → `scan`.
Merge gate adds: E2E golden journeys + security suite.
Nightly: load/soak + backup-restore drill script.
CI must fail on: layer violation (domain infra import), missing migration for schema change, secret detected in diff, flaky-quarantined test exceeding quarantine budget.

## 12. Related Documents

[PRD.md](../../docs/product/PRD.md) · [ARCHITECTURE.md](../../docs/architecture/ARCHITECTURE.md) · [DATABASE.md](../../docs/architecture/DATABASE.md) · [API.md](../../docs/architecture/API.md) · [ERROR_STATES.md](ERROR_STATES.md) · [PERFORMANCE.md](PERFORMANCE.md) · [SECURITY.md](SECURITY.md)