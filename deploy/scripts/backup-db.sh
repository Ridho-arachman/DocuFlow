#!/usr/bin/env bash
# DocuFlow — local dev database backup.
# Dumps PostgreSQL from the running compose stack into deploy/backups/ (gzip, keep last 7).
#
# PRODUCTION NOTE (checklist item 2: off-site backup):
#   Never keep the only backup on the same server. Schedule via cron and sync
#   off-box, e.g.:
#     17 3 * * *  /path/to/deploy/scripts/backup-db.sh && \
#                 rclone copy /path/to/deploy/backups remote:docuflow-backups --max-age 1d
#   (remote: = S3 / Cloudflare R2 / any rclone backend; or `aws s3 cp` instead.)
set -euo pipefail

cd "$(dirname "$0")/.."

# Load dev env for credentials (never committed).
if [ -f .env ]; then set -a; . ./.env; set +a; fi
: "${POSTGRES_USER:?POSTGRES_USER not set — create deploy/.env from .env.example}"
: "${POSTGRES_DB:?POSTGRES_DB not set}"

OUT_DIR="backups"
STAMP="$(date +%Y%m%d-%H%M%S)"
OUT_FILE="$OUT_DIR/docuflow-$STAMP.sql.gz"

mkdir -p "$OUT_DIR"
docker compose exec -T postgres pg_dump -U "$POSTGRES_USER" -d "$POSTGRES_DB" | gzip > "$OUT_FILE"

# Keep the 7 most recent dumps.
ls -1t "$OUT_DIR"/docuflow-*.sql.gz 2>/dev/null | tail -n +8 | xargs -r rm -f

echo "OK: $OUT_FILE ($(du -h "$OUT_FILE" | cut -f1))"