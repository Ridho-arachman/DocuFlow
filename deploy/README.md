# deploy/ — DocuFlow Docker Setup

Dev-first Docker stack per [ARCHITECTURE.md](../docs/architecture/ARCHITECTURE.md) §5 and [TRD.md](../docs/architecture/TRD.md) §5. Production-only concerns are listed in §6 below — they are intentionally **not** in the dev compose file.

## 1. Files

| File | Purpose |
|---|---|
| `docker-compose.yml` | Dev stack: PostgreSQL 16, RabbitMQ, MinIO (+ one-shot bucket init), optional Redis / apps / monitoring profiles |
| `Dockerfile.rust` | Multi-stage Rust image (builder → `debian:bookworm-slim`, non-root user) for both `api` and `worker` binaries via `DOCUFLOW_BIN` build arg |
| `.env.example` | Dev credentials template — copy to `.env` (git-ignored), never commit real `.env` |
| `scripts/backup-db.sh` | Local `pg_dump` → `backups/` (gzip, keep 7); header documents the production off-site cron/rclone scheme |

## 2. Quick start (dev)

```bash
cd deploy
cp .env.example .env        # adjust passwords if you want
docker compose up -d        # infra only — light stack (~1.5 GB RAM ceiling)
docker compose ps           # wait until all services are "healthy"
```

Optional profiles (add as needed, keep the stack light):

```bash
docker compose --profile redis      up -d   # Redis 7 — only after the PRD §9 decision
docker compose --profile apps       up -d   # api + worker — requires backend code (TASKS T-010+)
docker compose --profile monitoring up -d   # Uptime Kuma at http://localhost:3001
```

Local endpoints (all bound to `127.0.0.1` only):

| Service | URL | Credentials |
|---|---|---|
| API (profile apps) | http://localhost:8080 | — |
| PostgreSQL | localhost:5432 | `.env` `POSTGRES_*` |
| RabbitMQ AMQP | localhost:5672 | `.env` `RABBITMQ_*` |
| RabbitMQ mgmt UI | http://localhost:15672 | `.env` `RABBITMQ_*` |
| MinIO S3 | localhost:9000 | `.env` `MINIO_ROOT_*` |
| MinIO console | http://localhost:9001 | `.env` `MINIO_ROOT_*` |
| Redis (profile) | localhost:6379 | `.env` `REDIS_PASSWORD` |
| Uptime Kuma (profile) | http://localhost:3001 | set on first run |

Buckets `raw-uploads` and `processed-files` are created private by the one-shot `minio-init` service.

Backup/restore drill (dev): `bash scripts/backup-db.sh`, then restore into a scratch DB with `gunzip -c backups/docuflow-*.sql.gz | docker compose exec -T postgres psql -U $POSTGRES_USER -d <scratch_db>`.

## 3. Production checklist coverage (where each item lives)

