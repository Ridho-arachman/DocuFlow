# PRODUCT REQUIREMENTS DOCUMENT (PRD)

**Project Name:** DocuFlow — Full-Stack Multi-Platform Prepaid Credit Document & Media Engine  
**Version:** 2.2.0 (Microservices Edition)  
**Target Audience:** Global Remote Engineering Recruiters, Senior Full-Stack & Backend Engineers, System Architects

## Revision 2.2.0 — Perubahan Arsitektur (Keputusan Owner, 2026-12-24)

Keputusan owner: arsitektur diubah dari **Modular Monolith** (v2.1.0 §3.1) menjadi **Microservices** dengan database per layanan. Detail penuh: [docs/adr/004-microservices-architecture.md](../adr/004-microservices-architecture.md).

- **Seksinya diganti oleh rev 2.2.0:** §3.1 (Modular Monolith First), §3.2 (struktur monorepo — kini lima layanan `identity`, `wallet`, `job`, `processing`, `notification` + edge Nginx), §3.3 (modul dalam satu backend → layanan independen), §6.1 baris Architecture, §6.3 baris "Full Microservices & database per service — Ditunda", dan Week 1 §7.
- **Tetap berlaku penuh (tidak berubah):** seluruh aturan finansial — tarif kredit §4.1, skema wallet/ledger/idempotency §5.3–§5.5, invariant §1.3 (0% selisih saldo, saldo ≥ 0), ledger immutable, refund sebagai transaksi baru, at-least-once + idempotent consumer, SLO §6.5, security §6.2. Invariant finansial kini dijaga **per layanan** (wallet DB + idempotency key `job_id`) dengan **Saga compensation + rekonsiliasi**, bukan satu transaksi global.
- **Konvensi baca:** bagian manapun di bawah ini yang masih menyebut "Modular Monolith" adalah teks historis v2.1.0; yang berlaku adalah rev 2.2.0 dan ARCHITECTURE.md.

## Primary Tech Stack

- **Backend:** Rust (Axum, SQLx, Tokio, AWS SDK for S3, OpenTelemetry)
- **Architecture:** Modular Monolith; API dan file worker adalah proses/deployment terpisah dari satu codebase dan satu domain model, bukan tiga microservices independen pada MVP.
- **Data:** PostgreSQL 16 sebagai source of truth; Redis 7 untuk cache/rate-limit/pub-sub bila dibutuhkan; MinIO (S3-Compatible) untuk object storage.
- **Async Processing:** RabbitMQ untuk antrean pekerjaan file; Transactional Outbox untuk menjembatani transaksi PostgreSQL dan publish event.
- **Gateway & Observability:** Nginx, Prometheus, Grafana, Jaeger / OpenTelemetry Collector.
- **Web Client (MVP):** React + TypeScript + Tailwind CSS (Astro dapat digunakan bila kebutuhan rendering konten memang memerlukannya).
- **Desktop Client (Phase 2):** Tauri + Rust.
- **Mobile Client (Phase 3):** Flutter atau React Native / Expo; pilih satu setelah MVP, bukan membangun keduanya.

## 1. Executive Summary & Product Vision

### 1.1 Problem Statement

1. **Server Bottleneck:** Pemrosesan file CPU-bound (kompresi gambar resolusi tinggi, konversi media, penggabungan dan optimasi PDF) yang dijalankan secara sinkron di server web utama menyebabkan thread blocking, lonjakan latensi, dan kegagalan sistem saat trafik meningkat.
2. **Rigid Pricing:** Model langganan tetap (flat monthly subscription) merugikan pengguna dengan kebutuhan pemrosesan file yang fluktuatif.
3. **Multi-Platform Friction:** Pengguna modern membutuhkan akses mulus di berbagai perangkat: batch processing cepat di Desktop, manajemen tagihan lengkap di Web, serta pemrosesan foto/dokumen instan di Mobile tanpa menguras baterai atau paket data seluler.

### 1.2 Product Solution

DocuFlow adalah platform SaaS end-to-end berbasis kredit prabayar (pay-as-you-go) untuk konversi, kompresi, dan otomasi dokumen. Pengguna membeli paket kredit digital dan menggunakannya untuk memproses file secara asinkron di seluruh perangkat (Web, Desktop, Mobile). Sistem menjamin akurasi saldo nol-selisih (zero double-spending), pengembalian kredit otomatis saat tugas gagal (Saga compensation), serta pembaruan progres secara real-time.

