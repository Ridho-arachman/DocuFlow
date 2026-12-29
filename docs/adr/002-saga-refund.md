# ADR 002 — Saga Pattern & Refund Policy untuk Konsistensi Finansial

- **Status:** Accepted
- **Date:** 2026-12-29
- **Decision maker:** Agent engineering (implementasi pola yang sudah disetujui di ADR 004)
- **Menggantikan:** —

## Konteks

ADR 004 memutuskan **database per service** (wallet_db terpisah dari job_db), sehingga **tidak ada lagi transaksi atomik global** antara wallet dan job saat konfirmasi. Namun, PRD §1.3 dan §6.4 tetap mensyaratkan **invarian finansial keras**:

- **Zero double-spend:** Satu job hanya boleh didebit sekali
- **Balance ≥ 0:** Saldo tidak boleh negatif
- **Immutable ledger:** Tidak ada UPDATE/DELETE pada ledger, koreksi = compensating entry
- **Refund tepat sekali:** Satu job yang gagal = tepat satu REFUND

Masalah yang harus dipecahkan:
1. Bagaimana menjaga konsistensi finansial tanpa transaksi atomik lintas service?
2. Bagaimana menangani timeout/unknown saat memanggil wallet dari job service?
3. Bagaimana memastikan refund tepat sekali, bahkan saat ada duplicate events?
4. Bagaimana recover dari crash di tengah saga (mis. debit berhasil tapi job tidak ter-enqueue)?

Pola **Saga koreografis** + **idempotency key** + **rekonsiliasi** dipilih karena:
- Tidak require distributed transactions (2PC) yang lambat dan kompleks
- Invarian dijaga **per-service** (wallet_db) + idempotency cross-service
- Crash recovery deterministic: semua state dapat direkonisiliasi

## Keputusan

### 1. Hard invariants di wallet_db (strong consistency)

Wallet service menjaga invarian finansial **di dalam transaksi wallet_db sendiri**:

```rust
// Wallet debit use case (wallet_db transaction)
let mut tx = wallet_db.begin().await?;

// 1. Lock wallet row (pessimistic locking)
let wallet = sqlx::query!(
    "SELECT * FROM wallets WHERE user_id = $1 FOR UPDATE",
    user_id
).fetch_one(&mut *tx).await?;

// 2. Check balance >= 0 (CHECK constraint di DB, tapi cek di app untuk error message)
if wallet.balance < amount {
    return Err(Error::InsufficientBalance);
}

// 3. Insert ledger (append-only)
sqlx::query!(
    "INSERT INTO wallet_ledger (id, user_id, amount, transaction_type, reference_id, created_at)
     VALUES ($1, $2, $3, 'DEBIT', $4, NOW())",
    uuid::Uuid::new_v4(), user_id, -amount, job_id
).execute(&mut *tx).await?;

// 4. Update balance
sqlx::query!(
    "UPDATE wallets SET balance = balance - $1, updated_at = NOW() WHERE user_id = $2",
    amount, user_id
).execute(&mut *tx).await?;

// 5. Insert outbox event (SATU TRANSAKSI dengan #1-4)
sqlx::query!(
    "INSERT INTO outbox_events 
     (id, aggregate_type, aggregate_id, event_type, payload, status)
     VALUES ($1, 'WALLET', $2, 'CreditsDebited', $3, 'PENDING')",
    uuid::Uuid::new_v4(), user_id, serde_json::to_value(&event)?
).execute(&mut *tx).await?;

tx.commit().await?;
```

**Jaminan:**
- `CHECK balance >= 0` di database
- `SELECT ... FOR UPDATE` mencegah race condition
- Ledger unique constraint `(reference_id, transaction_type)` mencegah duplicate DEBIT per job_id

### 2. Saga koreografis: confirm flow

**Flow normal (happy path):**

```
1. Client → POST /v1/jobs/{id}/confirm (Idempotency-Key dari client)
2. Job service: validate state, fetch tariff dari wallet service
3. Job service: COMMIT job_db transaction: UPLOADED → DEBITING (MANDATORY ORDERING)
4. Job service → Wallet service: POST /internal/v1/debit (Idempotency-Key = job_id)
5. Wallet service: debit sukses (wallet_db transaction atomic)
6. Job service: COMMIT job_db transaction: DEBITING → QUEUED + outbox JobCreated
7. Outbox poller → RabbitMQ → Processing service consume
```

**Flow gagal (insufficient balance):**

