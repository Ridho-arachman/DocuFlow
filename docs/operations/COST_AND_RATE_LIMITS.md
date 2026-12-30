# COST_AND_RATE_LIMITS.md — Credit Economics, Quotas & Limits

> Financial business rules are fixed by [PRD.md](../../docs/product/PRD.md) §4.1, §6 and must not be altered here. Limit **values** not given by the PRD are `TBD` (PRD §9) — this file is where they get recorded once decided.

## 1. Credit Model (confirmed)

- Prepaid, pay-as-you-pay credits; users buy credit packages (top-up) and spend them per operation.
- 1 credit is the smallest indivisible unit (`BIGINT` in DB; no fractions — [DATABASE.md](../../docs/architecture/DATABASE.md) §1).
- Wallet balance can never go negative (`CHECK balance >= 0`).

## 2. Credit Consumption Rules (confirmed tariff, PRD §4.1)

| Operation | Cost | When charged |
|---|---:|---|
| `IMG_TO_WEBP` | 1 credit | at confirm (atomic with enqueue, PRD §6.4 recommendation adopted) |
| `IMG_RESIZE` | 1 credit | same |
| `PDF_COMPRESS` | 3 credits | same |
| `PDF_MERGE` | 5 credits | same |

Rules:
- Tariffs are admin-configurable (PRD §2); `jobs.credits_charged` snapshots the tariff at confirm time — later tariff changes never retro-charge.
- **Debit timing:** at `jobs/confirm`, atomically with job status + outbox insert (PRD §6.4 MVP recommendation).
- **Refund:** permanent job failure ⇒ refund as a NEW `REFUND` ledger row; the original `DEBIT` is never deleted or mutated. Exactly one refund per `job_id`.
- Retries (worker, outbox, DLQ replay) never create additional debit/refund effects.
- Cancellation refund policy: **TBD** (see [APP_FLOW.md](../../docs/product/APP_FLOW.md) §5).
- `PDF_MERGE` bills per merge job (5 credits), regardless of input file count — input-count-based pricing is NOT in the PRD; do not invent it.

## 3. Usage Quotas & Resource Limits

| Limit | Value | Source |
|---|---|---|
| Max upload file size | 100 MB | ADR 007 (safe default, configurable via `DOCUFLOW_MAX_UPLOAD_BYTES`) |
| Max files per batch (Desktop) | TBD (upload concurrency cap = 3 parallel, confirmed PRD §4.3B) | PRD §9 |
| Max image dimensions | 4096 × 4096 px | ADR 007 (configurable via `DOCUFLOW_MAX_IMAGE_WIDTH`/`DOCUFLOW_MAX_IMAGE_HEIGHT`) |
| Max PDF pages per job | 100 pages | ADR 007 (configurable via `DOCUFLOW_MAX_PDF_PAGES`) |
| Per-job CPU/memory budget | Not set | PRD §9 |
| Max presigned URL validity | 5 minutes (confirmed) | PRD §4.2 |
| Idempotency key TTL | TBD (recommend 24h) | — |
| Wallet/top-up package sizes | TBD (MVP simulated top-up) | PRD §4.3A, §9 |

Until decided, implement these as **configuration values with safe defaults**, never hardcoded business constants.

## 4. Rate Limiting

- Enforcement point: Nginx edge, token bucket, Redis-backed (when Redis adopted), **different limits per platform** (PRD §3.3).
- Limit classes and values: **TBD** — placeholders to fill after Week 5:

| Class | Endpoints | Proposed posture |
|---|---|---|
| Strict | `/v1/auth/*` | lowest limits + brute-force backoff (values TBD) |
| Standard | job init/confirm, wallet, ledger | per-user + per-IP (values TBD) |
| Generous | status reads, SSE connect | per-user (values TBD) |
| Platform-differentiated | web / desktop / mobile | mobile tighter on payload-heavy routes (values TBD) |

- Response: `429` + `Retry-After` ([API.md](../../docs/architecture/API.md) §8).
- Redis-outage fallback policy: **TBD/decision needed** — recommendation: fail-open for standard reads, fail-closed for auth and financial mutations ([SECURITY.md](../../docs/engineering/SECURITY.md) §8).

## 5. Abuse Prevention

- Credit sufficiency checked at `init` AND enforced atomically at `confirm` — no free processing path.
- Idempotency prevents replay-driven double charges AND double refunds.
- Magic-byte + size validation blocks junk/costless-abuse uploads (limits TBD).
- Worker concurrency + prefetch caps prevent self-inflicted queue flooding; per-user in-flight job cap: **TBD** (recommend starting with a per-user concurrent-job limit once abuse patterns are observable — do not add before evidence).
- Webhook targets SSRF-validated ([SECURITY.md](../../docs/engineering/SECURITY.md) §7).

## 6. Processing Cost Model (operational)

Cost drivers to measure (not yet priced — deployment/budget TBD, PRD §9):

| Driver | Metric to track |
|---|---|
| Worker CPU time | per operation code (from Week 3 spike + production metrics) |
| Storage | raw-uploads + processed-files GB; MinIO lifecycle TBD (PRD §9 retention) |
| Broker/DB/queue | RabbitMQ depth/age; PostgreSQL storage growth (ledger partitions) |
| Egress | presigned downloads from MinIO |
| Payment (future) | provider fees per top-up — TBD with provider choice |

Unit-economics question for later (not MVP): credits-per-currency-unit pricing vs processing cost — belongs to the TBD payment-provider decision.

## 7. Cost Monitoring & Ops

- Record per-job resource usage (duration, peak RSS) as structured metrics keyed by `operation_code` — cheap now, essential for pricing later. **[Recommendation]**
- Dashboard panels: job volume by operation, DLQ rate (failed jobs = refunded credits = revenue leakage signal), queue lag, storage growth.
- Alert: DLQ rate spike, refund rate spike, storage growth anomaly.
- Operational budget & infra spend: **TBD** (PRD §9).

## 8. Related Documents

[PRD.md](../../docs/product/PRD.md) · [DATABASE.md](../../docs/architecture/DATABASE.md) · [API.md](../../docs/architecture/API.md) · [SECURITY.md](../../docs/engineering/SECURITY.md) · [PERFORMANCE.md](../../docs/engineering/PERFORMANCE.md) · [ERROR_STATES.md](../../docs/engineering/ERROR_STATES.md)