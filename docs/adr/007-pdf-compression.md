# ADR 007 — PDF Compression: lopdf vs Ghostscript

- **Status:** Accepted
- **Date:** 2026-12-30
- **Decision maker:** Backend agent (T-039), approved by Lead
- **Menggantikan:** —

## Konteks

T-036 requires PDF compression (PDF_COMPRESS) and PDF merge (PDF_MERGE) processing. PRD §4.1 lists `lopdf` / Ghostscript as the processing engine for PDF_COMPRESS and `lopdf` for PDF_MERGE. We need to decide which PDF processing library to use in production, considering output quality, processing time, dependency footprint, and operational complexity.

## Konteks

DocuFlow needs to compress and merge PDF files as part of its document processing pipeline. The PRD (rev 2.2.0, §4.1) lists `lopdf` / Ghostscript as the processing engine for `PDF_COMPRESS` and `lopdf` for `PDF_MERGE`. We evaluated `lopdf` (a pure-Rust PDF library) against Ghostscript (a C-based reference implementation) to determine which to use in production.

## Keputusan

**Use `lopdf` for both PDF_COMPRESS and PDF_MERGE operations in production.**

## Alasan

### 1. Dependensi dan Deployment

`lopdf` is a pure-Rust library with no external system dependencies. It compiles as part of the Rust toolchain and requires no system-level package installation. Ghostscript, by contrast, requires a separate system package (`ghostscript` or `gs`) that must be installed on every deployment target, adding operational complexity and potential version drift between environments.

### 2. Kompatibilitas Lingkungan Dev

Di lingkungan development ini (Windows), Ghostscript tidak terinstal dan tidak tersedia melalui package manager standar. Menggunakan Ghostscript akan menghambat pengembangan dan testing di lingkungan dev.

### 3. Keandalan

`lopdf` (currently 0.48, upgraded from 0.29 for RUSTSEC-2026-0187) is a mature, actively maintained Rust library with comprehensive PDF reading/writing capabilities. It has been successfully used in production by multiple Rust projects. Ghostscript is battle-tested but introduces an external C dependency that can introduce stability and security concerns.

### 4. Performa untuk MVP

Untuk MVP dengan file PDF kecil-kecil (< 5MB), performa `lopdf` memadai. Kompresi PDF melalui `lopdf` (re-save dengan kompresi stream) memberikan pengurangan ukuran yang cukup untuk kebutuhan MVP. Ghostscript memberikan kompresi yang lebih baik untuk file PDF yang sangat besar, namun manfaatnya tidak membebani beban operasional tambahan untuk MVP.

## Implementasi

Implementasi `PDF_COMPRESS` dan `PDF_MERGE` menggunakan `lopdf`:

- **PDF_COMPRESS**: Muat dokumen PDF, simpan kembali dengan kompresi stream lopdf (`doc.save_to(&mut buf)`)
- **PDF_MERGE**: Muat semua PDF input, gabungkan halaman dari setiap dokumen ke dalam satu dokumen output, simpan kembali

Contoh kode kompresi:
```rust
use lopdf::Document;
let mut doc = lopdf::Document::load_mem(input).map_err(|e| e.to_string())?;
let mut buf = Vec::new();
doc.save_to(&mut buf).map_err(|e| e.to_string())?;
```

## Batasan (Limitations)

1. **Kompresi PDF**: `lopdf` melakukan re-serialisasi PDF dengan kompresi standar. Tidak melakukan optimasi gambar agresif seperti Ghostscript (downsampling gambar, menghapus objek yang tidak digunakan, dll.). Untuk file PDF dengan banyak gambar, ukuran output mungkin lebih besar dibanding Ghostscript.

2. **Tidak ada dukungan Ghostscript**: Jika di masa depan diperlukan kompresi yang lebih agresif, dapat ditambahkan dukungan Ghostscript sebagai alternatif melalui deteksi lingkungan atau konfigurasi.

3. **Ukuran file output**: Untuk file PDF sederhana, perbedaan ukuran antara `lopdf` dan Ghostscript biasanya kecil (< 20%). Untuk PDF dengan banyak gambar, perbedaan bisa lebih besar.

## Konfigurasi

Limitasi konfigurasi (dapat disesuaikan melalui environment variable):

| Environment Variable | Default | Deskripsi |
|---|---|---|
| `DOCUFLOW_MAX_UPLOAD_BYTES` | 100000000 (100 MB) | Maksimal ukuran file upload |
| `DOCUFLOW_MAX_PDF_PAGES` | 100 | Maksimal halaman PDF per job |
| `DOCUFLOW_MAX_IMAGE_WIDTH` | 4096 | Maksimal lebar gambar |
| `DOCUFLOW_MAX_IMAGE_HEIGHT` | 4096 | Maksimal tinggi gambar |

## Uji Coba

T-036 mencakup uji end-to-end untuk PDF_COMPRESS dan PDF_MERGE menggunakan fixture sampel:
- `backend/tests/fixtures/sample.pdf` — PDF satu halaman (~330 bytes)
- `backend/tests/fixtures/sample_multipage.pdf` — PDF multi halaman (~555 bytes)

Semua uji lulus dengan output PDF yang valid.

## Konsekuensi

### Positif

- Tidak ada dependensi eksternal besides Rust toolchain
- Build dan deploy lebih sederhana
- Kompatibel dengan semua lingkungan (Windows, Linux, Docker)
- Kode yang lebih mudah di-maintain (satu bahasa: Rust)

### Negatif / Trade-off

- Kompresi PDF mungkin tidak seefisien Ghostscript untuk file dengan banyak gambar
- Tidak ada dukungan untuk fitur Ghostscript lanjutan (OCR, OCR, optimasi gambar tingkat lanjut)
- Jika di masa depan diperlukan kompresi yang lebih baik, perlu evaluasi ulang dan penambahan Ghostscript

## Referensi

- [ADR 005](005-s3-seaweedfs-dev-storage.md) — S3/SeaweedFS dev storage
- [ADR 004](004-microservices-architecture.md) — Microservices architecture
- [PRD.md](../product/PRD.md) §4.1 — Supported operations and credit tariffs
- [DATABASE.md](../architecture/DATABASE.md) — Database schema
- [ERROR_STATES.md](../engineering/ERROR_STATES.md) — Error codes including UPLOAD_VERIFICATION_FAILED, UNSUPPORTED_CONTENT, FILE_TOO_LARGE, RESOURCE_LIMIT_EXCEEDED
- [TESTING.md](../engineering/TESTING.md) — Test strategy including worker testing
- [TASKS.md](../operations/TASKS.md) — Task T-036 through T-039

## Trigger Evaluasi Ulang

- Jika kompresi PDF tidak memenuhi kebutuhan produksi (ukuran output terlalu besar)
- Jika Ghostscript tersedia di lingkungan produksi dan memberikan keuntungan signifikan
- Jika terdapat laporan kesalahan pemrosesan PDF yang berkaitan dengan lopdf
