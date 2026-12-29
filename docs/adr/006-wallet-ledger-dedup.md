# ADR 006 — Mekanisme dedup `wallet_ledger` pada tabel terpartisi (dedup guard non-partitioned)

- **Status:** Accepted
- **Date:** 2026-12-29
- **Decision maker:** Agent engineering (T-021), rekomendasi Lead; invarian merujuk PRD §1.3/§6.4 dan DATABASE.md §3.4
- **Menggantikan:** sketsa `ALTER TABLE wallet_ledger ADD CONSTRAINT ... UNIQUE (reference_id, transaction_type) WHERE transaction_type = 'DEBIT'/'REFUND'` pada ADR 002 §4 — constraint itu tidak dapat diterapkan pada tabel terpartisi tanpa menyertakan partition key. **Keputusan saga ADR 002 tetap berlaku**; hanya bagian sketsa constraint ledger yang disempurnakan di sini.

## Konteks

`wallet_ledger` (wallet_db, T-020) di-partisi per bulan berdasarkan `created_at` (`PARTITION BY RANGE`), dengan `PRIMARY KEY (id, created_at)`. Prinsip PostgreSQL yang menjadi batasan keras (diulangi di DATABASE.md §3.4 dan PRD):

> Unique constraint pada partitioned table **harus mencakup seluruh partition key**.

Invarian finansial yang harus dijaga secara struktural (PRD §1.3 zero double-spend, ADR 002 §4–§5):

- **At-most-once DEBIT per `job_id`** — debit internal `job → wallet` di-retry/duplikat tidak boleh menghasilkan dua baris DEBIT.
- **At-most-once REFUND per `job_id`** — duplicate delivery `job.failed` tidak boleh menghasilkan dua REFUND.
- Debit lalu refund untuk job yang sama **valid** (transaction_type berbeda) — guard tidak boleh over-block.

Masalah desain: unique key bisnis `(reference_id, transaction_type)` tidak bisa dipasang langsung di `wallet_ledger` karena harus menyertakan `created_at`. Pilihan yang tampak — `UNIQUE (reference_id, transaction_type, created_at)` — **tidak cukup**: `created_at` adalah waktu eksekusi (`NOW()`), sehingga duplicate yang datang pada timestamp berbeda (retry saga, duplicate event) akan lolos, termasuk duplicate yang mendarat di **partisi bulan yang berbeda**.

Temuan saat verifikasi T-021 (live, PostgreSQL 16): implementasi trigger T-020 memakai `ON CONFLICT (reference_id, transaction_type) DO NOTHING` di dalam trigger function — konflik **ditelan diam-diam** dan INSERT ledger tetap commit. Terbukti violates invariant: dua baris DEBIT untuk satu `job_id` (sum amount −1000 untuk satu charge −500). Trigger harus **menolak** duplicate, bukan menelan konflik.

## Keputusan

### 1. Opsi A — dedup guard non-partitioned (dipilih)

Dua objek di wallet_db, dibuat dalam migrasi `20261229000004_create_wallet_ledger.up.sql`:

1. **`wallet_ledger_dedup`** — tabel **non-partitioned**, `PRIMARY KEY (reference_id, transaction_type)` + kolom `created_at` informasional. Karena non-partitioned, unique key berlaku **global lintas seluruh partisi** ledger.
2. **Trigger `wallet_ledger_dedup_insert`** (`AFTER INSERT ... FOR EACH ROW`) — fungsi `wallet_ledger_dedup_trigger()` meng-insert key baris baru ke tabel dedup. Konflik PK → `unique_violation` (**SQLSTATE 23505**, constraint `wallet_ledger_dedup_pkey`) → statement INSERT `wallet_ledger` di-abort/rollback. **Tanpa `ON CONFLICT`** — menelan konflik berarti menerima duplicate (bug T-020, diperbaiki di T-021).

Sifat mekanisme: type-agnostic pada `(reference_id, transaction_type)` — DEBIT/REFUND per `job_id` maupun TOPUP per `payment_ref` terlindungi dengan jalur kode yang sama.

### 2. Opsi B — partition-consistent key (ditolak)

Alternative yang dieksplorasi: membuat unique constraint di `wallet_ledger` yang konsisten dengan partisi (mis. generated column + `UNIQUE (..., created_at)`). Ditolak karena:

- `created_at` tidak deterministik per job (waktu eksekusi) — duplicate dengan timestamp berbeda lolos;
- satu-satunya cara unique constraint partitioned mengekspresikan uniqueness global adalah membuat partition key konstan per key bisnis — artinya membatalkan partisi berbasis waktu yang dibutuhkan untuk retensi/pruning;
- tidak ada manfaat yang tersisa setelah kompleksitas ditambahkan.

### 3. Perbaikan implementasi (T-021)

Trigger pada migrasi `20261229000004` diperbaiki **in-place**: klausa `ON CONFLICT ... DO NOTHING` dihapus dari `wallet_ledger_dedup_trigger()`. Alasan in-place (bukan migrasi fix baru): migrasi masih pre-release dalam siklus pengembangan yang sama (committed 2026-12-29), belum pernah deploy ke environment bersama — hanya container dev ephemeral; satu migrasi = satu status skema final yang benar; down-migration tidak berubah (trigger/function/table tetap di-drop).

