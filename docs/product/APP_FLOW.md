# APP_FLOW.md — DocuFlow User Journeys & Flows

> Journeys derive from [PRD.md](PRD.md) §2, §4. Statuses/tariffs from [DATABASE.md](../../docs/architecture/DATABASE.md) §4 and [API.md](../../docs/architecture/API.md). Steps marked **[Recommendation]** fill PRD gaps. MVP = Web; Desktop Phase 2; Mobile Phase 3 (PRD §7).

## 1. Journey Map

```
Register/Login → Dashboard (balance) → Top-up credits → Upload file →
Confirm (debit) → Processing (SSE progress) → Success → Download
                                   ↘ Failure → auto-refund → retry/new job
Webhook config (developer) · Admin: tariffs, health, DLQ
```

## 2. Registration & Authentication

### 2.1 Register (Web)
1. User submits email + password.
2. API validates (policy TBD — [SECURITY.md](../../docs/engineering/SECURITY.md) §1), hashes Argon2id, creates `users` row **and** `wallets` row (balance 0) in one transaction **[Recommendation]**.
3. Auto-login → refresh cookie set (HttpOnly, Secure, SameSite=Strict) + access token issued.
4. Redirect to dashboard with 0-credit empty state + top-up CTA.
- Errors: email taken → 409 `EMAIL_TAKEN`; weak password → 422 field errors.

### 2.2 Login
1. Credentials → Argon2id verify → issue access + refresh (row in `refresh_tokens` with platform).
2. Failure: generic 401 `INVALID_CREDENTIALS` (no user-existence leak); rate-limited + lockout policy TBD.

### 2.3 Session refresh / logout
- Access token expiry → client calls refresh (rotation: old token revoked, reuse ⇒ revoke family + force re-login).
- Logout: revoke refresh token, clear cookie.

### 2.4 Desktop (Phase 2) / Mobile (Phase 3)
- Same auth use cases; refresh token stored in OS keychain / secure storage respectively; mobile uses bearer rotation per PRD §2.3.

## 3. Dashboard (Web, MVP)

Layout & components per [DESIGN_SYSTEM.md](DESIGN_SYSTEM.md) §8. Shows:
1. **BalanceCard** — wallet balance (read from PostgreSQL; never cached-financial — PRD §6.1).
2. **Top-up entry** (§4 below).
3. **Upload dropzone** — single-file drag & drop (§5).
4. **Recent jobs** — status badges, live via SSE.
5. **Ledger table** — paginated history (§8).

Empty states: no jobs → "Process your first file" CTA; zero balance → top-up prompt.

## 4. Credit Top-Up

- **MVP: simulated top-up** (PRD §4.3A). Flow: select package amount → `POST /v1/{platform}/wallet/top-up` with `Idempotency-Key` → credit added, `TOPUP` ledger row with `reference_id` = payment ref (simulated ref in MVP).
- Real payment provider + inbound webhook verification: **TBD** (PRD §9). When added: provider checkout → provider webhook (signature-verified, idempotent) → TOPUP ledger entry. The API contract must not change shape for this swap.
- Failure modes: duplicate key replay ⇒ same result; provider failure ⇒ no ledger entry (atomicity).

## 5. File Upload & Processing (core flow, PRD §4.2)

```
User drops file ──► init ──► presigned PUT to MinIO ──► confirm ──► queued ──► worker ──► result
                    (1)          (2)                     (3)        (4)        (5)        (6)
```

