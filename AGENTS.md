# AGENTS.md — DocuFlow Agent Knowledge Base (Entry Point)

**Read this file first. It is the central index for every AI coding agent (and human) working on DocuFlow.**

## 1. Project Overview

DocuFlow is a prepaid-credit (pay-as-you-go) SaaS for asynchronous document & media processing: image conversion/compression (WebP, resize) and PDF compress/merge, served to Web (MVP), Desktop (Tauri, Phase 2), and Mobile (Phase 3) clients.

- **Stack:** Rust (Axum, SQLx, Tokio, AWS SDK/S3, OpenTelemetry) · PostgreSQL 16 · RabbitMQ · S3-compatible object storage (dev: SeaweedFS — [ADR 005](docs/adr/005-s3-seaweedfs-dev-storage.md); PRD's "MinIO" image is discontinued) · Redis (optional/conditional) · Nginx · Prometheus/Grafana/Jaeger · React+TypeScript+Tailwind.
- **Architecture:** **Microservices with database per service** (owner decision 2026-12-24 — [ADR 004](docs/adr/004-microservices-architecture.md); PRD rev 2.2.0) — five services (`identity`, `wallet`, `job`, `processing`, `notification`) + Nginx edge, one Cargo workspace, no shared domains. Hexagonal/Ports & Adapters applies **within each service**. Supersedes the v2.1.0 Modular Monolith decision.
- **Core invariants:** zero double-spending, balance never negative, immutable append-only ledger, refunds as compensating ledger rows, at-least-once messaging with idempotent consumers — money-path consistency is now **saga + reconciliation** (ARCHITECTURE.md §5) with hard invariants kept inside wallet_db.
- **Current status:** knowledge base + ADR 004 + dev Docker stack (root) done. Backend **skeleton (T-010)** builds and boots: all 5 service images + Kong API gateway + PostgreSQL + RabbitMQ + Redis + SeaweedFS are `healthy` under `docker compose -f docker-compose.yml -f docker-compose.dev.yml --profile redis up -d --build`. Kong exposed on `127.0.0.1:8000` routing `/v1/*` per service; services internal-only (tidak dipublish ke host). **No business logic implemented yet** — implementation starts at [IMPLEMENTATION_PLAN.md](docs/operations/IMPLEMENTATION_PLAN.md) Phase 1 (tasks in [TASKS.md](docs/operations/TASKS.md)); first code tasks are T-012 (migrations) / T-013 (auth).

## 2. Source-of-Truth Hierarchy

When documents disagree, higher priority wins:

1. **[PRD.md](docs/product/PRD.md)** — product requirements, business rules, stack, SLOs. **Never modify it unless explicitly instructed.**
2. **This knowledge base** (docs below) — implementation-level rules derived from the PRD. Items marked **[Recommendation]** or `TBD` are not confirmed requirements.
3. **Actual code + migrations** — reflect reality; if code and docs disagree, report the discrepancy, do not silently pick a side.
4. **Your training data / general best practice** — lowest. Never overrides 1–3.

Rules:
- Do not invent features, tariffs, limits, or historical changes.
- Missing information is marked `TBD` / `OPEN DECISION` — respect those markers; do not fill them with guesses in code.
- If you find a PRD inconsistency or a doc/code conflict, **document it and surface it**, do not silently resolve.

## 3. Documentation Map & Loading Guide

Load **only** the documents relevant to your task. Do not read the whole knowledge base per task.

| Task type | Read (in order) |
|---|---|
| Any task | this file + [TASKS.md](docs/operations/TASKS.md) (find your task ID) |
| Backend feature (general) | [ARCHITECTURE.md](docs/architecture/ARCHITECTURE.md), [TRD.md](docs/architecture/TRD.md), [CODE_STYLE.md](docs/engineering/CODE_STYLE.md) |
| Database / migration change | [DATABASE.md](docs/architecture/DATABASE.md), [SECURITY.md](docs/engineering/SECURITY.md), [TESTING.md](docs/engineering/TESTING.md) |
| API endpoint change | [API.md](docs/architecture/API.md), [SECURITY.md](docs/engineering/SECURITY.md), [TESTING.md](docs/engineering/TESTING.md), [ERROR_STATES.md](docs/engineering/ERROR_STATES.md) |
| UI / frontend change | [DESIGN_SYSTEM.md](docs/product/DESIGN_SYSTEM.md), [APP_FLOW.md](docs/product/APP_FLOW.md), [RESPONSIVE.md](docs/engineering/RESPONSIVE.md) |
| File upload / processing / worker | [ARCHITECTURE.md](docs/architecture/ARCHITECTURE.md) §4–§7, [DATABASE.md](docs/architecture/DATABASE.md) §3.7–3.8, [PERFORMANCE.md](docs/engineering/PERFORMANCE.md), [ERROR_STATES.md](docs/engineering/ERROR_STATES.md) |
| Credit / wallet / ledger / top-up / saga | [ADR 004](docs/adr/004-microservices-architecture.md), [ARCHITECTURE.md](docs/architecture/ARCHITECTURE.md) §5, [PRD.md](docs/product/PRD.md) §4.1/§6.4, [DATABASE.md](docs/architecture/DATABASE.md) §3.3–3.6, [API.md](docs/architecture/API.md) §10, [SECURITY.md](docs/engineering/SECURITY.md), [COST_AND_RATE_LIMITS.md](docs/operations/COST_AND_RATE_LIMITS.md) |
| Auth / session / RBAC | [SECURITY.md](docs/engineering/SECURITY.md), [DATABASE.md](docs/architecture/DATABASE.md) §3.1–3.2, [APP_FLOW.md](docs/product/APP_FLOW.md) §2 |
| Webhooks / SSE / real-time | [API.md](docs/architecture/API.md) §8, [SECURITY.md](docs/engineering/SECURITY.md) §7, [ERROR_STATES.md](docs/engineering/ERROR_STATES.md) |
| Infra / deploy / env / secrets | [ENV.md](docs/engineering/ENV.md), [TRD.md](docs/architecture/TRD.md) §5–8, [SECURITY.md](docs/engineering/SECURITY.md) §9 |
| Testing / CI | [TESTING.md](docs/engineering/TESTING.md), [CODE_STYLE.md](docs/engineering/CODE_STYLE.md) §7 |
| Performance work | [PERFORMANCE.md](docs/engineering/PERFORMANCE.md), [COST_AND_RATE_LIMITS.md](docs/operations/COST_AND_RATE_LIMITS.md) |
| AI-related request | [PROMPT_ENGINEERING.md](docs/ai/PROMPT_ENGINEERING.md), [AI_EVALUATION_AND_BENCHMARKS.md](docs/ai/AI_EVALUATION_AND_BENCHMARKS.md), [MEMORY_AND_CONTEXT.md](docs/ai/MEMORY_AND_CONTEXT.md) — all currently `NOT_APPLICABLE`; refuse unapproved AI features |

Full directory: [PRD.md](docs/product/PRD.md) · [ARCHITECTURE.md](docs/architecture/ARCHITECTURE.md) · [TRD.md](docs/architecture/TRD.md) · [DATABASE.md](docs/architecture/DATABASE.md) · [API.md](docs/architecture/API.md) · [ADR 004](docs/adr/004-microservices-architecture.md) · [ARCH_COVERAGE.md](docs/operations/ARCH_COVERAGE.md) · [SECURITY.md](docs/engineering/SECURITY.md) · [CODE_STYLE.md](docs/engineering/CODE_STYLE.md) · [DESIGN_SYSTEM.md](docs/product/DESIGN_SYSTEM.md) · [APP_FLOW.md](docs/product/APP_FLOW.md) · [IMPLEMENTATION_PLAN.md](docs/operations/IMPLEMENTATION_PLAN.md) · [TESTING.md](docs/engineering/TESTING.md) · [RESPONSIVE.md](docs/engineering/RESPONSIVE.md) · [PERFORMANCE.md](docs/engineering/PERFORMANCE.md) · [ERROR_STATES.md](docs/engineering/ERROR_STATES.md) · [COST_AND_RATE_LIMITS.md](docs/operations/COST_AND_RATE_LIMITS.md) · [ENV.md](docs/engineering/ENV.md) · [CHANGELOG.md](docs/operations/CHANGELOG.md) · [TASKS.md](docs/operations/TASKS.md)

## 4. Task Execution Workflow

1. **Orient:** find the task in [TASKS.md](docs/operations/TASKS.md); check its Dependencies are DONE; read only the docs its task type requires (§3).
2. **Clarify TBDs:** if the task needs a `TBD` value (limits, TTLs, rates), either use the blocking decision task's outcome or stop and ask — do not guess financial/security values.
3. **Plan minimally:** smallest change that satisfies the acceptance criteria; identify every file/test/doc it touches.
4. **Implement** following [CODE_STYLE.md](docs/engineering/CODE_STYLE.md) and layer rules in [ARCHITECTURE.md](docs/architecture/ARCHITECTURE.md) §3.
5. **Test** per [TESTING.md](docs/engineering/TESTING.md): financial/auth/file-handling code requires tests in the same change. Run fmt/lint/test locally before committing.
6. **Update docs:** if behavior/config/schema changed, update the owning doc + [API.md](docs/architecture/API.md)/[DATABASE.md](docs/architecture/DATABASE.md)/[ENV.md](docs/engineering/ENV.md) as relevant; add [CHANGELOG.md](docs/operations/CHANGELOG.md) entry under Unreleased referencing the task ID.
7. **Record status:** set the task `IN_PROGRESS` while working, `DONE` only with evidence (code + passing tests), or `BLOCKED` with a reason.
8. **ADR:** architecture-affecting decisions get `docs/adr/NNN-title.md` (PRD §8 item 7).

## 5. Coding Rules (non-negotiable)

- Layer direction: `domain` ← `application` ← `adapters`/`apps`; domain has zero infrastructure imports.
- No business logic in HTTP handlers, SQL adapters, or queue consumers — use cases only.
- SQLx prepared statements only; no string-built SQL.
- Errors: typed enums → single mapping point to API codes in [ERROR_STATES.md](docs/engineering/ERROR_STATES.md); no `unwrap()` on request/message paths.
- Logs/metrics/traces: include correlation ID; **never** log tokens, passwords, presigned URLs, webhook secrets, or file content.
- No new dependency or infrastructure service without justification (PR/ADR).
- Config values (limits, TTLs, retries) come from env config per [ENV.md](docs/engineering/ENV.md), not hardcoded.

## 6. Architecture Restrictions (rev 2.2.0 — microservices per ADR 004)

- The five-service split is the decision — do not re-consolidate, add a sixth service, or split further without an ADR.
- **Database per service is absolute:** a service never reads/writes another service's tables, and no cross-DB joins. Data crosses boundaries only via internal APIs (API.md §10) or events (ARCHITECTURE.md §4.2).
- No shared business domain: `crates/common` holds transport types only; no crate may import another service's crate.
- Do not introduce Kafka/gRPC/CQRS/event sourcing/K8s/mTLS without measured triggers ([PRD.md](docs/product/PRD.md) §6.3 habits; ADR 004 defers mTLS).
- Do not process files inside HTTP requests; all processing goes through queue → processing service.
- Do not make core functionality depend on Redis before the PRD §9 decision.
- Money paths must follow the saga rules (idempotent by `job_id`, reconcile-on-timeout, refund-as-new-row) — never attempt cross-service "atomic" transactions; they do not exist.

## 7. Security Restrictions

- Never weaken: Argon2id hashing, refresh rotation/revocation, RBAC + ownership checks (404 for foreign resources), CORS allowlist, private buckets, presigned-only file access, SSRF validation, HMAC webhook signing, idempotency scoping.
- Never commit secrets; never add secrets to logs, errors, fixtures, or test data that could resemble real ones.
- Financial code paths (debit/refund/top-up/ledger) require tests proving invariants before merge.

## 8. Database Modification Rules

- Schema changes only via numbered SQLx migrations; one logical change per migration; document indexes with their serving query.
- `wallet_ledger` is append-only: no UPDATE/DELETE in application code; corrections are compensating rows.
- Never relax `balance >= 0`, unique idempotency scope `(user, operation, key)`, or ledger dedup constraints.
- Partitioned-table changes must respect that unique constraints include the partition key (DATABASE.md §3.4).
- Destructive migrations need expand/contract planning + rollback note.

## 9. API Modification Rules

- Additive changes OK in `/v1`; breaking changes require `/v2` + migration guide (API.md §9).
- New/changed endpoints: update API.md, error catalog (ERROR_STATES.md), OpenAPI spec, and client types in the same change.
- Financial endpoints require `Idempotency-Key`; keep mobile compact-payload contract stable.
- Error `code` strings are contract — never repurpose.

## 10. Testing Requirements

- Every change ships with tests appropriate to [TESTING.md](docs/engineering/TESTING.md): unit for domain/use cases, integration for DB/queue/storage adapters, E2E for journey changes.
- Bug fixes: failing regression test first.
- CI must stay green: fmt, clippy `-D warnings`, tests, scans.

## 11. Documentation Update Requirements

| You changed… | Update… |
|---|---|
| schema/migrations | DATABASE.md (+ migration) |
| endpoint/contract | API.md, ERROR_STATES.md, OpenAPI |
| env var | ENV.md + `.env.example` |
| architecture decision | ADR + ARCHITECTURE.md |
| UI tokens/components | DESIGN_SYSTEM.md |
| tariff/credit rule | PRD is source — flag it; then COST_AND_RATE_LIMITS.md |
| task completion | TASKS.md status + CHANGELOG.md |

## 12. Git Workflow

- Branch per task: `task/T-0xx-short-slug` (or `docs/…`, `fix/…`).
- Commits: imperative mood, reference task ID (`T-033: add jobs/confirm endpoint`), one logical change per commit.
- PRs: link task, list docs updated, include test evidence; review blockers in CODE_STYLE.md §7 apply.
- Never commit: `.env` with real secrets, large binaries, generated artifacts, commented-out code.
- Merge only with CI green and acceptance criteria met.

## 13. Definition of Done (per task)

A task is DONE only when all hold (project-level DoD: [PRD.md](docs/product/PRD.md) §8, [IMPLEMENTATION_PLAN.md](docs/operations/IMPLEMENTATION_PLAN.md):

1. Acceptance criteria from TASKS.md met; input validation covered.
2. Success, failure, timeout, retry, and duplicate paths tested per risk.
3. Financial operations preserve invariants with consistent ledger audit.
4. Observability context present; zero sensitive data in logs/metrics/traces.
5. Migration, config, API docs, rollback notes updated.
6. Private-file access verified; retention rules respected.
7. ADR written if architecture-affecting.
8. CHANGELOG entry added; TASKS.md status updated with evidence.

## 14. Quick Refusal Checklist

Reject or escalate requests that would: modify PRD.md unasked · add AI features · bypass idempotency/locking on money paths · make buckets public · log secrets · hardcode TBD business values · split the monolith without evidence · mark tasks DONE without evidence.