#!/usr/bin/env bash
set -euo pipefail

role="${1:?usage: restore-postgres.sh account|game DUMP}"
archive="${2:?missing archive}"
[[ ${CONFIRM_RESTORE:-} == RESTORE ]] || exit 2
[[ ${PGDATABASE:-} =~ ^[A-Za-z0-9_]+_restore_[A-Za-z0-9_]+$ ]] || {
  echo 'set PGDATABASE to an empty staging database named *_restore_*' >&2; exit 2;
}
export PGCONNECT_TIMEOUT=8
case "$role" in
  account) marker=town_account_schema; other=game_schema ;;
  game) marker=game_schema; other=town_account_schema ;;
  *) exit 2 ;;
esac
cd -- "$(dirname -- "$archive")"
dump=$(basename -- "$archive")
[[ $dump == town-"$role"-*.dump && -s $dump && -s $dump.sha256 ]]
[[ $(sha256sum "$dump") == "$(<"$dump.sha256")" ]] || { echo 'checksum mismatch' >&2; exit 2; }
toc=$(pg_restore --list "$dump")
[[ $toc == *" TABLE public $marker "* && $toc != *" TABLE public $other "* ]] || exit 2
empty=$(psql -XAtw -v ON_ERROR_STOP=1 -d "$PGDATABASE" -c "
SELECT current_database() WHERE NOT EXISTS (
  SELECT FROM pg_class c JOIN pg_namespace n ON c.relnamespace=n.oid
  WHERE n.nspname !~ '^pg_' AND n.nspname <> 'information_schema')")
[[ $empty == "$PGDATABASE" ]] || { echo "target is not empty" >&2; exit 2; }
pg_restore -w --single-transaction --exit-on-error --no-owner --no-privileges -d "$PGDATABASE" "$dump"
psql -XAtw -v ON_ERROR_STOP=1 -d "$PGDATABASE" -c "SELECT max(version) FROM public.$marker"
