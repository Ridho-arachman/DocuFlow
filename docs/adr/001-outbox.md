# ADR 001 — Transactional Outbox Pattern per Service

- **Status:** Accepted
- **Date:** 2026-12-29
- **Decision maker:** Agent engineering (implementasi pola yang sudah disetujui di ADR 004)
- **Menggantikan:** —

## Konteks

ADR 004 (2026-12-24) memutuskan arsitektur microservices dengan **database per service**. Keputusan ini berarti tidak ada lagi transaksi atomik global antara wallet dan job saat konfirmasi. Namun, PRD §6.1 tetap mensyaratkan **at-least-once event delivery** dan **idempotent consumers**.

Masalah yang harus dipecahkan:
1. Bagaimana memastikan event (mis. `JobCreated`, `CreditsDebited`) dipublish ke RabbitMQ **hanya jika** perubahan state di database berhasil?
2. Bagaimana menangani crash antara publish ke broker dan penandaan event sebagai `PUBLISHED`?
3. Bagaimana menghindari duplicate delivery tanpa mengorbankan at-least-once semantics?

Pola **Transactional Outbox** dipilih karena:
- Tidak require distributed transactions (2PC) yang kompleks dan lambat
- Jaminan atomicity: state change + outbox row di-commit dalam satu transaksi lokal
- Sederhana, teruji, dan sesuai dengan database per service

## Keputusan

### 1. Outbox table per producing service

Setiap service yang mempublish event memiliki tabel `outbox_events` di database-nya sendiri:

- **`job_db.outbox_events`** — event: `JobCreated`
- **`wallet_db.outbox_events`** — event: `CreditsDebited`, `CreditsRefunded`, `TopupCompleted`

Struktur tabel (DATABASE.md §3.6):

```sql
CREATE TABLE outbox_events (
    id UUID PRIMARY KEY,
    aggregate_type VARCHAR NOT NULL,      -- 'JOB' | 'WALLET'
    aggregate_id UUID NOT NULL,           -- job_id / user_id
    event_type VARCHAR NOT NULL,          -- 'JobCreated' | 'CreditsDebited' | dst
    payload JSONB NOT NULL,
    status VARCHAR NOT NULL DEFAULT 'PENDING',  -- 'PENDING' | 'PUBLISHED'
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_outbox_status_created ON outbox_events(status, created_at);
```

### 2. Atomic write: state change + outbox row

Setiap kali service mempublish event, **state change dan outbox row di-insert dalam satu transaksi database lokal**:

```rust
// Contoh: job-service confirm flow
let mut tx = job_db.begin().await?;

// 1. Update job status
sqlx::query!("UPDATE jobs SET status = 'QUEUED', updated_at = $1 WHERE id = $2",
    now, job_id).execute(&mut *tx).await?;

// 2. Insert outbox event (SATU TRANSAKSI dengan #1)
sqlx::query!("INSERT INTO outbox_events 
    (id, aggregate_type, aggregate_id, event_type, payload, status)
    VALUES ($1, 'JOB', $2, 'JobCreated', $3, 'PENDING')",
    uuid::Uuid::new_v4(), job_id, serde_json::to_value(&event)?).execute(&mut *tx).await?;

tx.commit().await?;
```

**Jaminan:** Jika commit gagal, tidak ada state change DAN tidak ada outbox row. Jika commit berhasil, keduanya ada.

### 3. Outbox poller: publish → mark PUBLISHED

Setiap service memiliki **poller task** (Tokio background task) yang:

1. SELECT `PENDING` events (batch, ordered by `created_at`)
2. Publish ke RabbitMQ (dengan correlation ID + trace context di headers)
3. UPDATE status → `PUBLISHED`

```rust
// Pseudocode poller loop
loop {
    let events = sqlx::query!(
        "SELECT * FROM outbox_events 
         WHERE status = 'PENDING' 
         ORDER BY created_at 
         LIMIT 100"
    ).fetch_all(&db).await?;

    for event in events {
        publish_to_rabbitmq(&event).await?;
        sqlx::query!("UPDATE outbox_events SET status = 'PUBLISHED' WHERE id = $1",
            event.id).execute(&db).await?;
    }

    sleep(Duration::from_secs(1)).await;
}
```

### 4. Crash recovery: duplicate delivery ditoleransi

**Skenario crash antara publish dan mark PUBLISHED:**

1. Poller publish event ke RabbitMQ → **success**
2. Poller crash sebelum UPDATE status → event tetap `PENDING`
3. Poller restart → SELECT `PENDING` → publish event yang sama lagi → **duplicate delivery**

**Penanganan:** Consumers wajib **idempotent** dengan dedup mechanism:
- `processing_db.processed_messages` (consumer_name, message_id)
- Insert dilakukan di transaksi yang sama dengan efek yang di-guard
- Jika duplicate message_id → skip efek (conflict)

**Tidak ada kehilangan event:** Karena event hanya di-mark `PUBLISHED` setelah publish sukses, event yang belum ter-publish tetap ada di database dan akan dipublish ulang.

### 5. Retention: prune PUBLISHED rows

Event yang sudah `PUBLISHED` dan lebih tua dari TTL (mis. 7 hari) dihapus oleh cleanup job:

```sql
DELETE FROM outbox_events 
WHERE status = 'PUBLISHED' 
  AND created_at < NOW() - INTERVAL '7 days';
```

**TTL:** TBD — direkomendasikan 7 hari untuk dev, 30 hari untuk production (audit trail).

## Konsekuensi

### Positif

- **Atomicity terjaga:** State change dan event dipublish together atau not at all
- **No distributed transactions:** Tidak require 2PC/XA yang kompleks
- **Simple to implement:** Poller loop + atomic write
- **Crash-safe:** Event tidak hilang, duplicate ditoleransi + dedup di consumer

### Negatif

- **Eventual consistency:** Event tidak langsung ter-publish (latency ~1-2 detik)
- **Polling overhead:** Poller query database secara periodik (bisa dioptimasi dengan NOTIFY/LISTEN atau change data capture di masa depan)
- **Table growth:** outbox_events bisa tumbuh besar tanpa cleanup (retention job wajib)

### Trade-off diterima

- **Latency vs reliability:** Poller interval 1 detik = up to 1s delay, tapi jaminan at-least-once + no data loss
- **Complexity vs correctness:** Outbox lebih complex daripada fire-and-forget, tapi correctness terjaga

## Referensi

- [ADR 004](004-microservices-architecture.md) — Microservices architecture decision
- [DATABASE.md](../architecture/DATABASE.md) §3.6 — outbox_events schema
- [ARCHITECTURE.md](../architecture/ARCHITECTURE.md) §4.3 — Outbox pattern per service
- [PRD.md](../product/PRD.md) §6.1 — At-least-once messaging + idempotent consumers

## Trigger evaluasi ulang

- Jika polling overhead menjadi bottleneck (measure di production) → evaluasi change data capture (CDC) atau NOTIFY/LISTEN
- Jika latency outbox > SLO (mis. > 5s) → perpendek poller interval atau migrasi ke push-based (CDC)
- Jika retention policy berubah → update TTL di cleanup job