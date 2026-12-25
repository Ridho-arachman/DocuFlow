# DocuFlow Docker Setup (microservices, rev 2.2.0)

Dev-first Docker stack per [ARCHITECTURE.md](docs/architecture/ARCHITECTURE.md) and [ADR 004](docs/adr/004-microservices-architecture.md): **five services** (identity, wallet, job, processing, notification) + Nginx edge + infrastructure. Production-only concerns are in §6 — intentionally **not** in the dev compose file.

## 1. Files

| File | Purpose |
|---|---|
| `docker-compose.yml` | Infra (PostgreSQL 16 with 5 logical DBs, RabbitMQ, SeaweedFS S3 + one-shot private-bucket init — [ADR 005](docs/adr/005-s3-seaweedfs-dev-storage.md)) + 5 service binaries + optional `redis` / `monitoring` profiles (in `docker-compose.dev.yml`) |
| `docker-compose.dev.yml` | Dev override: Nginx edge on `127.0.0.1:8080`, optional `redis` / `monitoring` profiles |
| `Dockerfile` | Multi-stage (rust builder with cache mounts → `debian:bookworm-slim` runtime), non-root user `docuflow`; binary selected via `DOCUFLOW_BIN` build arg |
| `docker/nginx/nginx.conf` | Dev edge: path routing per service, `X-Correlation-ID` injection, CORS allowlist (localhost:5173 + tauri), strict rate-limit bucket for `/v1/auth/`, SSE location (unbuffered), `/internal/*` blocked (403) |
| `docker/postgres/init/01-databases.sql` | Creates `identity_db`, `wallet_db`, `job_db`, `processing_db`, `notification_db` on first boot |
| `.env.dev.example` | Dev credentials template — copy to `.env.dev` (git-ignored), never commit the real one |
| `.env.example` | Env example (safe to commit) |
| `scripts/backup-db.sh` | `pg_dump` per service DB → `backups/<stamp>/` (gzip, keep 7 sets); header documents the production off-site cron/rclone scheme |

## 2. Quick start (dev)

```bash
cp .env.dev.example .env.dev   # adjust passwords/secrets if you want
docker compose -f docker-compose.yml -f docker-compose.dev.yml up -d      # infra only — light
docker compose -f docker-compose.yml -f docker-compose.dev.yml up -d --build   # + services (builds the backend/ Cargo workspace)
docker compose -f docker-compose.yml -f docker-compose.dev.yml ps         # wait until healthy
```

Optional profiles:

```bash
docker compose -f docker-compose.yml -f docker-compose.dev.yml --profile redis      up -d   # Redis 7 — only after the PRD §9 decision
docker compose -f docker-compose.yml -f docker-compose.dev.yml --profile monitoring up -d   # Uptime Kuma at http://localhost:3001
```

Endpoints (dev):

| What | Where | Notes |
|---|---|---|
| **API edge** | http://localhost:8080 | The only published app port. Routes: `/v1/auth/*`→identity, `/v1/*/wallet|ledger/*`→wallet, `/v1/*/jobs/*`→job (SSE `/events` unbuffered), `/v1/*/webhooks/*`→notification, `/v1/admin/tariffs/*`→wallet |
| Service ports | internal only | 8081–8084 on the compose network; NOT published, `/internal/*` blocked at edge |
| PostgreSQL | internal only | 5 logical DBs; creds `.env.dev` `POSTGRES_*` |
| RabbitMQ | internal only | `.env.dev` `RABBITMQ_*` |
| SeaweedFS S3 | internal only | `.env.dev` `DOCUFLOW_S3_*`; buckets `raw-uploads`, `processed-files` (private); no web console — inspect via `docker compose exec seaweedfs weed shell` (ADR 005) |
| Redis (profile) | localhost:6379 | `.env.dev` `REDIS_PASSWORD` |
| Uptime Kuma (profile) | http://localhost:3001 | set on first run |

Backup/restore drill (dev): `bash scripts/backup-db.sh`; restore per DB, e.g.
`gunzip -c backups/<stamp>/wallet_db.sql.gz | docker compose -f docker-compose.yml -f docker-compose.dev.yml exec -T postgres psql -U $POSTGRES_USER -d wallet_db`.

## 3. Production checklist coverage