### 1.3 Service Level Objectives (SLOs) & Metrics

- **Financial Integrity:** 0% selisih saldo (zero lost credits / zero negative balance) pada pengujian beban tinggi.
- **API Ingestion Latency:** P99 latensi konfirmasi tugas < 150 ms (unggahan file besar menggunakan Direct-to-Storage Presigned URL).
- **Availability:** Availability API inti ≥ 99.9% pada jendela pengukuran yang didefinisikan, dengan graceful degradation untuk dependensi non-kritis.
- **Resource Footprint:** Tetapkan baseline dan budget RAM per proses (API, worker, broker, database, cache) melalui benchmark; target < 150 MB hanya boleh berlaku untuk binary aplikasi Rust, bukan seluruh stack Docker, dan harus divalidasi dengan beban representatif.

## 2. User Personas & Multi-Platform Journeys

1. **Web User (Billing & Single-File Dashboard):**
   - Mendaftar, login menggunakan sesi aman (HttpOnly Cookie + CSRF protection), membeli paket kredit (Top-Up dengan Idempotency Key), memantau riwayat mutasi buku besar (Immutable Ledger), dan mengonversi file tunggal dengan indikator progres real-time (SSE).
2. **Desktop Power User (Tauri App — Batch Mode):**
   - Menggunakan aplikasi native ringan berbasis Rust (Tauri) untuk memilih puluhan file dari folder lokal sekaligus (Batch Processing), mengunggah secara paralel langsung ke MinIO, dan menerima notifikasi sistem operasi (Native OS Notification) saat selesai.
3. **Mobile User (Flutter / React Native — On-the-Go Mode):**
   - Login dengan Bearer Token Rotation di Secure Storage, memotret dokumen atau memilih gambar dari galeri, mengompresi ke WebP atau menggabungkannya menjadi PDF dengan mode hemat kuota (compact JSON payload), lalu mengunduh atau membagikan hasilnya.
4. **Platform Administrator (RBAC Role: admin):**
   - Mengatur tarif kredit per jenis operasi, memantau metrik kesehatan sistem di Grafana, serta menginspeksi pesan gagal di Dead Letter Queue (DLQ).

## 3. End-to-End System Architecture

### 3.1 Architecture Decision: Modular Monolith First

**Keputusan MVP:** DocuFlow dimulai sebagai Modular Monolith dengan satu codebase backend Rust, satu PostgreSQL sebagai source of truth, dan batas modul domain yang tegas. API server dan file worker boleh dijalankan sebagai proses/container terpisah untuk mengisolasi beban CPU, tetapi keduanya bukan microservices independen dan tidak memiliki database terpisah pada tahap MVP.

Alasan keputusan:
- Domain wallet, job, dan billing membutuhkan konsistensi transaksi yang kuat. Satu database menghindari kompleksitas transaksi lintas database.
- Pemrosesan gambar/PDF memang perlu asynchronous dan terisolasi dari request API, tetapi kebutuhan itu tidak otomatis mengharuskan seluruh domain dipecah menjadi microservices.
- Modularisasi, Ports & Adapters, kontrak event, dan pemisahan proses worker memberi jalur ekstraksi layanan di masa depan tanpa membayar biaya operasional microservices sejak awal.

**Kriteria ekstraksi menjadi microservices:** lakukan hanya bila ada bukti kebutuhan, misalnya skala worker berbeda jauh dari API, tim berbeda membutuhkan ownership/deploy independen, domain memiliki kebutuhan availability/keamanan khusus, atau bottleneck terukur tidak dapat ditangani dengan scaling proses dalam satu sistem.

### 3.2 Monorepo Structure (`docuflow-platform/`)

