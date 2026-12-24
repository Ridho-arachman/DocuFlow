# CODE_STYLE.md — DocuFlow Code Conventions

> Scope: Rust backend, TypeScript/React clients, SQL migrations, deploy configs. Style rules below are **[Recommendation]** unless they restate a PRD constraint; they bind all human and AI-authored code. Deviations require a comment explaining why.

## 1. General Principles

1. Smallest change that fully solves the task; no speculative features, options, or "for later" abstractions.
2. Use what already exists in the codebase (helper, module, pattern) before adding anything new.
3. New dependency only with justification in the PR/AD; prefer std/platform and crates already in the workspace.
4. Deletion beats addition. Keep the module structure from [ARCHITECTURE.md](../../docs/architecture/ARCHITECTURE.md).
5. Comment only the *why* that code cannot show — one line. No commented-out dead code.

## 2. Rust Backend

### Formatting & linting
- `rustfmt` (default config) + `clippy` with `-D warnings` in CI. No `#[allow]` without a justifying comment.
- Errors: `thiserror` for library/application error enums, `anyhow` only in binaries/composition roots — **[Recommendation]**.
- Never `unwrap()`/`expect()` on paths reachable from requests or messages; `unwrap` in tests is fine.
- Async: Tokio; no blocking calls inside async fn (use `spawn_blocking` for CPU-bound image/PDF work — worker isolation).

### Naming
| Item | Convention | Example |
|---|---|---|
| Types/traits/enums | `PascalCase` | `JobStatus`, `WalletPort` |
| Functions/vars/modules | `snake_case` | `debit_credits` |
| Constants/statics | `SCREAMING_SNAKE_CASE` | `MAX_UPLOAD_BYTES` |
| Traits (ports) | noun or `…Port` suffix | `ObjectStoragePort` |
| Modules | match domain module names | `wallet`, `jobs`, `identity` |

### Layering rules (enforced in review)
- `domain/`: no `axum`, `sqlx`, `amqp`, `reqwest`, `tokio::net`, `aws_sdk` imports.
- `application/`: defines ports; orchestrates use cases; owns transaction boundaries; no HTTP/queue types in signatures.
- `adapters/`: implements ports; translation only — no business rules.
- `apps/`: wiring + transport handlers only.

### Error handling
- Domain/application errors are typed enums mapped to API codes in one place (adapter/handler layer). Error catalog: [ERROR_STATES.md](ERROR_STATES.md).
- Libraries return `Result`; composition roots decide process exit/retry. No `panic!` for expected conditions.

### Logging
- `tracing` with structured fields: `correlation_id`, `user_id` (never email in logs), `job_id`, `operation_code`. **Never** log: passwords, tokens, presigned URLs, webhook secrets, file bytes/content (PRD §8).
- Log levels: `error` = needs action; `warn` = degraded/retried; `info` = state transitions (job created/queued/succeeded/failed); `debug` = dev detail.

## 3. SQL & Migrations

- One migration = one logical change; numbered filenames per [DATABASE.md](../../docs/architecture/DATABASE.md) §7.
- Explicit column lists in queries; no `SELECT *` into structs.
- Money/credit values: `BIGINT` only; never float.
- Table/column names: `snake_case`, plural tables (`users`, `jobs`).

## 4. TypeScript / React Clients

- Strict TypeScript (`strict: true`); no `any` without a comment justifying it.
- Formatting: Prettier; linting: ESLint (react-hooks rules on). Shared config lives in `clients/web-desktop/` and is reused by the Tauri UI.
- Naming: components `PascalCase.tsx`; hooks `useX`; functions/vars `camelCase`; constants `SCREAMING_SNAKE_CASE`.
- State: server state via fetch/SSE + a lightweight cache convention; do not add Redux/Zustand before it's needed — **[Recommendation]**.
- All user-supplied strings escaped (XSS); no `dangerouslySetInnerHTML` without sanitization review.
- API types generated from the OpenAPI spec, not hand-copied — see [API.md](../../docs/architecture/API.md) §9.

## 5. Documentation Conventions

- Public functions/ports: doc comment with purpose + invariants when non-obvious.
- Architectural changes ⇒ ADR in `docs/adr/` (NNN-title.md) — PRD §8 item 7.
- User-visible/agent-visible behavior changes ⇒ update the owning doc (see [AGENTS.md](../../AGENTS.md) doc-ownership map) and add a [CHANGELOG.md](../../docs/operations/CHANGELOG.md) entry.

## 6. Dependency Management

- Rust: workspace `Cargo.toml` dependency table; versions pinned via `Cargo.lock` (committed). `cargo audit`/`cargo deny` in CI.
- JS: `package-lock.json` committed; `npm audit` (or equivalent) in CI; no new runtime dep for <50 lines of trivial logic.
- Every new dependency: name, purpose, maintenance status in the PR description.

## 7. Code Review Expectations (human or AI)

Blocking conditions:
1. Layer violation (domain→infra dependency, business logic in handler/adapter).
2. Financial-path change without invariant/idempotency test coverage.
3. Secret, token, or user file content in logs/errors.
4. Missing migration for schema change, or destructive migration without rollback plan.
5. New public API endpoint without error codes + docs update.
6. Unvalidated external input at a trust boundary.

## 8. Rules for AI-Generated Code

1. Read [AGENTS.md](../../AGENTS.md) first; load only the docs relevant to the task (loading guide there).
2. Match surrounding style; do not reformat untouched code.
3. Do not mark tasks DONE in [TASKS.md](../../docs/operations/TASKS.md) or write CHANGELOG "Released" entries without implementation evidence (tests passing, code present).
4. Do not invent product features, tariffs, or limits; use PRD values or mark `TBD`.
5. Financial, auth, and file-handling code requires tests in the same change.
6. When the PRD and this file disagree, the PRD wins — and the disagreement must be reported, not silently resolved.

## 9. Related Documents

[AGENTS.md](../../AGENTS.md) · [ARCHITECTURE.md](../../docs/architecture/ARCHITECTURE.md) · [DATABASE.md](../../docs/architecture/DATABASE.md) · [TESTING.md](TESTING.md) · [ERROR_STATES.md](ERROR_STATES.md)