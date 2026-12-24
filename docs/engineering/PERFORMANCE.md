# PERFORMANCE.md — DocuFlow Performance Budgets & Targets

> PRD-confirmed targets are marked **Confirmed**. Everything else is `TBD` — PRD §6.5/§9 explicitly require baselines from load tests before numeric targets are set. Do not invent numbers; this file is updated when measurements exist.

## 1. Confirmed Targets (PRD §1.3, §6.5)

| Metric | Target | Measurement rule |
|---|---|---|
| Financial integrity under load | 0% balance discrepancy (no lost/double credits, no negative balance) | invariant + concurrency + failure-injection tests |
| Confirm endpoint latency | P99 < 150 ms | metadata validation + wallet debit hop + job_db transaction + outbox insert (rev 2.2.0 measurement set — re-baseline in T-068); **excludes** binary upload time and file processing |
| Core API availability | ≥ 99.9% | measurement window, maintenance exclusions, and method: **TBD** (must be agreed, PRD §6.5) |
| Rust binary RAM | < 150 MB **per application binary** (API, worker measured separately) | validated under representative load; NOT the whole Docker stack (PostgreSQL/RabbitMQ/MinIO/observability excluded from this budget) |

## 2. API Latency Targets

| Endpoint class | Target | Status |
|---|---|---|
| `jobs/init`, `jobs/confirm`, wallet read | P99 < 150 ms | Confirmed (confirm); others **[Recommendation]** same class |
| Auth (login/refresh) | P95 < 300 ms (Argon2id dominates) | **[Recommendation]** pending measurement |
| Ledger/job history reads | P95 < 200 ms with index-backed pagination | **[Recommendation]** pending measurement |
| Static/web assets | served via Nginx/CDN-when-needed; LCP budget TBD | TBD |

## 3. Database Performance

- Connection pool sized per process (API and worker separately); pool max: **TBD** via load test.
- Every list endpoint is index-backed and cursor-paginated (no offset scans) — see [DATABASE.md](../../docs/architecture/DATABASE.md) §5.
- Wallet rows are hot under concurrency: row-level `FOR UPDATE` only, transactions kept short (DB-local work only, no network calls inside).
- Slow-query log threshold: 100 ms **[Recommendation]**; weekly review during growth phase.
- `wallet_ledger` partitioning by month keeps history scans bounded; partition pruning must be verified in EXPLAIN tests.

## 4. Queue Throughput & Worker Concurrency

| Parameter | Value |
|---|---|
| Prefetch count per worker | TBD — start 1–10, tune by load test (backpressure, PRD §3.3) |
| Worker replicas | scale-out lever; job reliability targets (success %, queue time, processing duration, retry rate, DLQ rate) set **after baseline load test** (PRD §6.5) |
| Per-job CPU/mem limit | TBD (PRD §9) — enforced via worker resource config once decided |
| Expected per-op processing time | TBD — measure in Week 3 spike; record here |

Queue health SLIs (alert on symptoms, PRD §6.2): queue depth, oldest message age, retry count, consumer health, DLQ rate.

## 5. Memory & Resource Limits

- API and worker budgets measured separately under stated load (PRD §6.5) — never combined with infrastructure.
- Upload path: large files never buffered in API RAM (presigned direct-to-MinIO) — this is an architectural guarantee, keep it.
- Worker: image dimension caps and PDF page/count caps TBD (PRD §9) prevent decompression-bomb memory blowups.

## 6. Caching Strategy

- **Cache-aside only for non-financial or slightly-stale-tolerant reads** (PRD §6.1). Balance/ledger ALWAYS read from PostgreSQL.
- TTL with jitter to avoid stampede; explicit invalidation on write.
- Redis is conditional (PRD §9): if absent, cache layer is process-local with small TTL or omitted — do not build cache-dependent features before the decision.
- Redis-outage fallback must not corrupt balances or halt non-cache-dependent core functions (PRD §6.2).

## 7. Load Testing Plan

See [TESTING.md](TESTING.md) §8. Required campaigns:
1. **Financial integrity load** (correctness): concurrent confirm/top-up/refund storms — gate for paid users.
2. **Latency baseline**: P50/P95/P99 per endpoint class → fills §2 TBDs.
3. **Queue throughput/soak**: sustained job submission → worker concurrency, queue lag curves → fills §4 TBDs.
4. **Resource profile**: RAM/CPU of API and worker binaries under load → validates §1 budget, fills pool-size TBDs.

## 8. Performance Monitoring

- Metrics: request duration histograms (by route), DB pool saturation, queue depth/age, worker job duration by operation code, cache hit ratio (when Redis adopted).
- Dashboards in Grafana (PRD stack); alerts on symptoms (latency SLO burn, queue age, error rate), not raw CPU.
- Correlation ID + traces (OTel) for per-request bottleneck analysis.

## 9. Frontend Performance

- Web bundle: initial JS budget TBD (suggest ≤ 200KB gzipped as working target — **[Recommendation]**, confirm at scaffold).
- Job lists: virtualize only if > 200 rows appear in practice — not before.
- SSE updates applied without full-page re-render; polling fallback interval: 5s with jitter **[Recommendation]**.
- Core Web Vitals targets: TBD (no PRD values; set after first real-traffic baseline if/when analytics exist).

## 10. Related Documents

[PRD.md](../../docs/product/PRD.md) · [ARCHITECTURE.md](../../docs/architecture/ARCHITECTURE.md) · [DATABASE.md](../../docs/architecture/DATABASE.md) · [TESTING.md](TESTING.md) · [COST_AND_RATE_LIMITS.md](../../docs/operations/COST_AND_RATE_LIMITS.md)