```text
docuflow-platform/
├── backend/                        # Rust Cargo Workspace (Modular Monolith)
│   ├── Cargo.toml
│   ├── crates/
│   │   ├── domain/                 # Entities, value objects, domain rules/events
│   │   ├── application/            # Use cases, ports, transaction boundaries
│   │   ├── adapters/               # SQLx, RabbitMQ, Redis, S3, email/webhook adapters
│   │   └── observability/           # Structured logs, metrics, tracing
│   └── apps/
│       ├── api/                    # Axum HTTP API, auth, BFF endpoints, SSE
│       └── worker/                 # RabbitMQ consumers, file processing engine
├── clients/
│   ├── web-desktop/                # Shared UI (React/Astro + Tailwind) + Tauri Rust Bridge
│   │   ├── src/                    # Kode antarmuka bersama (Web & Desktop)
│   │   ├── src-tauri/              # Konfigurasi & Native API Desktop (Batch FS, OS Notif)
│   │   └── package.json
│   └── mobile/                     # Flutter / React Native App (Android & iOS)
│       └── lib/                    # Auth Secure Storage, Camera/Gallery Picker, SSE Client
├── deploy/
│   ├── docker-compose.yml          # API + worker + PostgreSQL + RabbitMQ + MinIO; Redis opsional
│   ├── nginx/nginx.conf            # Reverse proxy, TLS, CORS, rate limiting
│   └── k8s/                        # Opsional; dipakai saat kebutuhan operasional membenarkan K8s
└── docs/
    ├── PRD.md                      # Dokumen spesifikasi lengkap ini
    └── adr/                        # Architecture Decision Records (001-outbox, 002-saga, dll.)
```

### 3.3 Modul Backend dan Ports & Adapters

Backend menerapkan Modular Monolith dengan prinsip Hexagonal Architecture (Ports & Adapters). Domain/application tidak boleh bergantung langsung pada Axum, SQLx, RabbitMQ, Redis, atau MinIO. Dependensi eksternal diakses melalui port/interface dan adapter.

Modul domain awal:
- **Identity & Access:** registrasi, autentikasi, sesi/token, RBAC.
- **Wallet & Ledger:** saldo, top-up, debit, refund, immutable ledger.
- **Jobs:** lifecycle job, validasi, reservasi/debit kredit, status dan hasil.
- **File Processing:** validasi file, konversi/kompresi, batas resource worker.
- **Notifications & Integrations:** SSE dan webhook delivery.

Proses deployment MVP:
1. **API application:** HTTP API, autentikasi, BFF endpoint, presigned URL, SSE.
2. **Worker application:** RabbitMQ consumer dan pemrosesan file. Worker dapat diskalakan terpisah dari API.
3. **Infrastructure adapters:** PostgreSQL, RabbitMQ, MinIO, serta Redis bila diperlukan.

1. **Edge Reverse Proxy (Nginx):**
   - Reverse proxy, TLS termination, Load Balancing antar-replika, penyuntikan header X-Correlation-ID, proteksi CORS dinamis (mengizinkan domain Web dan protokol `tauri://localhost`), serta Rate Limiting (Token Bucket di Redis) dengan batas berbeda per platform.
2. **Modul Identity & Wallet (dalam backend yang sama):**
   - **Storage:** PostgreSQL (schema/domain wallet) + Redis opsional untuk cache/rate limit. PostgreSQL tetap menjadi source of truth.
   - **Fungsi:** Autentikasi (Argon2 hashing, JWT dengan Refresh Token Rotation, RBAC), pengelolaan dompet & Immutable Ledger, transaksi Top-Up & Debit dengan Idempotency Key dan Pessimistic Locking (`SELECT ... FOR UPDATE`), Transactional Outbox Poller, serta proses refund kompensasi melalui use case domain saat tugas gagal permanen.
3. **Modul API, Jobs, Storage & Real-Time (dalam API application):**
   - **Storage & Broker:** MinIO (S3-compatible) + RabbitMQ; Redis Pub/Sub hanya jika diperlukan untuk fan-out progres SSE lintas instance.
   - **Fungsi:** Menerapkan pola BFF (Backend for Frontend) via routing spesifik (`/v1/web/*`, `/v1/mobile/*`, `/v1/desktop/*`), menerbitkan Presigned Upload & Download URL ke MinIO, validasi keamanan file (magic bytes & anti-SSRF pada URL webhook), memanggil use case Wallet secara internal; Timeout/Retry/Circuit Breaker hanya digunakan untuk dependensi jaringan eksternal, mengalirkan progres via Server-Sent Events (SSE), serta mengirim Webhook bertanda tangan HMAC-SHA256.
