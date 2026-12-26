# SECURITY.md — DocuFlow Security Rules

> Rules confirmed by [PRD.md](../../docs/product/PRD.md) §3.3, §4.3, §6.2. Items marked **[Recommendation]** are engineering defaults the PRD does not fix; `TBD` = open decision (PRD §9). Never weaken a rule here without an ADR.

## 1. Authentication

- **Password hashing:** Argon2id only (PRD). Parameters: **[Recommendation]** m=64MB, t=3, p=4 — validate against worker/API CPU budget in Week 5 load tests.
- **Tokens:** JWT access token (short-lived) + refresh token with **rotation** (PRD). Access TTL / refresh TTL: **TBD** — **[Recommendation]** access 15 min, refresh 30 days with rotation and revocation on reuse.
- Refresh tokens stored **hashed** (`refresh_tokens.token_hash`, UNIQUE). Rotation: each refresh invalidates the old token and issues a new one; **reuse of a rotated token revokes the whole token family for that user+platform** (reuse detection — **[Recommendation]**).
- Registration: email unique; password policy: **[TBD]** — minimum length/complexity rules must be decided before Week 1 auth implementation.
- Login/register are rate-limited (brute-force protection) — limits TBD, see [COST_AND_RATE_LIMITS.md](../../docs/operations/COST_AND_RATE_LIMITS.md).

## 2. Authorization & RBAC

- Roles (PRD §5.1): `user`, `admin`. Checks enforced server-side on every request; never trust client-claimed role.
- `/v1/admin/*` requires `admin`. Object-level: users may only read/act on **their own** jobs, wallet, ledger, webhooks — foreign resources return `404` (no existence leak).
- Admin tariff changes must be audited (who/when/old/new) — **[Recommendation]**: admin audit log table or structured-log event.

## 3. Session Management per Platform (PRD §4.3)

| Platform | Refresh storage | Access token | CSRF |
|---|---|---|---|
| Web | `HttpOnly; Secure; SameSite=Strict` cookie | in-memory (JS), never localStorage | CSRF token header required on state-changing requests |
| Desktop (Tauri) | OS Keychain / secure storage | in Rust bridge memory | N/A (no cookie flow) |
| Mobile | `flutter_secure_storage` / `expo-secure-store` | secure storage | N/A |

- CORS allowlist at Nginx: web origins + `tauri://localhost` (PRD §3.3). Wildcards forbidden with credentials.
- Logout: revoke refresh token server-side + clear cookie.

## 4. Input Validation & Injection

- All request bodies validated at the edge before use cases (see [API.md](../../docs/architecture/API.md) §5).
- SQL: **SQLx prepared statements only**; string interpolation into SQL is a review-blocking violation.
- JSONB payloads (outbox, idempotency cache) are size-bounded — reject oversized bodies at Nginx (`client_max_body_size`) and app level.
- No user content is ever rendered as HTML by the API; web client escapes all user-supplied strings (XSS).

## 5. File Upload Security (PRD §6.1 Storage row)

1. Presigned `PUT` policy restricts: exact object key, `Content-Type`, and **max size** (limits TBD, PRD §9).
2. At confirm/processing time the worker/API validates **magic bytes** against declared `mime_type` — reject mismatch (e.g., `.png` name with PE header).
3. Supported formats (PRD §4.1): PNG/JPG → WebP/resize; PDF in/out for compress/merge. Exact allowed MIME list: finalize in Week 3 — **[TBD]** detail in PRD §9.
4. Filenames from clients are **never** used as object keys or filesystem paths; keys are server-generated UUIDs. Path traversal impossible by construction.
5. Decompression/render bombs: cap image dimensions and PDF page counts per operation — values TBD (PRD §9 resource limits).
6. Files are stored in private buckets (`raw-uploads`, `processed-files`); access only via short-lived presigned URLs or authorized download endpoint.

## 6. Storage Access Control

