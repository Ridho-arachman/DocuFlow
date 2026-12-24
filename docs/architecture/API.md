# API.md — DocuFlow HTTP API (rev 2.2.0 — microservices)

> Confirmed base rules from [PRD.md](../product/PRD.md) §3.3, §4.2; service split per [ADR 004](../adr/004-microservices-architecture.md). Envelope shapes and details not fixed by the PRD are marked **[Recommendation]** or `TBD`.

## 0. Service Routing (rev 2.2.0)

There is no single API process anymore. Nginx (edge) routes public paths to the owning service:

| Path prefix | Service | Port (internal) |
|---|---|---|
| `/v1/auth/*` | identity | 8081 |
| `/v1/{platform}/wallet/*`, `/v1/{platform}/ledger/*` | wallet | 8082 |
| `/v1/{platform}/jobs/*` (incl. SSE `/events`) | job | 8083 |
| `/v1/{platform}/webhooks/*` | notification | 8084 |
| `/v1/admin/tariffs/*` | wallet | 8082 |
| `/internal/v1/*` | **not published** — service-to-service only (compose network + `X-Internal-Token`) | per service |

BFF platform routes (`/v1/web|mobile|desktop/*`) are kept as path segments handled by the owning service.

## 1. Conventions

- **Base path:** `/v1` (public, via Nginx) and `/internal/v1` (service-to-service). Versioning is by URL path prefix; breaking changes require `/v2` — never break `/v1` silently (compatibility rule §9).
- **BFF routing:** platform-specific routes: `/v1/web/*`, `/v1/mobile/*`, `/v1/desktop/*`. Same underlying use cases; payloads differ per platform (mobile gets compact payloads — PRD §4.3C).
- **Content type:** `application/json` unless uploading (presigned PUT to MinIO) or SSE (`text/event-stream`).
- **Correlation:** every request carries/returns `X-Correlation-ID` (injected by Nginx; echoed in responses and error bodies — **[Recommendation]**).
- **Auth:** JWT bearer (access) for API auth; web additionally uses HttpOnly refresh cookie + CSRF token. Details in [SECURITY.md](../../docs/engineering/SECURITY.md).

## 2. Endpoint Organization

| Group | Routes (MVP) | Auth |
|---|---|---|
| Auth | `POST /v1/auth/register`, `POST /v1/auth/login`, `POST /v1/auth/refresh`, `POST /v1/auth/logout` | public / refresh-token |
| Wallet | `GET /v1/{platform}/wallet`, `POST /v1/{platform}/wallet/top-up` | user |
| Jobs | `POST /v1/{platform}/jobs/init`, `POST /v1/{platform}/jobs/{job_id}/confirm`, `GET /v1/{platform}/jobs/{job_id}`, `GET /v1/{platform}/jobs` (history), `POST /v1/{platform}/jobs/{job_id}/download-url` | user |
| Real-time | `GET /v1/{platform}/jobs/{job_id}/events` (SSE) | user |
| Ledger | `GET /v1/{platform}/ledger` (history, paginated) | user |
| Webhooks | `PUT /v1/{platform}/webhooks/url` (configure), CRUD **[Recommendation]** | user |
| Admin | `GET /v1/admin/tariffs`, `PUT /v1/admin/tariffs/{operation_code}`, metrics/DLQ inspection hooks | admin |

Exact route list beyond this table is finalized during Week 3–4 implementation and must be reflected here.

## 3. Core Flow Endpoints (PRD §4.2 — confirmed)

### 3.1 `POST /v1/{platform}/jobs/init`
Request:
```json
{ "filename": "scan.png", "mime_type": "image/png", "size_bytes": 248320, "operation": "IMG_TO_WEBP" }
```
Server: validates operation code, file constraints (**max size/format: TBD** — PRD §9), credit sufficiency; creates job; returns:
```json
{ "job_id": "…", "presigned_upload_url": "…", "expires_in_seconds": 300, "status": "UPLOAD_PENDING" }
```
Presigned URL validity: **5 minutes** (confirmed).

### 3.2 Direct upload
Client `PUT`s the binary to the presigned URL → MinIO `raw-uploads`. The API never proxies file bytes.

