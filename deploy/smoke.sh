#!/usr/bin/env bash
# Exercise a fresh project and delete only its disposable containers and volume.
set -euo pipefail
cd "$(dirname "$0")"
engine="${1:-podman}"
case "$engine" in
    podman|docker) ;;
    *) echo "Usage: $0 [podman|docker]" >&2; exit 2 ;;
esac
project="adbwiretest$(date +%s)$$"
compose() { "$engine" compose -p "$project" -f compose.yaml "$@"; }
trap 'compose down -v' EXIT
compose build
for expected in 1 2; do
    compose up -d
    id=$(compose ps -q)
    test -n "$id"
    for _ in {1..30}; do
        health=$("$engine" inspect --format '{{.State.Health.Status}}' "$id")
        if [[ "$health" == healthy ]]; then break; fi
        sleep 1
    done
    if [[ "$health" != healthy ]]; then
        compose logs
        exit 1
    fi
    compose exec -T adbwire /bin/adbwire admin status --json |
        python3 -c '
import json, sys
result = json.load(sys.stdin)
print(result)
if not (result["ok"] is True and result["status"]["relay_active"] is False
        and result["status"]["starts"] == int(sys.argv[1])):
    sys.exit("Unexpected management status")
' "$expected"
    identity() {
        compose exec -T adbwire /bin/adbwire identity "$1" --role server --dir /state/identity --json
    }
    if [[ "$expected" == 1 ]]; then
        original=$(identity init)
        test -n "$original"
        compose down
    else
        restored=$(identity show)
        test "$original" = "$restored"
        echo "Server identity survived container recreation."
    fi
done
