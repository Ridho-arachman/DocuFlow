# MEMORY_AND_CONTEXT.md — AI Memory & Context Handling

## Applicability: NOT APPLICABLE (current scope)

DocuFlow has **no persistent AI context, no conversational state, and no agent memory**. [PRD.md](../../docs/product/PRD.md) defines stateless request/response + async job processing. The only "memory" in the system is ordinary application state:

| State type | Where it lives | Doc |
|---|---|---|
| Financial state | PostgreSQL (`wallets`, `wallet_ledger`) | [DATABASE.md](../../docs/architecture/DATABASE.md) |
| Job lifecycle state | PostgreSQL (`jobs`) + RabbitMQ messages | [DATABASE.md](../../docs/architecture/DATABASE.md) §3.7, [ARCHITECTURE.md](../../docs/architecture/ARCHITECTURE.md) §6 |
| Client session state | refresh tokens (DB) + client storage per platform | [SECURITY.md](../../docs/engineering/SECURITY.md) §3 |
| Live progress | SSE streams (ephemeral), polling fallback | [API.md](../../docs/architecture/API.md) §8 |

## Rules for agents

1. Do not introduce conversation memory, embeddings, vector stores, or context windows into the product — no PRD basis.
2. Do not cache financial state outside PostgreSQL (PRD §6.1: balance/ledger always read from DB).
3. Ephemeral progress data (SSE) must not become a source of truth; job status in DB wins on any conflict.

## Activation condition

If a future PRD revision adds AI features requiring user context (e.g., "remember my usual compression settings"), this document would then define: what persists, where, retention, privacy/consent, and deletion rights — aligned with the retention policy TBD in PRD §9.

## Status

`NOT_APPLICABLE` — no persistent AI context in scope.

## Related Documents

[PROMPT_ENGINEERING.md](PROMPT_ENGINEERING.md) · [AI_EVALUATION_AND_BENCHMARKS.md](AI_EVALUATION_AND_BENCHMARKS.md) · [PRD.md](../../docs/product/PRD.md)