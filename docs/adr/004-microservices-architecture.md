# ADR 004 — Migrasi dari Modular Monolith ke Microservices

- **Status:** Accepted
- **Date:** 2026-12-24
- **Decision maker:** Owner (Ridho), dieksekusi oleh agent engineering
- **Menggantikan:** PRD v2.1.0 §3.1 "Modular Monolith First" dan §6.3 baris "Full Microservices & database per service — Ditunda"

## Konteks

PRD v2.1.0 menetapkan Modular Monolith sebagai fondasi MVP dengan alasan: konsistensi transaksi wallet/jobs/billing, kompleksitas operasional microservices yang tidak perlu di awal, dan jalur ekstraksi future melalui batas modul. Review arsitektur (Lead) menyetujui keputusan tersebut untuk setup Docker dev.

Owner kemudian memutuskan secara eksplisit (2026-12-24) bahwa DocuFlow diarsitekturkan sebagai **microservices**, mengetahui trade-off kompleksitas yang disampaikan. Keputusan ini adalah otoritas produk tertinggi untuk repo ini.

## Keputusan

1. **Topologi:** sistem dipecah menjadi layanan-layanan independen mengikuti modul domain PRD:
   - `identity` — registrasi, autentikasi, sesi/token, RBAC (DB: `identity_db`)
   - `wallet` — saldo, top-up, debit, refund, immutable ledger, tarif kredit (DB: `wallet_db`)
   - `job` — lifecycle job, init/confirm, presigned URL, SSE progres, outbox (DB: `job_db`)
   - `processing` — worker RabbitMQ consumer, konversi/kompresi gambar & PDF, resource limits (DB: `processing_db`, hanya untuk idempotensi konsumen)
   - `notification` — webhook delivery + delivery log, fan-out event (DB: `notification_db`)
   - Edge: Nginx (routing `/v1/*` per layanan, TLS, CORS, rate limit, `X-Correlation-ID`).
2. **Database per service:** setiap layanan owns skema dan databasenya sendiri. Dev: satu instance PostgreSQL 16 dengan lima database logis (`identity_db`, `wallet_db`, `job_db`, `processing_db`, `notification_db`) — isolasi logis, operasional ringan. Production dapat memecah ke instance terpisah bila kebutuhan.
3. **Komunikasi:**
   - Sinkron (internal, jaringan Docker): `job → wallet` untuk debit/refund/tarif dengan `Idempotency-Key = job_id`; `job → identity` tidak diperlukan (JWT stateless divalidasi tiap layanan).
   - Asinkron: RabbitMQ (event backbone): `job.created`, `job.progress`, `job.succeeded`, `job.failed`, `wallet.credits.debited`, `wallet.credits.refunded`, `wallet.topup.completed`. At-least-once + dedupe per konsumen (tetap berlaku).
4. **Konsistensi finansial — dari satu transaksi global menjadi Saga + idempotency:**
   - Transaksi atomik tidak lagi mungkin lintas layanan. Invariant PRD (§1.3, §6.4) **tetap wajib**: nol double-spend, saldo ≥ 0, ledger append-only.
   - `wallet-service` menjaga invarian kuat di DB-nya sendiri: `SELECT ... FOR UPDATE`, `CHECK balance >= 0`, ledger unique `(reference_id, transaction_type)` → debit/refund per `job_id` at most once, apa pun yang terjadi hulu.
   - Alur confirm (Saga koreografis): job-service → `POST wallet/internal/debit` (idempotent by `job_id`) → sukses: transaksi lokal job `QUEUED` + outbox `JobCreated` → publish. Gagal: `FAILED(INSUFFICIENT_BALANCE)`, tanpa refund.
   - **Timeout/unknown pada debit call:** job-service retry dengan key sama (aman), lalu rekonsiliasi `GET wallet/internal/debits/{job_id}`; bila ter-debit tapi enqueue gagal → `POST wallet/internal/refund` (idempotent by `job_id`). State job baru: `DEBITING` (lihat DATABASE.md).
   - **Ordering wajib (hasil review Lead, 2026-12-25):** transisi ke `DEBITING` di-commit ke job_db SEBELUM wallet di-debit — tidak pernah ada "debit tanpa job record". Crash di antara debit dan penulisan `QUEUED` dipulihkan sweep `DEBITING` saat restart job-service (attach-or-refund), dengan alert P2 untuk `DEBITING` yang macet (T-064). Refund aman terhadap delivery `job.failed` ganda karena unique constraint ledger per `job_id`. Gate: tidak ada kode debit/refund sebelum T-021 menyelesaikan dedup ledger yang terpartisi.
   - Refund karena kegagalan pemrosesan: `job.failed` → wallet refund idempotent → notification/webhook.
5. **Keamanan internal:** endpoint `/internal/*` hanya dapat dijangkau dari jaringan compose (tidak dipublikasikan via Nginx) + header `X-Internal-Token` (shared secret per pair layanan, ENV.md). Production: pertimbangkan mTLS (deferred, sesuai kebiasaan PRD §6.3).
6. **Codebase:** tetap satu Cargo workspace (monorepo), tetapi **domain per layanan tidak lagi dibagi**: `crates/<service>` masing-masing punya modul `domain/`, `application/`, `adapters/` internal; hanya `crates/common` (event envelope, correlation ID, config helpers) yang shared — tanpa business logic. Prinsip hexagonal di dalam tiap layanan tidak berubah.

## Konsekuensi

- **Positif:** scaling & deploy independen per layanan; fault isolation; ownership jelas; cocok sebagai portfolio arsitektur.
- **Negatif (diterima owner):** tidak ada lagi transaksi atomik lintas wallet/job → konsistensi eventual + saga compensation + rekonsiliasi; lebih banyak komponen dev (5 layanan + edge); observability dan tracing lintas layanan jadi wajib, bukan opsional; test surface bertambah (contract tests antar layanan); failure isolation per layanan tetapi jaringan jadi kelas kegagalan baru.
- **Invarian finansial tidak dikorbankan** — dijaga per-layanan (wallet DB) + idempotency key `job_id` di semua efek + tes konkurensi/saga (TESTING.md).

## Yang berubah di dokumen

PRD (rev 2.2.0 — seksi revisi di kepala file), ARCHITECTURE.md (rewrite topologi), DATABASE.md (mapping per DB), API.md (internal APIs), TRD.md (layout workspace), SECURITY.md (§internal auth), TESTING.md (contract tests), ENV.md (DB URL per layanan + internal token), `docker-compose.yml` + `docker-compose.dev.yml` + `docker/` (compose per layanan + Kong gateway + postgres init), TASKS.md & IMPLEMENTATION_PLAN.md (fase revisi).

## Trigger evaluation ulang

Bila lima layanan terbukti overkill untuk skala aktual (mis. tim solo + trafik kecil), owner dapat kembali ke monolith modular — kode per layanan sudah terisolasi sehingga konsolidasi lebih murah daripada sebaliknya.