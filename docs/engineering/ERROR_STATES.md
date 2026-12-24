# ERROR_STATES.md — DocuFlow Error Taxonomy & Recovery

> Error codes are part of the public API contract ([API.md](../../docs/architecture/API.md) §9). This catalog is the single source for code names; handlers map typed errors → codes here. Recovery UX flows: [APP_FLOW.md](../../docs/product/APP_FLOW.md) §7.

## 1. Error Taxonomy

| Class | HTTP | Retry-safe for client? | Examples |
|---|---|---|---|
| Validation | 400/422 | No (fix input) | `VALIDATION_FAILED`, `UNSUPPORTED_OPERATION`, `FILE_TOO_LARGE`, `MIME_MISMATCH` |
| Auth | 401 | No (re-auth) | `INVALID_CREDENTIALS`, `TOKEN_EXPIRED`, `TOKEN_REVOKED` |
| Authorization | 403/404 | No | `ADMIN_REQUIRED`, resource-not-found returned as 404 |
| Conflict/state | 409 | No (state changed) | `INVALID_STATE_TRANSITION`, `IDEMPOTENCY_KEY_REUSED`, `EMAIL_TAKEN`, `JOB_ALREADY_CONFIRMED` |
| Financial | 402 | No (top-up first) | `INSUFFICIENT_BALANCE` |
| Rate limit | 429 | Yes (after `Retry-After`) | `RATE_LIMITED` |
| Upstream/dependency | 502/503/504 | Yes (later) | `STORAGE_UNAVAILABLE`, `QUEUE_UNAVAILABLE`, `SERVICE_UNAVAILABLE` |
| Internal | 500 | Yes (later) | `INTERNAL_ERROR` (generic message only) |

Envelope format: [API.md](../../docs/architecture/API.md) §4.2. `message` never contains stack traces, SQL, paths, tokens, or presigned URLs.

**Internal (service-to-service) errors, rev 2.2.0:** `/internal/v1/*` failures use `INTERNAL_*` codes (`INTERNAL_UPSTREAM_UNAVAILABLE`, `INTERNAL_TARIFF_MISMATCH`, `INTERNAL_RECONCILIATION_REQUIRED`) with the same envelope. They are never exposed through Nginx and never surfaced verbatim to end users — the calling service maps them to public codes above; a wallet unreachable during confirm leaves the job in `DEBITING` until saga reconciliation (ARCHITECTURE.md §5).

## 2. Job-Level Failure Codes (`jobs.failure_code`)

Coarse, stored in DB; no sensitive detail (PRD §5.7):

| Code | Meaning | Refund? |
|---|---|---|
| `UPLOAD_VERIFICATION_FAILED` | object missing/corrupt at confirm-time check | n/a (no debit yet) |
| `UNSUPPORTED_CONTENT` | magic bytes ≠ declared MIME, or format not in allowlist (allowlist TBD) | Yes |
| `RESOURCE_LIMIT_EXCEEDED` | dimensions/pages/size beyond per-job caps (caps TBD) | Yes |
| `PROCESSING_ERROR` | engine failure after 3 retries (image/lopdf) | Yes |
| `TIMEOUT` | per-job processing timeout exceeded (timeout TBD) | Yes |
| `CANCELLED` | user/system cancellation before processing | Policy TBD (APP_FLOW §5) |
| `INTERNAL` | unexpected worker error | Yes |

Rule: permanent failure ⇒ DLQ + `JobFailed` event + **REFUND ledger row** (new transaction; never mutate the debit — PRD §6.4).

## 3. API Error Behaviors

### Validation errors (422)
```json
{ "error": { "code": "VALIDATION_FAILED", "message": "Invalid request.",
  "details": [ { "field": "size_bytes", "reason": "exceeds_limit" } ], "correlation_id": "…" } }
```

### Idempotency
- Same key + same body ⇒ replay cached `response_status`/`response_body` (200/202).
- Same key + different body ⇒ 409 `IDEMPOTENCY_KEY_REUSED`.
- Expired key (`expires_at`) ⇒ treated as new request (TTL TBD).

### Insufficient balance (402)
Body includes required vs available credits so the UI can route to top-up ([APP_FLOW.md](../../docs/product/APP_FLOW.md) §5).

