# Changelog

All notable changes to the DocuFlow project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Project knowledge base: PRD v2.1.0 plus agent documentation set (ARCHITECTURE, DATABASE, API, SECURITY, CODE_STYLE, DESIGN_SYSTEM, TRD, APP_FLOW, IMPLEMENTATION_PLAN, TESTING, RESPONSIVE, PERFORMANCE, ERROR_STATES, COST_AND_RATE_LIMITS, ENV, TASKS, AGENTS, and AI-scope documents marked NOT_APPLICABLE). Documents organized under `docs/{product,architecture,engineering,operations,ai}/`.
- Brand assets (logo, icon, favicon archive) under `clients/`.
- Development Docker stack (`deploy/`): `docker-compose.yml` (PostgreSQL 16, RabbitMQ, MinIO + private-bucket init; optional `redis`/`apps`/`monitoring` profiles), multi-stage non-root `Dockerfile.rust`, `.env.example`, `scripts/backup-db.sh`, `README.md` mapping the production Docker checklist (non-root, runtime secrets, named volumes, restart policies, resource limits, log rotation, healthchecks, monitoring) to its implementation. Refs T-011.

### Notes

- No application code exists yet. Implementation begins per [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md) Phase 1.
- Version `0.0.0` until first release; the first tagged release will be recorded here with date and scope.

<!--
Rules for future entries:
- One "## [x.y.z] - YYYY-MM-DD" section per release; Unreleased accumulates between releases.
- Categories: Added / Changed / Deprecated / Removed / Fixed / Security / Docs.
- Every entry references the task ID from TASKS.md and/or the PR/commit.
- Never write an entry for work without implementation evidence.
-->