### 3.3 `POST /v1/{platform}/jobs/{job_id}/confirm`
- Header: `Idempotency-Key: <uuid>` (required).
- Server: verifies object exists in MinIO, then atomically: debit wallet + ledger row + job status + outbox `JobCreated`.
- Response `200`: `{ "job_id": "…", "status": "QUEUED", "credits_charged": 1, "balance": 41 }` **[Recommendation]**.
- Replaying the same key returns the cached `response_status`/`response_body` from `idempotency_keys`.

### 3.4 Credit tariff (confirmed, PRD §4.1)
| Operation | Cost | Platforms |
|---|---:|---|
| `IMG_TO_WEBP` | 1 | Web, Desktop, Mobile |
| `IMG_RESIZE` | 1 | Web, Desktop, Mobile |
| `PDF_COMPRESS` | 3 | Web, Desktop, Mobile |
| `PDF_MERGE` | 5 | Desktop (batch), Web, Mobile |

Tariffs are admin-configurable (PRD §2 persona 4); the table above is the MVP default.

### 3.5 Top-up
MVP web includes a **simulated top-up** (PRD §4.3A). Real payment provider and webhook verification: **TBD** (PRD §9). The top-up endpoint must be designed idempotent (`Idempotency-Key`, `payment_ref` as ledger `reference_id`) so a real provider can slot in later without an API break.

## 4. Request/Response Formats

### 4.1 Success envelope **[Recommendation]**
Resources are returned directly (no envelope) for simplicity:
```json
{ "job_id": "…", "status": "QUEUED", "credits_charged": 1 }
```

### 4.2 Error envelope (all errors) **[Recommendation]**
```json
{
  "error": {
    "code": "INSUFFICIENT_BALANCE",
    "message": "Not enough credits for PDF_COMPRESS (needs 3).",
    "details": [{ "field": "operation", "reason": "insufficient_balance" }],
    "correlation_id": "…"
  }
}
```
- `code`: stable, machine-readable, SCREAMING_SNAKE_CASE. Catalog lives in [ERROR_STATES.md](../../docs/engineering/ERROR_STATES.md).
- `message`: human-readable, never leaks internals/stack traces/SQL.
- `details`: optional; for `422` validation errors, one entry per field.

### 4.3 HTTP status usage
| Status | When |
|---|---|
| 200 | success (incl. idempotent replay) |
| 201 | resource created (register) |
| 202 | accepted async work (confirm → queued) **[Recommendation]** |
| 400 | malformed JSON/body |
| 401 | missing/invalid/expired access token |
| 403 | authenticated but not allowed (wrong role, not owner) |
| 404 | unknown resource (also for other users' resources — don't leak existence) |
| 409 | state conflict (invalid job transition, duplicate confirm without idempotency) |
| 422 | semantic validation failure (bad operation, oversize file) |
| 402 | insufficient credits **[Recommendation]** — map `INSUFFICIENT_BALANCE` |
| 429 | rate limited (include `Retry-After`) |
| 500/502/503/504 | server/dependency failures |

## 5. Validation

- All input validated at the edge (handler/schema layer) before use cases run: types, bounds, enum values (`operation`, `mime_type`), string lengths.
- `size_bytes` is validated against limits (TBD, PRD §9); the authoritative check is the presigned URL policy + confirm-time verification in MinIO.
- Upload security rules (magic bytes, MIME, size): [SECURITY.md](../../docs/engineering/SECURITY.md) §5.
- Validation errors return `422` with per-field `details`.

## 6. Pagination **[Recommendation]**

Cursor-based for history endpoints (`jobs`, `ledger`):
```
GET /v1/web/ledger?limit=50&cursor=<opaque>
→ { "items": [...], "next_cursor": "…" | null }
```
- Default `limit` 50, max 100 (values TBD-tunable).
- Offset pagination is forbidden on ledger (immutable, growing table).

## 7. Idempotency

- Required on: `jobs/{id}/confirm`, `wallet/top-up`, and any future payment-facing endpoint.
- Header: `Idempotency-Key` (client-generated UUID).
- Scope: `(user, operation, key)` — matches [DATABASE.md](DATABASE.md) §3.5.
- Same key + different request body ⇒ `409` (or `422`) — **[Recommendation]**: `409 IDEMPOTENCY_KEY_REUSED`.
- Replay returns cached status/body until `expires_at` (TTL TBD; **[Recommendation]** 24h).

