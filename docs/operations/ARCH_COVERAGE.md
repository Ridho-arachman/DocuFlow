# ARCH_COVERAGE.md — Architecture Pattern Coverage Audit

> **Owner policy (2026-12-25):** DocuFlow is a portfolio + learning project. Maximize quality using **only free options** (OSS self-hosted, free tiers, Docker DNS-style simplicity); **skip anything paid** for now. Items with no free option are marked `SKIP (paid)`.
>
> Audited against a 136-term microservices cheat-sheet (10 categories + module patterns). Status reflects docs/config as of rev 2.2.0 — **no application code exists yet**; "✅ planned" means designed + tasked, not implemented.
>
> Related: [ADR 004](../adr/004-microservices-architecture.md) · [ARCHITECTURE.md](../architecture/ARCHITECTURE.md) · [PRD.md §6.3](../product/PRD.md) (deferred-with-trigger list) · [TASKS.md](TASKS.md)

Legend: ✅ in place (design/config) · 📋 planned (tasked, no code yet) · ⏸️ deferred with trigger (PRD §6.3/ADR 004) · ➖ N/A · SKIP (paid)

## 1. API, Routing & Traffic

| Pattern | Status | Where / action | Cost |
|---|---|---|---|
| API Gateway | ✅ | Nginx edge `deploy/nginx/nginx.conf` (per-service routing, `/internal/*` 403) | free |
| Reverse Proxy / TLS | ✅ config / 📋 prod TLS | README §6.5 | free |
| Load Balancing | ✅ | Nginx upstreams; `docker compose up --scale processing=N` | free |
| Rate Limiting | ✅ dev bucket / 📋 prod values | nginx `limit_req`; prod = Redis token bucket when T-002 decides; values TBD (COST_AND_RATE_LIMITS §4) | free |
| BFF | ✅ | `/v1/web|mobile|desktop/*` per owning service (API.md §0) | free |
| API Versioning | ✅ | `/v1` rules + `/v2` policy (API.md §9→§11) | free |
| CORS | ✅ | allowlist nginx + SECURITY.md (web origins + `tauri://localhost`) | free |

## 2. Messaging, Event & Async

| Pattern | Status | Where / action | Cost |
|---|---|---|---|
| Message Queues | ✅ | RabbitMQ (compose, management UI localhost) | free |
| Pub/Sub + Event-Driven | ✅ | event catalog ARCHITECTURE §4.2; saga choreography | free |
| Dead Letter Queues | 📋 | 3 retries → DLQ + `JobFailed` (ERROR_STATES §5; T-035) | free |
| Transactional Outbox | ✅ design | per-service outbox (job_db, wallet_db) — DATABASE §3.6; ADR 001 to write at T-017 | free |
| Webhooks (outbound) | 📋 | notification service, HMAC-SHA256 + SSRF guard (SECURITY §7; T-060/061) | free |
| SSE | ✅ design | job service, nginx unbuffered location + polling fallback | free |
| WebSocket / Long polling | ➖ / ✅ | SSE chosen (PRD); polling = fallback | free |
| CDC | ⏸️ | PRD §6.3 deferred. Free OSS exists (Debezium) but needs Kafka-ish plumbing — revisit only with a real sync need | free-but-heavy |
| Schema Registry | ⏸️ | Deferred: JSON payloads + documented event catalog suffice for 5 services. Revisit trigger: payload drift bugs across teams/services. (Confluent cloud = SKIP paid; Apicurio OSS = free option if ever needed) | ⏸️ |

## 3. Database, Caching & Storage