### Rate limiting (429)
`Retry-After` header + `X-RateLimit-*` headers **[Recommendation]**; limits per platform TBD ([COST_AND_RATE_LIMITS.md](../../docs/operations/COST_AND_RATE_LIMITS.md).

## 4. Upload Failures

| Failure | Detection | Behavior |
|---|---|---|
| Client net drop during PUT | client-side | user retries upload; presign still valid (5-min window) |
| Presign expiry before PUT | MinIO 403 | job → `EXPIRED` via sweep; client re-inits (no debit occurred) |
| Confirm finds no object | MinIO HEAD check | 409 `UPLOAD_VERIFICATION_FAILED`; job stays awaiting valid upload or expires |
| MIME/magic mismatch | worker validation | `UNSUPPORTED_CONTENT` + refund if debited |
| Oversize | presigned policy + confirm check | `FILE_TOO_LARGE` (limit TBD, PRD §9) |

## 5. Processing & Queue Failures

- **Transient worker error:** retry up to 3× with staged backoff (PRD §3.3), same `job_id`, no new ledger effects.
- **Exhausted retries:** message → DLQ; `JobFailed` emitted; job → `FAILED`; REFUND recorded; admin alert on DLQ depth.
- **Worker crash:** unacked message redelivered; consumer dedupe via `processed_messages` prevents double effect (PRD §6.4).
- **Broker unavailable:** confirm-path degrades — API returns 503 `QUEUE_UNAVAILABLE`; outbox rows stay `PENDING` and publish after recovery (no job is lost; this is the outbox guarantee).
- **DLQ replay:** manual/ops action; must be idempotency-safe (PRD §6.2 acceptance).

## 6. Payment & Credit Failures

| Failure | Behavior |
|---|---|
| Top-up request fails/aborts | no ledger row; idempotency key not consumed on failure — replay safe |
| Duplicate top-up delivery (future provider) | provider webhook handled idempotently by `reference_id` uniqueness |
| Debit vs concurrent debit race | `FOR UPDATE` + CHECK ≥ 0 ⇒ loser sees `INSUFFICIENT_BALANCE`, never negative |
| Refund after failure | exactly one REFUND per job (ledger unique reference) |
| Ledger/balance drift detected | P0 incident; halt paid operations until reconciled (runbook TBD in Week 5) |

## 7. Retry & Timeout Behavior (system-internal)

| Boundary | Policy |
|---|---|
| Client → API | retry only idempotent-safe calls (confirm with key); exponential backoff + jitter **[Recommendation]** |
| API → MinIO/RabbitMQ | bounded retry (3×, staged) + circuit breaker; external network only (PRD §6.1) |
| Outbox publisher | at-least-once; duplicates tolerated by consumers |
| Worker → file processing | 3× staged backoff → DLQ (PRD) |
| Webhook delivery | per-attempt timeout + backoff retries, `attempt_count`/`next_attempt_at` in `webhook_deliveries`; final `FAILED` + alert |
| Per-job processing timeout | TBD (PRD §9 resource limits) |

Rule: retries never create new financial effects; `job_id` is the idempotency key for effects and compensation.

## 8. UI Error States

| State | Pattern |
|---|---|
| Form validation | inline field errors (422 `details` mapped by field), aria-live announce |
| Upload failure | inline error in dropzone + Retry button; preserve file selection |
| Job failed | status badge + failure code (humanized) + "Retry" (new job) + refund notice ("credits returned") |
| Insufficient balance | modal/banner → top-up CTA with exact cost |
| Dependency outage (503) | global degraded banner; disable mutating actions; never show fake success |
| SSE lost | silent polling fallback; no error surface |
| 500 | generic error toast + correlation ID shown for support |
| Empty states | distinct from errors: "no jobs yet" / "no ledger entries" |

## 9. Recovery & Fallback Summary

1. Financial effects are always recoverable: debit↔refund pairs, append-only ledger, invariant checks.
2. Every async step has a durable record (job row, outbox row, delivery row) — restart never loses intent.
3. Non-critical failures (webhook, SSE fan-out, optional cache) degrade without touching wallet/job APIs (PRD §6.1 graceful degradation).
4. All errors carry `correlation_id` for trace lookup (Jaeger/OTel).

## 10. Related Documents

[API.md](../../docs/architecture/API.md) · [ARCHITECTURE.md](../../docs/architecture/ARCHITECTURE.md) · [DATABASE.md](../../docs/architecture/DATABASE.md) · [APP_FLOW.md](../../docs/product/APP_FLOW.md) · [COST_AND_RATE_LIMITS.md](../../docs/operations/COST_AND_RATE_LIMITS.md) · [TESTING.md](TESTING.md)