**Rollback note untuk environment yang sudah meng-apply versi lama:** jalankan ulang pasangan down+up migrasi `20261229000004`, atau terapkan langsung body fungsi yang benar via `CREATE OR REPLACE FUNCTION wallet_ledger_dedup_trigger()` (DDL di migrasi).

### 4. Konsekuensi concurrency

PK pada `wallet_ledger_dedup` memberi serialisasi alami: dua transaksi konkuren dengan key sama — satu menang, lainnya mendapat 23505; jika transaksi pertama rollback, key bebas dan transaksi kedua berhasil. At-most-once terjaga tanpa locking tambahan di luar `SELECT ... FOR UPDATE` pada baris wallet (ADR 002 §1).

### 5. Retensi

`wallet_ledger_dedup` tumbuh satu baris kecil per `(reference_id, transaction_type)` dan **tidak di-prune** bersama partisi ledger (baris dedup tidak boleh dihapus sebelum partisi ledger-nya — jika tidak, key bisa dipakai ulang). Ukurannya linear terhadap jumlah transaksi dan dapat diterima; jika suatu saat menjadi masalah, cleanup harus melalui migrasi expand/contract + ADR (DATABASE.md §7).

## Bukti (tests)

`backend/crates/wallet/tests/ledger_dedup.rs` — integration test PostgreSQL 16, seluruh migrasi wallet di-apply **fresh** ke schema terisolasi per test (TESTING.md §3), dijalankan dengan `DOCUFLOW_TEST_DATABASE_URL` (CI: service `postgres:16-alpine` di job `test`):

| Test | Membuktikan |
|---|---|
| `duplicate_debit_per_job_is_rejected` | DEBIT kedua per job_id ditolak 23505; count = 1; sum = −500 (bukan −1000) |
| `duplicate_debit_across_partitions_is_rejected` | duplicate di **partisi bulan berbeda** tetap ditolak — kunci masalah tabel terpartisi |
| `duplicate_refund_per_job_is_rejected` | REFUND kedua per job_id ditolak; count = 1; sum = +500 |
| `debit_then_refund_for_same_job_is_allowed` | DEBIT→REFUND job yang sama valid (tidak over-block) |
| `distinct_references_are_not_blocked` | job berbeda tidak saling memblokir; TOPUP duplicate per payment_ref juga ditolak |
| `splitter_tests::*` (2 unit test) | splitter statement SQL (dollar-quote aware) benar |

**Regression-test-first (TESTING.md §10):** sebelum perbaikan trigger, 4 dari 5 skenario rejection **FAILED** (duplicate diterima — bukti bug double-spend); sesudah perbaikan, **7/7 PASS**.

## Konsekuensi

### Positif

- **Invariant struktural di database**, bukan bergantung pada logika aplikasi — duplicate debit/refund mustahil commit, termasuk lintas partisi dan lintas concurrency.
- Sederhana: satu tabel kecil + satu trigger; tanpa generated key, tanpa perubahan strategi partisi.
- Error deterministik (23505) yang mudah dipetakan aplikasi ke kode error idempotent-replay (single mapping point, ERROR_STATES.md).
- Debit→refund job yang sama dan multi-job tetap lancar (guard tepat pada key bisnis).

### Negatif / trade-off diterima

- **Write amplification kecil:** setiap INSERT ledger menyentuh dua tabel dalam transaksi yang sama (baris deduptiny). Diterima — korektness > satu insert kecil.
- **Dua objek harus konsisten:** trigger menjamin; jika trigger sengaja dinonaktifkan, invariant hilang — larangan disable trigger harus ikut dokumentasi migrasi.
- **Pesan error menyebut `wallet_ledger_dedup_pkey`,** bukan nama tabel ledger — aplikasi memetakan SQLSTATE 23505 ke kode error bisnis, bukan menampilkan pesan mentah.
- **Migrasi T-020 diamendemen in-place** (lihat §3) — jejak audit ada di git + CHANGELOG + ADR ini.

## Referensi

- [ADR 002](002-saga-refund.md) — saga + refund tepat sekali (§4 sketsa constraint disempurnakan oleh ADR ini; §1/§2/§3/§5–6 tetap)
- [ADR 004](004-microservices-architecture.md) — database per service (wallet_db memiliki ledger + dedup guard)
- [DATABASE.md](../architecture/DATABASE.md) §3.4 (mekanisme terresolved), §7 (migrasi), §8 (invarian)
- [PRD.md](../product/PRD.md) §1.3 (0% discrepancy), §6.4 (idempotency)
- [TESTING.md](../engineering/TESTING.md) §3 (integration DB), §10 (regression test first)
- [ARCHITECTURE.md](../architecture/ARCHITECTURE.md) §5 (saga, not one transaction)
- [ERROR_STATES.md](../engineering/ERROR_STATES.md) — pemetaan 23505 → kode error

## Trigger evaluasi ulang

- Jika pruning/retensi ledger mensyaratkan cleanup baris dedup → desain expand/contract + ADR baru (jangan hapus dedup sebelum partisi ledger-nya).
- Jika throughput wallet_db menjadi bottleneck karena double-insert (tidak diharapkan — insert tiny, satu PK lookup).
- Jika muncul kebutuhan unique scope selain `(reference_id, transaction_type)` → gunakan `idempotency_keys` (DATABASE.md §3.5), jangan modifikasi guard ini.