| Pattern | Status | Where / action | Cost |
|---|---|---|---|
| Database per service | ✅ | 5 logical DBs one PG instance (`postgres/init/`); split to instances later = ops change only | free |
| Migrations / Schema versioning | ✅ | per-service SQLx migrations, expand-contract (DATABASE §7) | free |
| Partitioning | ✅ design | `wallet_ledger` monthly; dedup mechanism = T-021 (blocked gate for money code) | free |
| Indexing / Query optimization / N+1 | ✅ rules | DATABASE §5, SQLx prepared statements, no `SELECT *` | free |
| Connection pooling | ✅ | per-service pool (`DOCUFLOW_DB_MAX_CONNECTIONS`); PgBouncer only if needed later | free |
| Caching (Cache-Aside, invalidation, stampede guard) | ⏸️ conditional | Redis profile exists but adoption = T-002 decision; rules pre-written (PERFORMANCE §6: TTL jitter, no financial caching) | free (self-host Redis) |
| Read Replicas / Sharding / Replication | ⏸️ | PRD §6.3 deferred until capacity metrics justify | free-but-heavy |
| CQRS / Event Sourcing | ⏸️ | PRD §6.3: not used (ledger ≠ event sourcing). Immutable-ledger audit already covers the finance use case | free |
| CDN / Edge caching | ⏸️→📋 free tier | Cloudflare free plan at production (static/public assets only; **private MinIO files never CDN**) — task T-102 | free tier |
| Backups / restore drills | 📋 | `scripts/backup-db.sh` per-DB + T-065 restore drill; off-site = Cloudflare R2 free tier (10 GB) via rclone — T-103 | free tier |

## 4. Distributed Systems & Concurrency

| Pattern | Status | Where / action | Cost |
|---|---|---|---|
| Service Discovery | ✅ simple form | Docker DNS (`http://wallet:8082`); Consul/K8s DNS = upgrade path, not needed | free |
| Timeouts / Retries / Exponential Backoff / Circuit Breaker | ✅ design | ARCHITECTURE §7 (mandatory on inter-service hops); ERROR_STATES §7 | free |
| Idempotency | ✅✅ core | 3 layers: client `Idempotency-Key`, money calls keyed `job_id`, `processed_messages` dedupe | free |
| Distributed Transactions (2PC) | ➖ avoided | replaced by Saga (PRD/ADR guidance followed) | free |
| Saga (choreography) | ✅ design | ARCHITECTURE §5: `DEBITING`-before-debit ordering, reconcile-on-timeout, restart sweep, refund-as-new-row | free |
| Eventual Consistency / CAP | ✅ accepted | ADR 004 consequences; wallet invariants stay strong inside wallet_db | free |
| Optimistic / Pessimistic Locking | ✅ design | `wallets.version` + `SELECT … FOR UPDATE` (DATABASE §6) | free |
| Distributed Locks / Leader Election | ➖ not needed by design | outbox poller duplicates tolerated (at-least-once + dedupe); sweeps/refunds idempotent by `job_id`. Add Redis locks only if a real multi-instance conflict appears | free |
| Race Conditions / Deadlocks | ✅ tests | invariant + concurrency suite (TESTING §3/§4b); consistent lock ordering rule | free |
| Backpressure | ✅ | RabbitMQ prefetch + worker concurrency caps | free |
| Memory leaks / GC / Thread safety | ➖ Rust | ownership + `spawn_blocking` for CPU work; RAM budgets monitored (PERFORMANCE §5) | free |
| Network partitions / Clock skew | ✅ addressed | saga + reconciliation handle partitions; timestamps informational only, ordering via state machine | free |
| Fault injection | 📋 | saga failure-injection tests (TESTING §4b); **Toxiproxy for network faults = T-101 (free, high learning value)** | free |

## 5. Microservices Patterns (heavy infra)

| Pattern | Status | Where / action | Cost |
|---|---|---|---|
| Kubernetes (+ Helm, sidecars) | ⏸️→📋 growth | PRD §6.3 deferred. Free path exists: **kind/k3s experiment = T-106** (portfolio value: real orchestration without paying) | free (kind/k3s) |
| Service Mesh (mTLS, telemetry) | ⏸️ | meaningful only on K8s; after T-106, Linkerd OSS (free) is the candidate — not before | free-but-heavy |
| mTLS internal | ⏸️ | ADR 004 defers; current control = network isolation + `X-Internal-Token` (SECURITY §7b). Per-caller tokens + rotation required before paid users | free |
| Strangler Fig | ➖ | N/A — greenfield, no legacy monolith | free |
| Bulkhead | ⏸️ basic form in place | per-service container limits + pool caps = first-line bulkhead; deeper isolation at growth stage | free |
| Load Shedding | ⏸️ | rate limiting first; gateway-level shedding with mesh/K8s | free |
| gRPC internal calls | ⏸️ candidate | ARCHITECTURE §9: upgrade if traces show HTTP internal latency. **Owner decision candidate (T-107): adopt tonic/Protobuf from the start for learning value vs HTTP/JSON simplicity** | free |