1. **Init** — client sends `filename, mime_type, size_bytes, operation`. Server validates operation, size/format limits (TBD), balance sufficiency. Insufficient balance ⇒ 402 `INSUFFICIENT_BALANCE` with cost shown; user routed to top-up. Success ⇒ `job_id` + `presigned_upload_url` (5 min), job `UPLOAD_PENDING`.
2. **Direct upload** — browser PUTs binary to MinIO `raw-uploads`; UI shows upload progress (XHR/fetch stream). Upload failure/expiry ⇒ retry init or let job go `EXPIRED` (§7).
3. **Confirm** — `POST .../jobs/{job_id}/confirm` + `Idempotency-Key`. Job service verifies the object in MinIO, moves the job to `DEBITING`, then calls wallet-service `/internal/debit` (idempotent by `job_id`; saga per ADR 004). Debit OK → job `QUEUED` + outbox `JobCreated`; rejected → `FAILED(INSUFFICIENT_BALANCE)` with no charge; timeout → retry + reconcile (user sees the job briefly in `DEBITING`). UI balance updates after the debit hop resolves.
4. **Enqueue** — outbox poller publishes to RabbitMQ; worker picks up (job `PROCESSING`).
5. **Processing & progress** — worker streams progress; client sees updates via SSE (`job.progress`, `job.status`) or polling fallback. UI: ProgressTracker with stage labels.
6. **Result** — worker uploads to `processed-files`, job `SUCCEEDED`. UI shows download button → `POST .../jobs/{job_id}/download-url` → short-lived presigned GET (ownership-checked) → file saved (Desktop: auto-save + OS notification, Phase 2).

Cancellation: allowed before processing starts (`CANCELLED`); refund rule for cancelled-after-debit: **TBD** — must be decided with Week 3 implementation (candidate: refund on cancel, recorded as REFUND ledger row).

## 6. Credit Consumption Rules (summary)

| Event | Ledger effect |
|---|---|
| Confirm success | `DEBIT` (−cost) per tariff, `reference_id=job_id` |
| Permanent job failure | `REFUND` (+cost), new row — never deletes the debit |
| Top-up | `TOPUP` (+amount) |
- Tariffs: IMG_TO_WEBP/IMG_RESIZE = 1, PDF_COMPRESS = 3, PDF_MERGE = 5 credits (admin-adjustable).
- Full rules & abuse limits: [COST_AND_RATE_LIMITS.md](../../docs/operations/COST_AND_RATE_LIMITS.md).

## 7. Error & Recovery Flows (user-visible)

| Situation | UX behavior |
|---|---|
| Upload exceeds limit | Client-side pre-check message; server 422 as backstop |
| Presign/upload window expired | Job → `EXPIRED`; UI offers "Start again" (new init; no debit happened) |
| Worker processing fails (3 retries) | Job → `FAILED` + auto REFUND; UI shows failure code + "Retry" (creates **new** job) |
| SSE disconnects | Silent fallback to polling; no user-facing error |
| Wallet/DB unavailable | Global degraded banner; actions disabled; no partial state shown |
| Duplicate confirm (network retry) | Idempotency replay ⇒ same success UI, no double charge |

Full taxonomy & retry semantics: [ERROR_STATES.md](../../docs/engineering/ERROR_STATES.md).

## 8. History & Ledger

- **Ledger page:** immutable entries (date, type, signed amount, reference, balance-after), cursor pagination, filter by type. Export: not in MVP scope — TBD.
- **Job history:** list with status/operation filters; completed jobs keep download links within retention (retention TBD, PRD §9); expired results show "no longer available".

## 9. Webhook Configuration (developer user)

1. Web settings → add target URL + DocuFlow generates/stores a signing secret (shown once).
2. URL validated (SSRF rules, [SECURITY.md](../../docs/engineering/SECURITY.md) §7) at save time.
3. Job lifecycle events delivered signed with retries; delivery log visible (status, attempts, last HTTP status).

## 10. Admin Flows (PRD §2 persona 4)

1. **Tariff management:** edit credit cost per `operation_code`; change is audited; new jobs use current tariff at confirm time.
2. **System health:** Grafana dashboards (API latency/errors, queue depth, oldest message age, DLQ count, job success rate).
3. **DLQ inspection:** view failed messages; replay procedure must be idempotency-safe (PRD §6.2).

## 11. Related Documents

[PRD.md](PRD.md) · [DESIGN_SYSTEM.md](DESIGN_SYSTEM.md) · [RESPONSIVE.md](../../docs/engineering/RESPONSIVE.md) · [ERROR_STATES.md](../../docs/engineering/ERROR_STATES.md) · [API.md](../../docs/architecture/API.md) · [COST_AND_RATE_LIMITS.md](../../docs/operations/COST_AND_RATE_LIMITS.md)