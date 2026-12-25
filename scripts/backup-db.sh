#!/usr/bin/env bash
# DocuFlow — local dev database backup (microservices: one dump per service DB).
# Dumps all five databases from the running compose stack into backups/<stamp>/ (gzip, keep last 7 stamps).
#
# Run with both compose files so Redis/monitoring profiles don't interfere:
#   docker compose -f docker-compose.yml -f docker-compose.dev.yml up -d
#   ./scripts/backup-db.sh
#
# PRODUCTION NOTE (checklist: off-site backup):
#   Never keep the only backup on the same server. Schedule via cron and sync
#   off-box, e.g.:
#     17 3 * * *  /path/to/scripts/backup-db.sh && \
#                 rclone copy /path/to/backups remote:docuflow-backups --max-age 1d
#   (remote: = S3 / Cloudflare R2 / any rclone backend; or `aws s3 cp` instead.)
set -euo pipefail

cd "$(dirname "$0")/.."

# Load dev env for credentials (never committed).
if [ -f .env.dev ]; then set -a; . ./.env.dev; set +a; fi
: "${POSTGRES_USER:?POSTGRES_USER not set — create .env.dev from .env.dev.example}"

COMPOSE=(docker compose -f docker-compose.yml -f docker-compose.dev.yml)

DBS="identity_db wallet_db job_db processing_db notification_db"

STAMP="$(date +%Y%m%d-%H%M%S)"
OUT_DIR="backups/$STAMP"
mkdir -p "$OUT_DIR"

for DB in $DBS; do
  "${COMPOSE[@]}" exec -T postgres pg_dump -U "$POSTGRES_USER" -d "$DB" | gzip > "$OUT_DIR/$DB.sql.gz"
  echo "OK: $OUT_DIR/$DB.sql.gz ($(du -h "$OUT_DIR/$DB.sql.gz" | cut -f1))"
done

# Keep the 7 most recent backup sets.
ls -1dt backups/*/ 2>/dev/null | tail -n +8 | xargs -r rm -rf

echo "Done. Restore example:"
echo "  gunzip -c $OUT_DIR/wallet_db.sql.gz | ${COMPOSE[*]} exec -T postgres psql -U $POSTGRES_USER -d wallet_db"