4. **Worker application (proses terpisah, codebase dan database tetap sama):**
   - **Broker & Storage:** RabbitMQ Consumer + MinIO + PostgreSQL untuk status job/ledger melalui application use cases.
   - **Fungsi:** Berjalan sebagai beberapa kontainer paralel (Competing Consumers) dengan pengaturan prefetch count (Backpressure). Mengunduh file dari MinIO, mengeksekusi pemrosesan CPU-bound menggunakan crate Rust (`image` untuk konversi/kompresi gambar, `lopdf` untuk manipulasi PDF), mengunggah hasil ke bucket `processed-files`, menangani kegagalan dengan Retry (3x jeda bertingkat) sebelum membuang ke Dead Letter Queue (DLQ) dan memicu event `JobFailed`.

## 4. Functional Requirements & Multi-Platform Specifications

### 4.1 Credit Tariff & Supported Operations

| Operation Code | Input → Output | Credit Cost | Processing Engine | Target Platform |
|---|---|---:|---|---|
| `IMG_TO_WEBP` | PNG / JPG → WebP (Optimized) | 1 Credit | Rust `image` crate | Web, Desktop, Mobile |
| `IMG_RESIZE` | PNG / JPG → Thumbnail / Custom Size | 1 Credit | Rust `image` crate | Web, Desktop, Mobile |
| `PDF_COMPRESS` | PDF → Compressed PDF | 3 Credits | Rust `lopdf` / Ghostscript | Web, Desktop, Mobile |
| `PDF_MERGE` | Multiple PDFs → Single Merged PDF | 5 Credits | Rust `lopdf` | Desktop (Batch), Web, Mobile |

### 4.2 Direct-to-Storage Upload Flow (Presigned URL)

Untuk mencegah file berukuran besar membebani RAM backend dan menjaga stabilitas unggahan di jaringan seluler:

1. **Init (`POST /v1/{platform}/jobs/init`):** Klien mengirim metadata file (`filename`, `mime_type`, `size_bytes`, `operation`). Server memvalidasi kecukupan saldo dan mengembalikan `job_id` + `presigned_upload_url` (berlaku 5 menit).
2. **Direct Upload (`PUT <presigned_upload_url>`):** Klien (Web/Desktop/Mobile) mengunggah binary file langsung ke MinIO bucket `raw-uploads`.
3. **Confirm & Debit (`POST /v1/{platform}/jobs/{job_id}/confirm`):** Dilengkapi header `Idempotency-Key`. Server memverifikasi keberadaan file di MinIO, memotong kredit melalui modul Wallet, dan memublikasikan tugas ke antrean RabbitMQ melalui Transactional Outbox.

### 4.3 Multi-Platform Client Specifications

#### A. Web Application (Astro / React + TypeScript)

- **Auth & Security:** Menggunakan HttpOnly; Secure; SameSite=Strict Cookie untuk Refresh Token + CSRF Token header.
- **Fitur Utama:** Dashboard saldo real-time, simulator Top-Up kredit, Drag-and-Drop file tunggal, pelacakan progres via EventSource (SSE), tabel riwayat transaksi Ledger, serta pengaturan URL Webhook untuk developer.

#### B. Desktop Application (Tauri — Shared UI + Rust Native Bridge)

- **Auth & Security:** Menggunakan OS Keychain / Secure Storage untuk menyimpan Refresh Token.
- **Fitur Eksklusif Desktop:**
  - **Batch Folder Processing:** Pengguna memilih banyak file sekaligus dari file explorer lokal; Tauri mengunggah secara paralel (maksimal 3 unggahan bersamaan) menggunakan Presigned URL.
  - **Auto-Save & Native Notification:** File hasil konversi dapat otomatis diunduh ke folder tujuan lokal disertai notifikasi sistem operasi native.

#### C. Mobile Application (Flutter / React Native)

