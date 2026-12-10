#!/usr/bin/env bash
set -euo pipefail

(
  for _ in $(seq 1 60); do
    if pg_isready -U "${POSTGRES_USER:-brevity}" -d brevity_control >/dev/null 2>&1; then
      su - postgres -s /bin/sh -c "pgbackrest --stanza=brevity stanza-create && (pgbackrest --stanza=brevity info | grep -q 'full backup' || pgbackrest --stanza=brevity --type=full backup)" || true
      break
    fi
    sleep 1
  done
) &

exec docker-entrypoint.sh "$@"