```
1-3. Sama seperti di atas
4. Job service → Wallet service: POST /internal/v1/debit
5. Wallet service: ERROR insufficient_balance (tidak ada debit, tidak ada refund)
6. Job service: COMMIT job_db transaction: DEBITING → FAILED(INSUFFICIENT_BALANCE)
7. Client receives 402 Payment Required
```

**Flow timeout/unknown:**

```
1-3. Sama seperti di atas
4. Job service → Wallet service: POST /internal/v1/debit
5. Timeout atau network error (status tidak diketahui)
6. Job service: retry debit dengan SAME Idempotency-Key (aman, idempotent)
7. Jika masih gagal: GET /internal/v1/debits/{job_id} untuk rekonsiliasi
8. Jika ter-debit: finish ke QUEUED + outbox
9. Jika tidak ter-debit ATAU job tidak bisa proceed: POST /internal/refund
10. Job status: FAILED (dengan refund jika ter-debit)
```

### 3. Mandatory ordering: DEBITING commit BEFORE wallet call

**Aturan keras (Lead review 2026-12-25, note 1):**

Transisi ke `DEBITING` di-commit ke job_db **SEBELUM** wallet di-debit. Tidak pernah ada "debit tanpa job record".

**Alasan:**
- Jika crash setelah debit tapi sebelum commit QUEUED, job service bisa sweep DEBITING jobs saat restart
- DEBITING adalah state yang **visible dan alertable** (P2 ops signal jika stuck)
- Rekonsiliasi deterministic: setiap DEBITING job bisa direkonisiliasi via `GET /internal/debits/{job_id}`

**Implementasi:**

```rust
// Job service confirm use case
// Step 1: Commit DEBITING state BEFORE calling wallet
let mut tx = job_db.begin().await?;
sqlx::query!("UPDATE jobs SET status = 'DEBITING', updated_at = NOW() WHERE id = $1",
    job_id).execute(&mut *tx).await?;
tx.commit().await?;

// Step 2: Call wallet (AFTER DEBITING committed)
let debit_result = wallet_client.debit(user_id, job_id, amount).await;

// Step 3: Handle result
match debit_result {
    Ok(_) => {
        // Commit QUEUED + outbox
        let mut tx = job_db.begin().await?;
        sqlx::query!("UPDATE jobs SET status = 'QUEUED', updated_at = NOW() WHERE id = $1",
            job_id).execute(&mut *tx).await?;
        sqlx::query!("INSERT INTO outbox_events ...", ...).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    Err(e) => {
        // Commit FAILED
        let mut tx = job_db.begin().await?;
        sqlx::query!("UPDATE jobs SET status = 'FAILED', failure_code = $1 WHERE id = $2",
            e.code(), job_id).execute(&mut *tx).await?;
        tx.commit().await?;
    }
}
```

### 4. Idempotency: at-most-once effect per job_id

**Idempotency key = job_id untuk semua money-mutating calls:**

- `job → wallet POST /internal/v1/debit` — Idempotency-Key: job_id
- `job → wallet POST /internal/v1/refund` — Idempotency-Key: job_id
- `job → wallet GET /internal/v1/debits/{job_id}` — rekonsiliasi

**Jaminan di wallet_db:**

```sql
-- Ledger unique constraint (DATABASE.md §3.4)
ALTER TABLE wallet_ledger 
ADD CONSTRAINT unique_debit_per_job 
UNIQUE (reference_id, transaction_type) 
WHERE transaction_type = 'DEBIT';

ALTER TABLE wallet_ledger 
ADD CONSTRAINT unique_refund_per_job 
UNIQUE (reference_id, transaction_type) 
WHERE transaction_type = 'REFUND';
```

**Efek:**
- Duplicate debit request dengan job_id yang sama → conflict, tidak insert kedua kali
- Duplicate refund request dengan job_id yang sama → conflict, tidak insert kedua kali
- **At-most-once effect:** Debit dan refund per job_id maksimal sekali, selamanya

### 5. Refund policy: tepat sekali per job yang gagal

**Trigger refund:**
- Job gagal setelah ter-debit (processing error, timeout, dll.)
- Job stuck di DEBITING dan tidak bisa proceed (rekonsiliasi gagal)

**Refund flow:**