- **Auth & Security:** Menggunakan `flutter_secure_storage` / `expo-secure-store` untuk rotasi JWT.
- **Fitur Eksklusif Mobile:**
  - **BFF Compact Payload (`/v1/mobile/*`):** Respons JSON dipangkas hanya memuat field esensial untuk menghemat kuota internet.
  - **Scan-to-PDF & Instant Compress:** Mengambil foto dokumen langsung dari kamera HP, menggabungkannya menjadi satu PDF atau mengompresi ukuran foto sebelum dibagikan lewat aplikasi pesan instan.

## 5. Database Schema Design (PostgreSQL 16)

### 5.1 `users`

- `id` (UUID, PK)
- `email` (VARCHAR, Unique, Indexed)
- `password_hash` (VARCHAR — Argon2id)
- `role` (VARCHAR: `'user'` | `'admin'`)
- `created_at` (TIMESTAMPTZ)

### 5.2 `refresh_tokens` (Token Rotation & Revocation)

- `id` (UUID, PK)
- `user_id` (UUID, FK → `users.id`, Indexed)
- `token_hash` (VARCHAR, Unique)
- `platform` (VARCHAR: `'web'` | `'desktop'` | `'mobile'`)
- `revoked` (BOOLEAN, Default false)
- `expires_at` (TIMESTAMPTZ)

### 5.3 `wallets`

- `user_id` (UUID, PK, FK → `users.id`)
- `balance` (BIGINT, Constraint CHECK (`balance >= 0`))
- `version` (INT, Default 1)
- `updated_at` (TIMESTAMPTZ)

### 5.4 `wallet_ledger` (Immutable Audit Trail, Partitioned by Month)

- `id` (UUID, PK)
- `user_id` (UUID, Indexed)
- `amount` (BIGINT — Positif untuk TOPUP/REFUND, negatif untuk DEBIT)
- `transaction_type` (VARCHAR: `'TOPUP'` | `'DEBIT'` | `'REFUND'`)
- `reference_id` (VARCHAR, Indexed — `payment_ref` atau `job_id`)
- `created_at` (TIMESTAMPTZ, Partition Key)

### 5.5 `idempotency_keys`

- `key` (VARCHAR, PK)
- `user_id` (UUID)
- `response_status` (INT)
- `response_body` (JSONB)
- `expires_at` (TIMESTAMPTZ)

### 5.6 `outbox_events` (Transactional Outbox Pattern)

- `id` (UUID, PK)
- `aggregate_type` (VARCHAR: `'JOB'`)
- `aggregate_id` (UUID)
- `event_type` (VARCHAR: `'JobCreated'`)
- `payload` (JSONB)
- `status` (VARCHAR: `'PENDING'` | `'PUBLISHED'`, Indexed)
- `created_at` (TIMESTAMPTZ)

### 5.7 `jobs` (Job Lifecycle & Processing State)

- `id` (UUID, PK)
- `user_id` (UUID, FK → `users.id`, Indexed)
- `operation_code` (VARCHAR)
- `status` (VARCHAR dengan state transition yang tervalidasi)
- `source_object_key` (VARCHAR, Unique)
- `result_object_key` (VARCHAR, Nullable)
- `input_size_bytes` (BIGINT)
- `credits_charged` (BIGINT)
- `failure_code` (VARCHAR, Nullable; jangan menyimpan detail sensitif)
- `created_at`, `updated_at`, `completed_at` (TIMESTAMPTZ)

### 5.8 `processed_messages` (Consumer Idempotency)

- `consumer_name` (VARCHAR)
- `message_id` (UUID)
- `processed_at` (TIMESTAMPTZ)
- Primary key gabungan (`consumer_name`, `message_id`) untuk mencegah efek bisnis diproses dua kali.

### 5.9 `webhook_deliveries`

- `id` (UUID, PK)
- `user_id` (UUID, FK → `users.id`, Indexed)
- `event_id` (UUID, Indexed)
- `target_url` (TEXT)
- `status` (VARCHAR: `PENDING`, `DELIVERED`, `FAILED`)
- `attempt_count` (INT)
- `next_attempt_at` (TIMESTAMPTZ)
- `last_http_status` (INT, Nullable)
- `created_at`, `updated_at` (TIMESTAMPTZ)

