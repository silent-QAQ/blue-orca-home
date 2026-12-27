#!/usr/bin/env bash
set -euo pipefail

role="${1:?usage: backup-postgres.sh account|game DIRECTORY}"
output_dir="${2:?missing backup directory}"
retention="${BACKUP_RETENTION_DAYS:-14}"
[[ $role == account || $role == game ]] || exit 2
[[ $retention =~ ^[1-9][0-9]{0,3}$ ]] || exit 2
[[ -n ${PGSERVICE:-} || -n ${PGDATABASE:-} ]] || exit 2
export PGCONNECT_TIMEOUT=8
actual=$(psql -XAtw -v ON_ERROR_STOP=1 -c "
SELECT CASE WHEN to_regclass('public.town_account_schema') IS NOT NULL
 AND to_regclass('public.game_schema') IS NULL THEN 'account'
 WHEN to_regclass('public.game_schema') IS NOT NULL
 AND to_regclass('public.town_account_schema') IS NULL THEN 'game' END")
[[ $actual == "$role" ]] || { echo "wrong source database" >&2; exit 2; }

umask 077
mkdir -p -- "$output_dir"
cd -- "$output_dir"
stamp="$(date -u +%Y%m%dT%H%M%SZ)"
partial=$(mktemp "town-$role-$stamp-XXXXXXXX")
trap 'rm -f -- "$partial" "$partial.sha256.part"' EXIT
target="$partial.dump"
pg_dump -w --format=custom --no-owner --no-privileges --file="$partial"
pg_restore --list "$partial" >/dev/null
mv -- "$partial" "$target"
sha256sum "$target" > "$partial.sha256.part"
mv -- "$partial.sha256.part" "$target.sha256"
find . -maxdepth 1 -type f \( -name "town-$role-*.dump" -o -name "town-$role-*.dump.sha256" \) -mtime "+$retention" -delete
printf '%s/%s\n' "$output_dir" "$target"
