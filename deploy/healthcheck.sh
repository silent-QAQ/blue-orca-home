#!/usr/bin/env bash
set -euo pipefail

url="${1:?usage: healthcheck.sh URL account|game}"
role="${2:?specify account or game}"
[[ $role == account || $role == game ]] || exit 2
curl --fail --silent --show-error --max-time 8 --noproxy '*' "$url" |
  "${HEALTH_PYTHON:-python3}" -c 'import json,sys
data=json.load(sys.stdin)
if data.get("ok") is not True or data.get("service")!="town-"+sys.argv[1]:
    sys.exit("service mismatch or unhealthy")
print(data["service"],"ok")' "$role"