**Constraint penting:** `idempotency_keys` harus memiliki unique scope yang mencakup principal/user, endpoint atau operation, dan key; jangan mengandalkan `key` global saja. `wallet_ledger` juga perlu unique constraint pada referensi transaksi bisnis yang mencegah debit/refund untuk `job_id` yang sama tercatat berulang. Penentuan partisi bulanan harus mempertimbangkan bahwa unique constraint PostgreSQL pada tabel partitioned umumnya harus menyertakan partition key.

## 6. Architecture Patterns, Reliability & Production Readiness

### 6.1 Pola yang menjadi bagian dari MVP

| Area | Pola/konsep | Penerapan konkret | Prioritas |
|---|---|---|---|
| Architecture | Modular Monolith, Hexagonal Architecture, Ports & Adapters | Modul Identity, Wallet, Jobs, Processing, Integrations; domain/application terpisah dari adapter infrastruktur. | Core |
| API & Traffic | Reverse Proxy, API Versioning, CORS, Rate Limiting | Nginx di edge; `/v1`; CORS allowlist; rate limit per IP/user/endpoint. | Core |
| API composition | BFF/API Aggregation | Endpoint disesuaikan kebutuhan klien; hindari service BFF terpisah sebelum payload/flow benar-benar berbeda. | Core/Conditional |
| Async | Synchronous vs Asynchronous Communication, Queue-Based Load Leveling, Competing Consumers | Request API sinkron untuk validasi dan konfirmasi; file processing asinkron melalui RabbitMQ; worker paralel dengan concurrency limit. | Core |
| Reliable messaging | Transactional Outbox, Dual-Write protection, Idempotent Consumer, DLQ | Tulis perubahan job/ledger dan outbox dalam satu transaksi PostgreSQL; publisher mengirim event; consumer deduplikasi berdasarkan event/job ID. | Core |
| Wallet consistency | Immutable Ledger, DB constraints, Pessimistic Locking, Idempotency | Saldo tidak boleh negatif; debit/refund dan ledger dalam transaksi; `SELECT ... FOR UPDATE`; request key unik per user dan operasi. | Core |
| Resilience | Timeout, bounded Retry + Exponential Backoff, Circuit Breaker, Graceful Degradation | Terapkan hanya pada panggilan jaringan; retry hanya operasi aman/idempotent; fitur non-kritis tidak boleh menjatuhkan wallet/job API. | Core |
| Storage | Presigned URL, file validation, lifecycle/retention | Binary file tidak melewati API server; verifikasi ukuran, MIME dan magic bytes; lifecycle untuk file sementara. | Core |
| Cache | Cache-Aside, TTL jitter, Cache Invalidation | Hanya untuk data non-finansial atau pembacaan yang boleh sedikit stale; saldo/ledger dibaca dari PostgreSQL. | Conditional |
| Observability | Correlation ID, Structured Logs, Metrics, Distributed Tracing, Health Checks | Satu correlation ID dari HTTP hingga event/worker; trace context diteruskan melalui message headers. | Core |
| Testing | Unit, Integration, Contract, Load, Failure-path tests | Uji invariant saldo, duplikasi event, worker crash, retry, DLQ, dan restore backup. | Core |
| Delivery | CI/CD, Docker, Rollback, Build Cache | Pipeline test/build/scan; deploy bertahap sesuai kemampuan platform; prosedur rollback terdokumentasi. | Core |

### 6.2 Production readiness sebelum menerima pengguna berbayar

| Area | Persyaratan | Kriteria penerimaan |
|---|---|---|
| Database backup & DR | Backup otomatis terenkripsi, retensi ditetapkan, restore diuji berkala. | Ada bukti restore; target RPO/RTO ditetapkan dan diuji. |
| Security | Secrets tidak disimpan di repo; TLS; password hashing Argon2id; refresh token rotation/revocation; least privilege; validasi upload; SSRF protection untuk webhook. | Security checklist dan dependency/container scan lulus; tidak ada secret di log. |
| Webhook delivery | HMAC signature, timestamp/replay protection, timeout, retry dengan backoff, delivery log, dan secret rotation. | Endpoint penerima dapat memverifikasi signature; event duplikat aman ditangani. |
| Queue operations | Queue depth, oldest message age, retry count, consumer health, DLQ alert dan prosedur replay. | Alarm terpasang; replay DLQ tidak menyebabkan debit/refund ganda. |
| Cache & rate limit | Definisi key, TTL, invalidation, batas fallback saat Redis gagal. | Redis outage tidak membuat saldo salah atau menghentikan fungsi inti yang tidak membutuhkannya. |
| Deploy & config | Environment separation, migration strategy, readiness/liveness, graceful shutdown, rollback. | Deploy dan rollback diuji di staging; worker berhenti tanpa kehilangan message yang belum di-ack. |
| SRE | SLI untuk availability, latency, error rate, queue lag, dan keberhasilan job; alert berbasis gejala. | Dashboard dan runbook tersedia; target SLO punya jendela pengukuran. |

