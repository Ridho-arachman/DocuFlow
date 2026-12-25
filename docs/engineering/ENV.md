# ENV.md — Configuration & Environment Variables

> **Never commit real secrets.** This file lists variable *names* and purposes only; values in `.env` are local/dev. Production secret mechanism: **TBD** with deployment target (PRD §9). Prefix convention: `DOCUFLOW_` for all app variables (avoids collisions).

## 1. Environment Separation

| Env | Purpose | Data | Secrets |
|---|---|---|---|
| `development` | local dev via docker-compose | synthetic/seed | dev-only, disposable |
| `staging` | pre-production validation, rollback drills (Week 5–6) | masked/synthetic | real-format, rotated |
| `production` | live users | real | secret manager / platform secrets |

`DOCUFLOW_ENV` selects the config profile; startup **fails fast** on missing/invalid required variables (validation at boot, not at first use — [Recommendation]).

## 2. Variable Catalog

### 2.1 Application core (per service, rev 2.2.0)
| Variable | Example (dev) | Required | Notes |
|---|---|---|---|
| `DOCUFLOW_ENV` | `development` | yes | `development\|staging\|production` |
| `DOCUFLOW_SERVICE_NAME` | `docuflow-wallet` | yes | per binary; used in logs/metrics/traces |
| `DOCUFLOW_IDENTITY_ADDR` | `0.0.0.0:8081` | identity | bind address per service (compose sets 8081–8084) |
| `DOCUFLOW_WALLET_ADDR` | `0.0.0.0:8082` | wallet | |
| `DOCUFLOW_JOB_ADDR` | `0.0.0.0:8083` | job | |
| `DOCUFLOW_NOTIFICATION_ADDR` | `0.0.0.0:8084` | notification | |
| `DOCUFLOW_PUBLIC_BASE_URL` | `http://localhost:8000` | job | Kong gateway base URL for presigned URLs |
| `DOCUFLOW_LOG_LEVEL` | `info` | no | `debug\|info\|warn\|error` |
| `DOCUFLOW_SHUTDOWN_GRACE_SECS` | `30` | no | graceful drain (PRD §6.2 deploy row) |

### 2.1b Microservices (ADR 004)
| Variable | Example (dev) | Required by | Notes |
|---|---|---|---|
| `DOCUFLOW_DATABASE_URL` | `postgres://docuflow:…@postgres:5432/wallet_db` | all | **each service points at its OWN database** — cross-service DB access is forbidden |
| `DOCUFLOW_JWT_SECRET` | *(secret)* | all | symmetric JWT secret: identity signs, all services validate |
| `DOCUFLOW_INTERNAL_TOKEN` | *(secret)* | job, processing (callers); wallet, job, notification (callees) | `X-Internal-Token` for `/internal/v1/*`; dev: single value — prod: per-caller + rotation (SECURITY.md §7b) |
| `DOCUFLOW_WALLET_INTERNAL_URL` | `http://wallet:8082` | job | debit/refund/reconcile/tariff calls |
| `DOCUFLOW_JOB_INTERNAL_URL` | `http://job:8083` | processing | status/progress/result reporting |

### 2.2 PostgreSQL
| Variable | Example (dev) | Notes |
|---|---|---|
| `DOCUFLOW_DATABASE_URL` | `postgres://docuflow:docuflow@localhost:5432/docuflow` | SQLx; separate credentials per env |
| `DOCUFLOW_DB_MAX_CONNECTIONS` | `10` | pool size per process (API/worker separately — [PERFORMANCE.md](PERFORMANCE.md) §3) |

### 2.3 RabbitMQ
| Variable | Example (dev) | Notes |
|---|---|---|
| `DOCUFLOW_RABBITMQ_URL` | `amqp://docuflow:docuflow@localhost:5672/%2f` | |
| `DOCUFLOW_WORKER_PREFETCH` | `4` | backpressure; value TBD by load test |
| `DOCUFLOW_WORKER_CONCURRENCY` | `4` | processing tasks per worker |
| `DOCUFLOW_JOB_MAX_RETRIES` | `3` | confirmed policy (PRD §3.3), configurable |

