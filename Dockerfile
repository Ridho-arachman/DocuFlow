# syntax=docker/dockerfile:1
# DocuFlow — multi-stage Rust image for ALL microservice binaries (ADR 004).
# Selected binary via build arg DOCUFLOW_BIN (identity|wallet|job|processing|notification),
# set per service in docker-compose.yml.
# Requires the backend Cargo workspace (TASKS.md T-010) to exist before building.
#
# Build from repo root: docker build --build-arg DOCUFLOW_BIN=identity -t docuflow-identity .
# Or via compose: docker compose -f docker-compose.yml -f docker-compose.dev.yml up -d --build

# RUST_VERSION pinned/locked at Lead architecture review (2026-12-24). Bump deliberately.
ARG RUST_VERSION=1.85-slim-bookworm
ARG RUNTIME_VERSION=bookworm-slim

# ---------- Stage 1: builder ----------
FROM rust:${RUST_VERSION} AS builder
ARG DOCUFLOW_BIN
WORKDIR /build

# Copy manifests first to maximize layer-cache hits on dependency rebuilds.
# NOTE: Cargo.lock is committed per CODE_STYLE.md; adjust this COPY block when
# workspace members change (ARCHITECTURE.md §2).
COPY backend/Cargo.toml backend/Cargo.lock ./
COPY backend/crates ./crates
COPY backend/apps ./apps

# BuildKit cache mounts keep the cargo registry + target dir across rebuilds
# without bloating image layers (keeps the build "ringan").
# sharing=locked: the five service images build concurrently against the SAME
# cache — without the lock, cargo unpack races corrupt the registry ("File exists").
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/build/target,sharing=locked \
    cargo build --release --locked --bin "$DOCUFLOW_BIN" && \
    cp "target/release/$DOCUFLOW_BIN" /docuflow-app

# ---------- Stage 2: runtime (slim, non-root) ----------
FROM debian:${RUNTIME_VERSION}

# ca-certificates: outbound TLS (SeaweedFS/RabbitMQ/webhooks). curl: healthcheck only.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*

# Dedicated non-root user — checklist item 1 (container security).
RUN groupadd --system docuflow \
    && useradd --system --gid docuflow --no-create-home --shell /usr/sbin/nologin docuflow

COPY --from=builder /docuflow-app /usr/local/bin/docuflow-app

# Secrets are injected at RUNTIME via compose environment (never baked in —
# checklist item 1.3). Nothing sensitive belongs in this image.
USER docuflow
WORKDIR /app

# api listens on 8080 (ENV.md DOCUFLOW_API_ADDR). Worker exposes no HTTP port.
EXPOSE 8080

ENTRYPOINT ["/usr/local/bin/docuflow-app"]