- MinIO buckets are **private**. No public read, ever — including `processed-files` (PRD §6.3 CDN row: private results stay behind authorized/presigned access).
- Download URLs: presigned, short TTL (**[Recommendation]** 5–15 min), generated only after ownership check on the job.
- Lifecycle/retention rules for temp files: policy TBD (PRD §9); implement deletion hooks, not silent expiry.

## 7. Webhook Security (both directions)

### Outbound (DocuFlow → user endpoints)
- Signature: `HMAC-SHA256` over `timestamp + "." + body` with the user's webhook secret (PRD §6.2).
- Headers: `X-DocuFlow-Signature`, `X-DocuFlow-Timestamp` **[Recommendation]** naming.
- Replay protection: reject/ignore timestamps older than ±5 min window **[Recommendation]**; document for receivers.
- Per-user webhook secret, rotatable (PRD §6.2 secret rotation).
- Delivery: timeout per attempt, retry with backoff, `attempt_count`/`next_attempt_at` in `webhook_deliveries`, final failure marked `FAILED` + alertable.

### SSRF protection (mandatory, PRD §6.2)
- Validate target URL before **every** delivery: resolve DNS; reject private/reserved ranges (127.0.0.0/8, 10/8, 172.16/12, 192.168/16, 169.254/16, ::1, fc00::/7, link-local), reject non-HTTP(S) schemes, block cloud metadata endpoints, and re-check after DNS resolution (prevent rebinding — resolve-then-pin IP for the request).
- No redirects followed by default (or re-validate each hop) — **[Recommendation]**.

### Inbound (payment provider → DocuFlow)
- TBD with provider (PRD §9). Requirements when chosen: signature verification, timestamp/replay protection, idempotent handling of provider retries.

## 7b. Internal Service Authentication (rev 2.2.0 — ADR 004)

With five services, service-to-service traffic is a new trust boundary:

1. `/internal/v1/*` endpoints are reachable **only** on the compose/service network — Kong returns 404 for unknown `/internal/` paths from outside (docker/kong/kong.yml has no `/internal` routes; Kong dev config exposes only `/v1/*`).
2. Every internal call carries `X-Internal-Token` (shared secret from ENV.md `DOCUFLOW_INTERNAL_TOKEN`). Dev: one value for all pairs. Production: **per-caller tokens with rotation** — required before paid users.
3. Public JWTs are validated locally by each service (stateless; shared `DOCUFLOW_JWT_SECRET`, issuer = identity). A service never calls identity per-request.
4. Internal endpoints are idempotent by design: money calls keyed by `job_id` (wallet ledger unique constraint), status calls guarded by the job state machine (DATABASE.md §4).
5. Never log `X-Internal-Token`, `DOCUFLOW_JWT_SECRET`, or presigned URLs.
6. mTLS between services: **deferred** until evidence (ADR 004); network isolation + token is the MVP control.

## 8. Rate Limiting & Abuse Prevention

- Kong gateway: token bucket (Redis-backed when T-002 decided) with **different limits per platform** and per endpoint class (PRD §3.3). Auth endpoints get the strictest limits.
- Numbers: **TBD** — see [COST_AND_RATE_LIMITS.md](../../docs/operations/COST_AND_RATE_LIMITS.md).
- Redis outage fallback behavior must not lock everyone out nor disable limits silently — define fallback (e.g., fail-open for non-auth, fail-closed for auth) — **[Recommendation]**, decision needed with Redis adoption (PRD §9).

## 8b. Kong Port Exposure Rules (Production)

| Port | Purpose | Dev Binding | Production Rule |
|------|---------|-------------|-----------------|
| 8000 | Kong Proxy (public traffic) | `127.0.0.1:8000` | May be published via reverse proxy (Nginx/Traefik/Cloudflare) with TLS + WAF |
| 8001 | Kong Admin API | `127.0.0.1:8001` | **Never publish to host.** Access only via internal Docker network or VPN/Tailscale |
| 8002 | Kong Manager GUI | `127.0.0.1:8002` | **Never publish to host.** Access only via internal Docker network or VPN/Tailscale |

