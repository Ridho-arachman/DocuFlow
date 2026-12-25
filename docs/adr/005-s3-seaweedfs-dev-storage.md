# ADR 005 — Object storage dev stack: SeaweedFS menggantikan MinIO image

- **Status:** Accepted
- **Date:** 2026-12-25
- **Decision maker:** Agent engineering (kepatuhan kebijakan owner "free only"); owner dapat membalik
- **Menggantikan:** penggunaan `minio/minio` + `minio/mc` image di `docker-compose.yml`

## Konteks

PRD dan dokumen stack menyebut **MinIO (S3-Compatible)** sebagai object storage dev. Sejak Oktober 2025 MinIO tidak lagi mendistribusikan community image/binerinya:

- Docker Hub `minio/minio` → 404 (repo dihapus); `bitnami/minio` → 0 tag.
- `dl.min.io` → **410 Gone** (binary server & `mc`).
- GitHub releases `minio/minio` tetap ada (RELEASE.2025-10-15T17-29-55Z) tetapi **tanpa binary asset** (source-only); docs.min.io kini mengarah ke produk enterprise "AIStor".
- Registry alternatif (quay.io, ghcr.io) menolak anonymous pull dari lingkungan dev ini (401/denied).

Kebijakan owner (2026-12-25, `ARCH_COVERAGE.md`): **hanya opsi gratis**; layanan berbayar di-skip. Build MinIO dari source (`go build`) mungkin, tetapi menambah maintenance image custom tanpa nilai produk — ditolak untuk dev stack.

## Keputusan

1. **Interface tetap S3.** Semua dokumen adapter/API/keamanan tidak berubah: AWS SDK for Rust + endpoint override, presigned URL, bucket privat `raw-uploads` / `processed-files`. PRD menyebut "MinIO (S3-Compatible)" — niat arsitekturalnya adalah object storage S3-compatible, dan itu tetap terpenuhi.
2. **Dev stack memakai SeaweedFS** (`chrislusf/seaweedfs:4.59`, image resmi, aktif, gratis, tersedia di Docker Hub) sebagai endpoint S3 dev: gateway S3 di port 9000, identity berbasis access/secret key via `-s3.config`, bucket dibuat one-shot via `weed shell` (pola sama dengan `minio-init` sebelumnya).
3. **Produksi: TBD** (terikat T-004 deployment target). Kandidat: SeaweedFS di VPS yang sama, atau S3 managed bila ada anggaran. Nama variabel `DOCUFLOW_S3_*` sengaja generik agar tidak terikat vendor.
4. Penyebutan "MinIO" yang tersisa di dokumen (PRD, ARCHITECTURE, TRD, API, ERROR_STATES, TASKS T-031, dll.) dianggap **referensi historis/nama peran "S3-compatible storage"**; dokumen yang mendeskripsikan dev stack secara konkret (`docker-compose.yml` / `docker/`, ENV.md §2.4, README) sudah diperbarui. PRD tidak diubah (aturan repositori).

## Konsekuensi

- `docker-compose.yml`: service `minio`/`minio-init` → `seaweedfs`/`seaweedfs-init`; volume `miniodata` → `seaweedfsdata`; kredensial S3 dev pindah ke `DOCUFLOW_S3_ACCESS_KEY_ID` / `DOCUFLOW_S3_SECRET_ACCESS_KEY` (pengganti `MINIO_ROOT_*`).
- Tidak ada console web seperti MinIO console (port 9001 tidak ada); inspeksi via `weed shell` / S3 API.
- Tes integrasi (TESTING.md) dan T-031 memakai SeaweedFS container yang sama.
- Risiko diterima: SeaweedFS bukan MinIO — perilaku S3 minor bisa berbeda (mis. detail error code); adapter tetap diuji terhadap implement nyata (TESTING.md §integration).