## 8. Rate Limiting & Webhooks & SSE

- **Rate limiting:** enforced at Nginx edge (token bucket, Redis-backed) per IP/user/endpoint with **different limits per platform** (PRD §3.3). Concrete numbers: **TBD** (PRD §9). Response on limit: `429` + `Retry-After` + `X-RateLimit-*` headers **[Recommendation]**.
- **SSE:** `GET /v1/{platform}/jobs/{job_id}/events`; events: `job.status`, `job.progress`, `job.completed`, `job.failed` **[Recommendation]**. Clients must have polling fallback (`GET /v1/{platform}/jobs/{job_id}`) since SSE may be dropped on mobile networks. Multi-replica fan-out may require Redis Pub/Sub (conditional, PRD §9).
- **Outbound webhooks:** HMAC-SHA256 signed, timestamp + replay protection, retry with backoff, delivery logged in `webhook_deliveries`. Signature scheme details: [SECURITY.md](../../docs/engineering/SECURITY.md) §7. Target URL validated against SSRF before delivery.
- **Inbound payment webhooks:** TBD with provider (PRD §9).

## 9. API Compatibility Rules

1. Additive changes (new optional field, new endpoint) are allowed in `/v1`.
2. Removing/renaming fields, changing types, changing semantics ⇒ new version (`/v2`) + migration guide.
3. Error `code` values are part of the public contract; never reuse a code with different meaning.
4. Mobile compact payloads (`/v1/mobile/*`) may omit fields but must never change field meanings.
5. OpenAPI spec generated/maintained from handlers; CI fails if spec drifts — **[Recommendation]** (tool choice in [TRD.md](TRD.md).

## 10. Internal Service APIs (rev 2.2.0 — ADR 004)

Exposed only on the compose network (never via Nginx). Auth: shared `X-Internal-Token` header (per-caller secret, see ENV.md) + correlation/trace headers propagated. Bodies use the same error envelope (§4.2) with `code` values prefixed `INTERNAL_*` in [ERROR_STATES.md](../engineering/ERROR_STATES.md).

### wallet (port 8082)
| Route | Caller | Purpose |
|---|---|---|
| `POST /internal/v1/debit` | job | Debit `amount` for `job_id`. Body: `{user_id, job_id, amount, operation_code}`. Idempotent by `job_id` (ledger unique constraint). Response: `{debited: bool, balance, reason?}`. 402-mapped `INSUFFICIENT_BALANCE` on rejection. |
| `POST /internal/v1/refund` | job | Refund `job_id` (compensation / permanent failure). Idempotent by `job_id`. |
| `GET /internal/v1/debits/{job_id}` | job | Reconciliation: was this job debited? `{debited, balance?}` — used on debit-call timeout (unknown outcome). |
| `GET /internal/v1/tariffs` | job | Current tariff per operation code (job displays cost at init; wallet re-validates amount at debit). |

### job (port 8083)
| Route | Caller | Purpose |
|---|---|---|
| `GET /internal/v1/jobs/{job_id}` | processing, wallet-ops | Status/result read for reconciliation and DLQ replay checks. |
| `POST /internal/v1/jobs/{job_id}/progress` | processing | Progress update (relayed to client SSE). Body: `{stage, percent}`. |
| `POST /internal/v1/jobs/{job_id}/result` | processing | Mark `SUCCEEDED` + `result_object_key`. |
| `POST /internal/v1/jobs/{job_id}/fail` | processing | Mark `FAILED` + `failure_code`; triggers refund path via `job.failed` event. |

Rules: internal endpoints are idempotent-safe by design (money: `job_id` keys; status: state-machine guarded). Internal calls use timeout + bounded retry + circuit breaker (client side, job-service and processing). Contract tests for every internal endpoint: [TESTING.md](../engineering/TESTING.md).

## 11. Related Documents

[ARCHITECTURE.md](ARCHITECTURE.md) · [SECURITY.md](../../docs/engineering/SECURITY.md) · [ERROR_STATES.md](../../docs/engineering/ERROR_STATES.md) · [COST_AND_RATE_LIMITS.md](../../docs/operations/COST_AND_RATE_LIMITS.md) · [DATABASE.md](DATABASE.md) · [TESTING.md](../../docs/engineering/TESTING.md)