### 6.3 Pola yang ditunda sampai ada kebutuhan terukur

| Pola/teknologi | Keputusan MVP | Alasan / pemicu evaluasi ulang |
|---|---|---|
| Full Microservices & database per service | Ditunda | Pecah hanya jika ownership, scaling, isolation, atau deployment independen benar-benar diperlukan. |
| Kubernetes, Helm, Service Mesh, Sidecar, mTLS internal | Ditunda | Mulai dari Docker Compose dan deployment sederhana; adopsi saat kompleksitas operasional membenarkan. |
| CQRS dan Event Sourcing | Tidak digunakan | Query model dan ledger relasional cukup untuk kebutuhan awal; ledger immutable bukan berarti seluruh sistem harus event-sourced. |
| CDC, Schema Registry, Kafka, gRPC | Ditunda | Belum ada kebutuhan integrasi/event volume yang membenarkannya. |
| Sharding, Multi-Region, Read Replicas | Ditunda | Pertimbangkan berdasarkan metrik kapasitas, RTO/RPO, dan kebutuhan geografis. |
| CDN/Edge Cache | Untuk aset publik saat dibutuhkan | File privat hasil proses harus tetap memakai akses terotorisasi/presigned URL; jangan cache data privat sembarangan. |
| Blue-Green/Canary, Feature Flags | Bertahap | Tambahkan sesuai kemampuan platform deploy dan kebutuhan release safety. |
| Bulkhead & Load Shedding | Tahap growth | Mulai dengan pool/concurrency limit dan rate limit; tambahkan isolasi lebih lanjut jika ada bukti noisy-neighbor. |
| Optimistic Locking | Selektif | Berguna untuk update non-finansial dengan konflik rendah; wallet memakai transaksi/locking yang eksplisit. |

### 6.4 Aturan konsistensi dan lifecycle job

- Status job minimal: `CREATED`, `UPLOAD_PENDING`, `UPLOADED`, `QUEUED`, `PROCESSING`, `SUCCEEDED`, `FAILED`, `CANCELLED`, `EXPIRED`.
- Transisi status harus divalidasi di application/domain layer; status terminal tidak boleh kembali ke status aktif tanpa operasi kompensasi yang eksplisit.
- Definisikan kapan kredit di-debit: rekomendasi MVP adalah debit saat konfirmasi upload dan enqueue berhasil dicatat secara atomik di PostgreSQL; jika job gagal permanen, refund dicatat sebagai transaksi ledger baru, bukan menghapus debit.
- Retry pemrosesan tidak boleh menimbulkan debit/refund baru. Gunakan `job_id` sebagai kunci idempotensi untuk efek pemrosesan dan kompensasi.
- Outbox publisher boleh mengirim event lebih dari sekali; consumer wajib menganggap delivery at-least-once dan melakukan deduplikasi.
- File sementara dan hasil memiliki ownership, masa retensi, aturan penghapusan, dan pemeriksaan akses yang jelas.

### 6.5 SLO, SLI, dan pengukuran

- **Financial Integrity:** tidak ada saldo negatif, debit ganda, atau refund ganda pada invariant tests, concurrency tests, dan failure-injection tests.
- **API Latency:** P99 target < 150 ms untuk endpoint konfirmasi yang hanya melakukan validasi metadata, transaksi DB, dan pencatatan outbox. Pengukuran tidak memasukkan waktu upload binary ke object storage atau waktu pemrosesan file.
- **Availability:** target awal 99.9% untuk API inti setelah definisi window, pengecualian maintenance, dan metode pengukuran disepakati.
- **Job Reliability:** ukur persentase job sukses, durasi antrean, processing duration, retry rate, dan DLQ rate; tetapkan target numerik setelah baseline load test.
- **Resource Budget:** ukur API dan worker secara terpisah pada beban yang dinyatakan. Jangan menggabungkan konsumsi PostgreSQL, RabbitMQ, Redis, MinIO, dan observability ke target RAM binary aplikasi.