## 6. DevOps, CI/CD & Infrastructure

| Pattern | Status | Where / action | Cost |
|---|---|---|---|
| CI/CD | 📋 | GitHub Actions (free for public repos): T-016 pipeline, T-066 deploy+rollback | free |
| Docker multi-stage non-root | ✅ | `deploy/Dockerfile.rust` (Lead-locked RUST_VERSION 1.85) | free |
| Build caching | ✅ | BuildKit cache mounts | free |
| Rollbacks | 📋 | documented procedure + drills (T-066/T-073) | free |
| IaC / Terraform | ⏸️ | deployment target TBD (T-004). Free options: OpenTofu (OSS) / Terraform; only once a real cloud/VPS provider is chosen | free |
| Kubernetes deploy | ⏸️ | see §5 (T-106) | free (kind) |
| Horizontal scaling | ✅ | compose `--scale`; K8s autoscaling later | free |
| Feature Flags | ⏸️ | PRD §6.3 gradual. Free OSS candidate: self-hosted Unleash (T-108, growth) — env-var flags suffice until then | free |
| Blue-Green / Canary / Rolling | ⏸️ | PRD §6.3 gradual; compose recreate = today's "rolling"; real strategy arrives with K8s/Nginx upgrade | free |
| Dependency hell / scans | 📋 | lockfiles committed, `cargo audit`/deny + container scan in CI (T-016) | free |
| WAF / DDoS protection | 📋 free tier | Cloudflare free plan at production (T-102) | free tier |

## 7. Observability, SRE & Reliability

| Pattern | Status | Where / action | Cost |
|---|---|---|---|
| Health checks / liveness-readiness | ✅ design | `/healthz` + `/readyz` per service; compose healthchecks (processing endpoint pending T-015) | free |
| Structured logging + Correlation ID | ✅ design | JSON logs, `X-Correlation-ID` Nginx→services→AMQP headers (ARCHITECTURE §8) | free |
| Metrics / Dashboards / Alerts | 📋 | Prometheus + Grafana self-hosted (T-064); Uptime Kuma ✅ running via profile | free |
| Distributed Tracing | 📋 mandatory gate | OTel → Jaeger/OTel Collector, trace context across HTTP+AMQP (T-015/T-064) | free |
| SLO / SLI | ✅ defined | PRD §6.5 (windows TBD); confirm P99 < 150 ms incl. debit hop, re-baseline T-068 | free |
| Error budgets / On-call / Postmortems | ⏸️ | team practices — solo project: alerts + postmortem doc template when first incident happens | free |
| Load testing | 📋 | financial-integrity storm + baselines (T-068); tool: k6 OSS (free) | free |
| Disaster recovery / RPO-RTO | 📋 | T-065 backup+restore drill; RPO/RTO TBD (T-004) | free |
| Chaos Engineering | ⏸️→📋 lite | formal chaos (Chaos Mesh) needs K8s; **free lite version now: Toxiproxy fault injection (T-101)** | free |
| Multi-region / Failover | ⏸️ | PRD §6.3 deferred; single VPS + backups first | free |

## 8. Security, Auth & Networking

| Pattern | Status | Where / action | Cost |
|---|---|---|---|
| Secrets management | ✅ dev / 📋 prod | runtime `.env` + gitignore + CI secret scan; prod: SOPS+age or Vault OSS (free) once T-004 picks a target — Vault HCP/Doppler = SKIP (paid) | free |
| JWT + refresh rotation, reuse detection | ✅ design | SECURITY §1/§3; JWT signing-key rotation documented | free |
| OAuth (third-party login) | ➖ | **not in PRD — not included** (no invented features) | free |
| RBAC | ✅ design | `user`/`admin`, enforced per service (JWT validated statelessly; SECURITY §7b) | free |
| TLS / Encryption in transit | ✅ edge / ⏸️ internal | TLS at Nginx (prod §6); internal mTLS deferred (see §5) | free |
| Encryption at rest | 📋 | encrypted backups (PRD §6.2); disk-level encryption = host/provider concern | free |
| CSRF / SQLi / XSS / SSRF | ✅ design | SECURITY §4/§7; SSRF validation + DNS pinning for webhooks (critical with 5 services) | free |
| gRPC / HTTP2-3 | ⏸️ | see §5 (T-107) | free |
| Admin access lockdown (VPN) | 📋 | **Tailscale free personal plan = T-104** for VPS admin access; SSH/firewall rules in README §6 | free tier |

