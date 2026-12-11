#!/usr/bin/env bash
set -euo pipefail

stanza="${BREVITY_PGBACKREST_STANZA:-brevity}"
pg_user="${POSTGRES_USER:-brevity}"

if [ -n "${BREVITY_BACKUP_S3_ENDPOINT:-${BREVITY_S3_ENDPOINT:-}}" ]; then
  endpoint="${BREVITY_BACKUP_S3_ENDPOINT:-${BREVITY_S3_ENDPOINT}}"
  bucket="${BREVITY_BACKUP_S3_BUCKET:-${BREVITY_S3_BUCKET:-brevity-local}}"
  region="${BREVITY_BACKUP_S3_REGION:-${BREVITY_S3_REGION:-us-east-1}}"
  access_key="${BREVITY_BACKUP_S3_ACCESS_KEY:-${BREVITY_S3_ACCESS_KEY:-}}"
  secret_key="${BREVITY_BACKUP_S3_SECRET_KEY:-${BREVITY_S3_SECRET_KEY:-}}"
  repo_path="${BREVITY_BACKUP_S3_PATH:-/pgbackrest}"
  uri_style="${BREVITY_BACKUP_S3_URI_STYLE:-path}"
  retention="${BREVITY_PGBACKREST_RETENTION_FULL:-2}"
  case "$repo_path" in
    /*) ;;
    *) repo_path="/$repo_path" ;;
  esac

  scheme="http"
  rest="$endpoint"
  case "$endpoint" in
    https://*) scheme="https"; rest="${endpoint#https://}" ;;
    http://*) scheme="http"; rest="${endpoint#http://}" ;;
  esac
  hostport="${rest%%/*}"
  if [[ "$hostport" == *:* ]]; then
    host="${hostport%:*}"
    port="${hostport##*:}"
  else
    host="$hostport"
    if [ "$scheme" = "https" ]; then port="443"; else port="80"; fi
  fi
  verify_tls="n"
  if [ "$scheme" = "https" ]; then verify_tls="y"; fi

  cat >/etc/pgbackrest/pgbackrest.conf <<EOF
[global]
repo1-type=s3
repo1-path=${repo_path}
repo1-s3-bucket=${bucket}
repo1-s3-endpoint=${scheme}://${host}
repo1-s3-port=${port}
repo1-s3-region=${region}
repo1-s3-uri-style=${uri_style}
repo1-s3-verify-tls=${verify_tls}
repo1-s3-key=${access_key}
repo1-s3-key-secret=${secret_key}
repo1-retention-full=${retention}
start-fast=y
archive-async=n
log-path=/var/log/pgbackrest
spool-path=/var/spool/pgbackrest

[${stanza}]
pg1-path=/var/lib/postgresql/data
pg1-user=${pg_user}
pg1-database=postgres
EOF
  chown postgres:postgres /etc/pgbackrest/pgbackrest.conf
  chmod 640 /etc/pgbackrest/pgbackrest.conf
fi

(
  for _ in $(seq 1 60); do
    if pg_isready -U "${pg_user}" -d brevity_control >/dev/null 2>&1; then
      su - postgres -s /bin/sh -c "pgbackrest --stanza=${stanza} stanza-create && (pgbackrest --stanza=${stanza} info | grep -q 'full backup' || pgbackrest --stanza=${stanza} --type=full backup)" || true
      break
    fi
    sleep 1
  done
) &

exec docker-entrypoint.sh "$@"