| # | Checklist item | Covered by | Status |
|---|---|---|---|
| 1.1 | Non-root user in container | `Dockerfile`: `docuflow` system user + `USER docuflow`; compose `security_opt: no-new-privileges` everywhere | ✅ |
| 1.2 | Admin panels not world-open | All published ports on `127.0.0.1`; RabbitMQ UI, Kuma localhost-only; `/internal/*` returns 403 at the edge. Production VPS: Tailscale/firewall (§6) | ✅ dev / ⚠️ prod §6 |
| 1.3 | `.env`/secrets at runtime, never in image | Secrets only via compose `environment` from `.env.dev` (git-ignored); Dockerfile bakes nothing; CI secret scan (T-016/T-067) | ✅ |
| 2.1 | Named volumes for data | `pgdata`, `rabbitmqdata`, `seaweedfsdata`, `redisdata`, `kumadata` — survive restart/update | ✅ |
| 2.2 | Off-site automated backup | `scripts/backup-db.sh` (all 5 DBs) + documented cron/rclone off-site scheme | ✅ dev / ⚠️ prod cron §6 |
| 3.1 | `restart: unless-stopped` | Every long-running service (`seaweedfs-init` one-shot: `restart: "no"`) | ✅ |
| 3.2 | RAM/CPU limits | `deploy.resources.limits` per service (128M–1G, 0.5–2 CPU) | ✅ |
| 3.3 | Swap on VPS | Host-level — §6 (cannot be set from compose) | ⚠️ prod §6 |
| 4.1 | Log rotation | `x-logging` anchor: json-file 10m × 3 on every service | ✅ |
| 4.2 | Periodic image prune | Host cron — §6 | ⚠️ prod §6 |
| 5.1 | Healthchecks | postgres/rabbitmq/seaweedfs/redis healthchecks; nginx `/nginx-health`; identity/wallet/job/notification `curl /healthz`; `depends_on: condition: service_healthy` gates startup. Processing healthcheck pending T-015 metrics endpoint | ✅ |
| 5.2 | Uptime monitoring | Uptime Kuma profile (Telegram/Discord notifications); Prometheus/Grafana/Jaeger with T-064 | ✅ dev |

## 4. Resource budget (dev ceilings)

| Service | Memory | CPU |
|---|---:|---:|
| postgres (5 DBs) | 512M | 1.0 |
| rabbitmq | 512M | 1.0 |
| seaweedfs | 512M | 1.0 |
| nginx | 128M | 0.5 |
| identity | 256M | 0.5 |
| wallet | 512M | 1.0 |
| job | 512M | 1.0 |
| processing | 1G | 2.0 |
| notification | 256M | 0.5 |
| redis (optional) | 128M | 0.5 |
| uptime-kuma (optional) | 256M | 0.5 |

Stack total ≈ 4.4 GB ceiling; infra-only ≈ 1.5 GB. PRD §1.3's <150 MB budget applies to each Rust service binary, not the stack. Real baselines from load test T-068 — revisit then.

## 5. Build notes

- `Dockerfile` uses BuildKit cache mounts (`/usr/local/cargo/registry`, `/build/target`) — fast rebuilds, small final image (~80 MB).
- Build requires the Cargo workspace from T-010 (`backend/crates/<service>`, `backend/apps/`) — present since T-010 landed.
- One image recipe for all five binaries (`DOCUFLOW_BIN` arg); RUST_VERSION pinned/locked at Lead review — bump deliberately.

## 6. Production-only steps (deferred, do NOT do in dev)

1. **Pin image tags** (`louislam/uptime-kuma`; `chrislusf/seaweedfs:4.59` already pinned) to exact versions.
2. **VPS access:** admin panels/SSH only via Tailscale (or IP-allowlisted firewall).
3. **Swap:** 2–4 GB swapfile on the VPS as OOM safety net.
4. **Crons:** `backup-db.sh` + rclone/aws s3 off-site (nightly); `docker image prune -f` (weekly).
5. **TLS/edge:** real certs in Nginx, production CORS from env, Redis-backed rate limits with per-platform values (COST_AND_RATE_LIMITS.md §4), scope SSE buffering rules per location.
6. **Internal security upgrade:** per-caller internal tokens + rotation; evaluate mTLS between services (ADR 004 defers it until evidence).
7. **Deploy pipeline + rollback drill:** T-066/T-073 per [IMPLEMENTATION_PLAN.md](docs/operations/IMPLEMENTATION_PLAN.md); per-service blue-green is the natural fit once CI exists.
8. Re-run financial-integrity load test (T-068) — confirm P99 < 150 ms now includes the job→wallet debit hop; adjust §4 limits from measured baselines.

## Related

[ENV.md](docs/engineering/ENV.md) · [TRD.md](docs/architecture/TRD.md) · [ARCHITECTURE.md](docs/architecture/ARCHITECTURE.md) · [ADR 004](docs/adr/004-microservices-architecture.md) · [TASKS.md](docs/operations/TASKS.md) (T-010, T-011, T-016)