| # | Checklist item | Covered by | Status |
|---|---|---|---|
| 1.1 | Non-root user in container | `Dockerfile.rust`: `docuflow` system user + `USER docuflow`; compose `security_opt: no-new-privileges` on all services | ✅ dev+prod image |
| 1.2 | Admin panels/SSH not world-open | All published ports bound to `127.0.0.1`; RabbitMQ mgmt UI, MinIO console, Kuma are localhost-only. Production VPS: add Tailscale/firewall (see §6) | ✅ dev / ⚠️ prod step §6 |
| 1.3 | `.env`/secrets at runtime, never in image | Secrets only via compose `environment` from `deploy/.env` (git-ignored); Dockerfile bakes nothing; root `.gitignore` + CI secret scan (T-016/T-067) | ✅ |
| 2.1 | Named volumes for data | `pgdata`, `rabbitmqdata`, `miniodata`, `redisdata`, `kumadata` — survive restart/update | ✅ |
| 2.2 | Off-site automated backup | `scripts/backup-db.sh` handles local dump+rotation; header + §6 document cron/rclone off-site scheme | ✅ dev / ⚠️ prod cron §6 |
| 3.1 | `restart: unless-stopped` | Set on every long-running service (`minio-init` is one-shot: `restart: "no"`) | ✅ |
| 3.2 | RAM/CPU limits | `deploy.resources.limits` per service (128M–1G, 0.5–2 CPU); worker cap leaves headroom for `image`/`lopdf` processing | ✅ |
| 3.3 | Swap on VPS | Host-level concern — documented in §6 (cannot be set from compose) | ⚠️ prod step §6 |
| 4.1 | Log rotation | `x-logging` anchor: json-file `max-size: 10m`, `max-file: 3` on every service | ✅ |
| 4.2 | Periodic image prune | Host cron — documented in §6 | ⚠️ prod step §6 |
| 5.1 | Healthchecks | postgres `pg_isready`, rabbitmq `rabbitmq-diagnostics ping`, minio `mc ready local`, redis `PING`, api `curl /healthz`, kuma TCP probe; `depends_on: condition: service_healthy` gates app startup | ✅ (worker healthcheck pending T-015 metrics endpoint) |
| 5.2 | Uptime monitoring + alerts | Uptime Kuma profile (Telegram/Discord notification supported by Kuma); Prometheus/Grafana/Jaeger arrive with T-064 per PRD | ✅ dev |

## 4. Resource budget (dev ceilings)

| Service | Memory | CPU |
|---|---:|---:|
| postgres | 512M | 1.0 |
| rabbitmq | 512M | 1.0 |
| minio | 512M | 1.0 |
| redis (optional) | 128M | 0.5 |
| api (profile apps) | 512M | 1.0 |
| worker (profile apps) | 1G | 2.0 |
| uptime-kuma (optional) | 256M | 0.5 |

Full stack with all profiles ≈ 3.4 GB ceiling — matches the PRD §1.3 rule that the <150 MB budget applies to the Rust binaries only, not the Docker stack. Real baselines come from the Week 5 load test (T-068); revisit these numbers then.

## 5. Build notes (api/worker)

- `Dockerfile.rust` uses BuildKit cache mounts (`/usr/local/cargo/registry`, `/build/target`) so rebuilds stay fast and images stay small (final stage ≈ 80 MB).
- Build requires the Cargo workspace from T-010 (`backend/Cargo.toml`, `crates/`, `apps/`) — until then keep the `apps` profile off.
- Bump `RUST_VERSION` build arg deliberately (toolchain policy decision), and `cargo build --locked` enforces the committed `Cargo.lock`.

## 6. Production-only steps (deferred, do NOT do in dev)

1. **Pin image tags** (`minio/minio`, `minio/mc`, `louislam/uptime-kuma`) to exact versions; enable imagePullPolicy discipline in CI.
2. **VPS access:** admin panels/SSH only via Tailscale (or IP-allowlisted firewall); never `0.0.0.0` binds for management ports.
3. **Swap:** create 2–4 GB swapfile on the VPS as OOM safety net.
4. **Crons:** `scripts/backup-db.sh` + `rclone`/`aws s3 cp` off-site (nightly), and `docker image prune -f` (weekly).
5. **TLS/edge:** Nginx reverse proxy with TLS termination, CORS allowlist, rate limiting, `X-Correlation-ID` injection (PRD §3.3) — not needed for localhost dev.
6. **Deploy pipeline + rollback drill:** T-066/T-073 per [IMPLEMENTATION_PLAN.md](../docs/operations/IMPLEMENTATION_PLAN.md).
7. Re-run the financial-integrity load test (T-068) and adjust §4 limits from measured baselines.

## Related

[ENV.md](../docs/engineering/ENV.md) · [TRD.md](../docs/architecture/TRD.md) · [ARCHITECTURE.md](../docs/architecture/ARCHITECTURE.md) · [TASKS.md](../docs/operations/TASKS.md) (T-010, T-011, T-016)