### 2.4 S3 object storage (dev: SeaweedFS — [ADR 005](../adr/005-s3-seaweedfs-dev-storage.md))
| Variable | Example (dev) | Notes |
|---|---|---|
| `DOCUFLOW_S3_ENDPOINT` | `http://localhost:9000` | SeaweedFS S3 gateway (dev) |
| `DOCUFLOW_S3_REGION` | `us-east-1` | dummy for SeaweedFS |
| `DOCUFLOW_S3_ACCESS_KEY_ID` | *(secret)* | |
| `DOCUFLOW_S3_SECRET_ACCESS_KEY` | *(secret)* | |
| `DOCUFLOW_S3_RAW_BUCKET` | `raw-uploads` | confirmed name |
| `DOCUFLOW_S3_PROCESSED_BUCKET` | `processed-files` | confirmed name |
| `DOCUFLOW_PRESIGN_UPLOAD_TTL_SECS` | `300` | confirmed: 5 minutes |
| `DOCUFLOW_PRESIGN_DOWNLOAD_TTL_SECS` | `600` | TBD value, configurable |

### 2.5 Redis (conditional — only if PRD §9 decision adopts Redis)
| Variable | Example (dev) | Notes |
|---|---|---|
| `DOCUFLOW_REDIS_URL` | `redis://localhost:6379` | optional; app must run without it until decided |

### 2.6 Auth / security
| Variable | Example (dev) | Notes |
|---|---|---|
| `DOCUFLOW_JWT_SECRET` | *(secret)* | or asymmetric key pair — decide in Week 1 |
| `DOCUFLOW_ACCESS_TOKEN_TTL_SECS` | `900` | TBD (SECURITY.md §1 recommendation: 15 min) |
| `DOCUFLOW_REFRESH_TOKEN_TTL_DAYS` | `30` | TBD (recommendation: 30) |
| `DOCUFLOW_CSRF_SECRET` | *(secret)* | web flow |
| `DOCUFLOW_CORS_ORIGINS` | `http://localhost:5173,tauri://localhost` | allowlist, no wildcards with credentials |
| `DOCUFLOW_WEBHOOK_SIGNING_SECRET_PEPPER` | *(secret)* | server-side HMAC pepper if used |

### 2.7 Observability
| Variable | Example (dev) | Notes |
|---|---|---|
| `DOCUFLOW_OTEL_EXPORTER_OTLP_ENDPOINT` | `http://localhost:4317` | OTel collector |
| `DOCUFLOW_METRICS_ADDR` | `0.0.0.0:9090` | Prometheus scrape |
| `DOCUFLOW_SERVICE_NAME` | `docuflow-api` / `docuflow-worker` | per binary |

### 2.8 Client (web) build-time
| Variable | Notes |
|---|---|
| `VITE_API_BASE_URL` | public API base; **never** a secret |

## 3. Secret Handling Rules

1. `.env*` files are git-ignored (`.gitignore` already exists — verify pattern covers `backend/.env`, `clients/**/.env`).
2. `.env.example` (this catalog, dummy values) IS committed and must be updated in the same PR as any variable change.
3. Production secrets: injected via platform secret manager / orchestrator secrets (mechanism TBD); never baked into images.
4. Secret scanning in CI blocks commits containing credentials (PRD §6.2 security row).
5. Rotatable secrets: JWT signing key, S3 keys, webhook pepper — rotation procedure documented before production.

## 4. Configuration Validation

- Boot sequence: load env → validate required present + types/ranges → fail with a message naming the missing variable (never log its value) → connect dependencies → readiness probe green.
- Worker and API share the same config loader from `crates/` (no duplicated env parsing).

## 5. Local Setup (development)

1. Copy `.env.example` → `backend/.env` (dev values).
2. `docker compose -f docker-compose.yml -f docker-compose.dev.yml up` → PostgreSQL, RabbitMQ, SeaweedFS (+ Redis profile optional).
3. `cargo run -p docuflow-apps --bin <identity|wallet|job|processing|notification>` from `backend/` (or `docker compose --profile apps up -d --build`).
4. Run migrations (command documented at Week 1 implementation; recorded in README then).
5. Web client: `npm run dev` in `clients/web-desktop/`.

## 6. Related Documents

[TRD.md](../../docs/architecture/TRD.md) · [SECURITY.md](SECURITY.md) · [ARCHITECTURE.md](../../docs/architecture/ARCHITECTURE.md) · [AGENTS.md](../../AGENTS.md)