```rust
// Wallet refund use case (wallet_db transaction)
let mut tx = wallet_db.begin().await?;

// 1. Lock wallet row
let wallet = sqlx::query!(
    "SELECT * FROM wallets WHERE user_id = $1 FOR UPDATE",
    user_id
).fetch_one(&mut *tx).await?;

// 2. Insert ledger REFUND (positive amount, append-only)
sqlx::query!(
    "INSERT INTO wallet_ledger (id, user_id, amount, transaction_type, reference_id, created_at)
     VALUES ($1, $2, $3, 'REFUND', $4, NOW())",
    uuid::Uuid::new_v4(), user_id, amount, job_id  // POSITIVE amount
).execute(&mut *tx).await?;

// 3. Update balance (refund menambah saldo)
sqlx::query!(
    "UPDATE wallets SET balance = balance + $1, updated_at = NOW() WHERE user_id = $2",
    amount, user_id
).execute(&mut *tx).await?;

// 4. Insert outbox event
sqlx::query!(
    "INSERT INTO outbox_events 
     (id, aggregate_type, aggregate_id, event_type, payload, status)
     VALUES ($1, 'WALLET', $2, 'CreditsRefunded', $3, 'PENDING')",
    uuid::Uuid::new_v4(), user_id, serde_json::to_value(&event)?
).execute(&mut *tx).await?;

tx.commit().await?;
```

**Jaminan:**
- Unique constraint `(reference_id, transaction_type)` mencegah duplicate refund per job_id
- Refund adalah **baris baru** (append-only), tidak mutate debit
- Idempotent: duplicate refund request → conflict, tidak insert kedua kali

### 6. Crash recovery: sweep DEBITING jobs saat restart

**Skenario crash di tengah saga:**

```
1. Job service commit DEBITING state
2. Job service call wallet debit → SUCCESS
3. Job service crash SEBELUM commit QUEUED
```

**Recovery saat job service restart:**

```rust
// Startup sweep: cari DEBITING jobs yang stuck
let stuck_jobs = sqlx::query!(
    "SELECT * FROM jobs 
     WHERE status = 'DEBITING' 
       AND updated_at < NOW() - INTERVAL '5 minutes'"
).fetch_all(&job_db).await?;

for job in stuck_jobs {
    // Rekonsiliasi: cek apakah ter-debit
    match wallet_client.get_debit(job.id).await {
        Ok(debited) if debited => {
            // Ter-debit: finish ke QUEUED + outbox
            finish_job_to_queued(job.id).await?;
        }
        Ok(_) | Err(_) => {
            // Tidak ter-debit ATAU rekonsiliasi gagal: refund + FAILED
            wallet_client.refund(job.user_id, job.id, job.credits_charged).await?;
            mark_job_failed(job.id).await?;
        }
    }
}
```

**Jaminan:**
- Tidak ada job yang stuck selamanya di DEBITING
- Setiap DEBITING job direkonisiliasi deterministic
- Alert P2 jika DEBITING > reconciliation window (T-064)

## Konsekuensi

### Positif

- **Invarian finansial terjaga:** Zero double-spend, balance ≥ 0, immutable ledger
- **Crash-safe:** Semua state dapat direkonisiliasi
- **No distributed transactions:** Saga + idempotency + rekonsiliasi
- **Deterministic recovery:** Sweep DEBITING jobs saat restart

### Negatif

- **Eventual consistency:** Job status dan wallet balance tidak sinkron real-time
- **Complexity:** Saga flow lebih kompleks daripada satu transaksi atomik
- **Latency:** Confirm flow involve multiple network calls (job → wallet)

### Trade-off diterima

- **Complexity vs correctness:** Saga lebih kompleks, tapi invarian finansial tetap terjaga
- **Latency vs reliability:** Multiple network calls menambah latency, tapi reliability terjaga

## Referensi

- [ADR 004](004-microservices-architecture.md) — Microservices architecture decision
- [ARCHITECTURE.md](../architecture/ARCHITECTURE.md) §5 — Saga, not one transaction
- [DATABASE.md](../architecture/DATABASE.md) §3.4, §6 — wallet_ledger + transactions
- [PRD.md](../product/PRD.md) §1.3, §6.4 — Financial invariants
- [ERROR_STATES.md](../engineering/ERROR_STATES.md) — Failure codes

## Trigger evaluasi ulang

- Jika latency confirm > SLO (P99 < 150 ms) → optimasi network calls atau evaluasi cache
- Jika rekonsiliasi sering gagal → perpanjang reconciliation window atau tambah monitoring
- Jika duplicate refund terjadi → audit idempotency implementation + ledger constraints