## 7. Delivery Roadmap (MVP First)

Roadmap ini memprioritaskan satu alur produk yang benar-benar selesai dan dapat diuji. Desktop dan Mobile bukan syarat untuk memvalidasi MVP pertama.

- **Week 1 — Domain & Backend Foundation:** Cargo workspace, modular boundaries, migration, konfigurasi lokal Docker Compose, model user/wallet/job, auth dasar, dan ADR untuk keputusan arsitektur.
- **Week 2 — Wallet & Financial Correctness:** immutable ledger, transaksi debit/top-up/refund, idempotency, constraints, locking, serta concurrency/invariant tests.
- **Week 3 — Upload & Async Processing:** presigned upload MinIO, lifecycle job, Transactional Outbox, RabbitMQ, worker, retry, idempotent consumer, dan DLQ.
- **Week 4 — Web MVP:** dashboard akun/saldo, upload, status/progress SSE atau polling fallback, riwayat ledger, dan hasil unduhan terotorisasi.
- **Week 5 — Security & Operations:** webhook signing/delivery, rate limiting, observability, backup/restore test, health checks, CI/CD, load test, dan runbook.
- **Week 6 — Hardening & Release Candidate:** failure-path tests, worker crash/restart, duplicate message tests, security review, UX polish, dokumentasi, serta staging deployment dan rollback drill.

**Phase 2 — Desktop:** Tauri shared UI, batch folder processing, concurrency cap, auto-save, dan native notification setelah API dan worker stabil.

**Phase 3 — Mobile:** pilih Flutter atau React Native/Expo (satu saja), secure token storage, kamera/galeri, upload hemat data, dan lifecycle background yang sesuai platform.

**Growth phase:** evaluasi Redis wajib/tidak, CDN, read replica, autoscaling, Kubernetes, microservices extraction, dan strategi deployment lanjutan berdasarkan metrik produksi—bukan sekadar daftar teknologi.

---

## 8. Acceptance Criteria (Definition of Done)

Sebuah fitur dianggap selesai jika:
1. Acceptance criteria fungsional dan validasi input terpenuhi.
2. Jalur sukses, gagal, timeout, retry, dan duplicate request sudah diuji sesuai risikonya.
3. Operasi finansial menjaga invariant saldo dan menghasilkan ledger audit yang konsisten.
4. Log, metric, dan trace memiliki konteks yang cukup tanpa membocorkan token, file content, atau data sensitif.
5. Migration, konfigurasi, dokumentasi API, dan prosedur rollback diperbarui.
6. Akses file privat diverifikasi dan file sementara mengikuti kebijakan retensi.
7. Perubahan yang memengaruhi arsitektur dicatat dalam Architecture Decision Record (ADR).

## 9. Open Decisions / Items to Finalize

Hal berikut harus diputuskan sebelum implementasi terkait dimulai; PRD tidak mengasumsikan jawabannya:
- Payment provider dan alur verifikasi webhook pembayaran untuk top-up kredit.
- Maksimum ukuran file, jumlah file per batch, format PDF/image yang didukung, dan batas CPU/memori per job.
- Retensi raw upload, hasil, dan audit log; kebijakan penghapusan akun/data.
- Pilihan satu framework mobile untuk Phase 3.
- Deployment target, budget infrastruktur, target RPO/RTO, serta target SLO job setelah load test.
- Apakah Redis diperlukan sejak MVP untuk rate limiting/pub-sub, atau dapat dimulai dengan alternatif lebih sederhana.

---

PRD versi 2.1.0 menetapkan Modular Monolith sebagai fondasi MVP, pemrosesan file asinkron sebagai komponen yang dipisahkan secara operasional, dan microservices/Kubernetes sebagai evolusi berbasis kebutuhan terukur.