**Rationale:** Ports 8001 and 8002 give full control over Kong configuration (routes, plugins, auth). Exposing them publicly allows an attacker to reconfigure the gateway, disable security plugins, or open backdoors to internal services.

**Implementation:** In production `docker-compose.yml`, omit port mappings for 8001 and 8002 entirely. Access Admin API/ GUI via `docker compose exec kong ...` or VPN/Tailscale only.

## 9. Secrets Management

- No secrets in the repo, code, logs, metrics, traces, or error responses (PRD §6.2, §8 item 4).
- `.env` files are git-ignored; production secrets via environment/secret manager — mechanism **TBD** with deployment target (PRD §9). Variable catalog: [ENV.md](ENV.md).
- Argon2id hashes, refresh token hashes, presigned URLs, webhook secrets, JWTs: never logged.
- Dependency + container scanning in CI (PRD §6.2) — tooling in [TRD.md](../../docs/architecture/TRD.md)/[TESTING.md](TESTING.md).

## 10. Encryption

- TLS termination at Nginx (PRD). HSTS + modern ciphers/TLS ≥1.2 — **[Recommendation]**.
- Backups encrypted at rest (PRD §6.2).
- Field-level encryption: not required by PRD; `TBD` only if retention/compliance decisions demand it.

## 11. OWASP Considerations (mapping)

| Risk | Mitigation in DocuFlow |
|---|---|
| A01 Broken Access Control | Server-side RBAC + object ownership checks (§2); presigned URLs only after ownership check (§6) |
| A02 Cryptographic Failures | Argon2id, TLS, hashed tokens, encrypted backups (§1, §9, §10) |
| A03 Injection | SQLx prepared statements, edge validation, no dynamic SQL (§4) |
| A04 Insecure Design | Job state machine validation, atomic debit, idempotency ([DATABASE.md](../../docs/architecture/DATABASE.md) §4, §6) |
| A05 Security Misconfiguration | Nginx hardening, CORS allowlist, private buckets, security headers (§3, §6) |
| A07 Auth Failures | Rotation + reuse detection, strict rate limits on auth (§1, §8) |
| A08 Integrity Failures | CI dependency scanning, signed webhook payloads (§7, §9) |
| A10 SSRF | Webhook URL validation with DNS pinning (§7) |

## 12. Threat Model (summary)

| Asset | Threat | Control |
|---|---|---|
| Wallet balances | Double-spend via concurrent confirm/replay | Pessimistic lock + idempotency scope + ledger unique ref + invariant tests |
| Refresh tokens | Theft, reuse after rotation | HttpOnly/secure storage, hashing, rotation, reuse detection |
| Stored files | Malicious upload, unauthorized read | Magic bytes, presigned policy, private buckets, UUID keys |
| Webhook pipeline | SSRF, forged/spoofed events, replay | URL validation + pinning, HMAC, timestamp window |
| API | Brute force, abuse, resource exhaustion | Edge rate limits, payload caps, credit-based quotas |
| Ops | Secret leakage, dependency CVEs | Secret rules, CI scanning, no-secrets-in-logs checks |

## 13. Security Testing

Required before paid users (PRD §6.2): security checklist, dependency/container scan pass, no secrets in logs, SSRF tests (including DNS rebinding case), authz matrix tests (user↔user, user↔admin), idempotency/replay tests, webhook signature tests. Suite definition: [TESTING.md](TESTING.md) §7.

## 14. Related Documents

[PRD.md](../../docs/product/PRD.md) · [API.md](../../docs/architecture/API.md) · [DATABASE.md](../../docs/architecture/DATABASE.md) · [COST_AND_RATE_LIMITS.md](../../docs/operations/COST_AND_RATE_LIMITS.md) · [TESTING.md](TESTING.md) · [ENV.md](ENV.md)