## 9. Performance & Cost

| Pattern | Status | Where / action | Cost |
|---|---|---|---|
| Latency / P99 / tail / throughput | ✅ targets | PERFORMANCE.md + PRD §1.3; measurement campaigns T-068 | free |
| Cost optimization (credits + infra) | ✅ design | COST_AND_RATE_LIMITS (credit model, per-op resource tracking, R2-free backups) | free |
| Cold starts / Serverless | ➖ | not serverless | free |

## 10. Module-Level Patterns (cheat-sheet addendum)

| Pattern | Status | Where |
|---|---|---|
| Hexagonal / Ports & Adapters | ✅ per service | ARCHITECTURE §3 (modules inside each service crate; CI-enforced) |
| Sync vs Async communication | ✅ | ARCHITECTURE §4.1 (internal HTTP) / §4.2 (events) |
| API Aggregation | ✅ lightweight | BFF routes aggregate per client need inside owning service; no separate aggregator until payloads genuinely diverge (PRD §6.1) |
| Rate-limit algorithms (token bucket) | ✅ | Nginx dev / Redis-backed prod when adopted |
| Dual-Write Problem | ✅ solved | Transactional Outbox per service |
| Queue-Based Load Leveling | ✅ | RabbitMQ buffers bursts before processing |
| Competing Consumers | ✅ | processing replicas + prefetch + idempotent dedupe |
| Graceful Degradation | ✅ | ARCHITECTURE §7 (non-critical failures never take down money paths) |
| Correlation ID | ✅ | Nginx → all services → message headers |
| Cache patterns | ✅ rules | Cache-Aside only, non-financial, TTL+jitter (PERFORMANCE §6) — gated on T-002 |
| Saga choreography vs orchestration | ✅ chose choreography | ARCHITECTURE §5 (DAG is simple; orchestrator = unnecessary complexity now) |

## Free-tier adoption list (portfolio + learning, per owner policy)

New tasks added to [TASKS.md](TASKS.md) growth block:

| Task | What | Why free & high-value |
|---|---|---|
| T-101 | Toxiproxy fault injection in integration/E2E tests | OSS; teaches partition/timeout handling for real |
| T-102 | Cloudflare free plan: WAF + DDoS + CDN (public/static assets only) | free tier; production-grade edge story |
| T-103 | Off-site backups → Cloudflare R2 (10 GB free) via rclone cron | free tier; completes DR checklist item |
| T-104 | Tailscale (free personal) for VPS admin/panel access | free; satisfies checklist 1.2 properly |
| T-106 | kind/k3s Kubernetes experiment (deploy stack, probes, HPA) | free; unlocks mesh/rolling/canary learning later |
| T-107 | **Decision:** gRPC (tonic + Protobuf) for internal calls — now vs later | free; big learning/portfolio value vs added build complexity |
| T-108 | Self-hosted Unleash feature flags (growth) | OSS; gradual-release learning |

## SKIP (paid) — do not adopt

Confluent Cloud/Kafka-as-a-service · Datadog/New Relic · Vault HCP/Doppler/1Password Secrets Automation · AWS/GCP/Azure managed services (until a free-tier equivalent is needed and chosen) · Confluent Schema Registry cloud · Load-runner SaaS · Docker Desktop *for large organizations* (personal use stays free).

## OPEN owner decisions (blockers inside this plan)

1. **T-002 Redis** — unlocks rate-limit values, cache, (later) distributed locks.
2. **T-004 deployment target** — unlocks prod TLS, secrets manager choice, WAF/CDN hookup, RPO/RTO.
3. **T-107 gRPC now vs later** — affects API.md §10 contracts before code exists (cheapest moment to decide = now).