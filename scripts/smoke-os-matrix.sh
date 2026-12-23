#!/bin/sh
set -eu

BIN=${1:-${TUXUP_BIN:-}}
if [ -z "$BIN" ] || [ ! -x "$BIN" ]; then
    echo 'usage: smoke-os-matrix.sh /path/to/static-linux-tuxup' >&2
    exit 2
fi
BIN=$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")
ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
if ! command -v docker >/dev/null 2>&1; then
    echo 'docker is required for the OS matrix' >&2
    exit 2
fi
run_image() {
    image=$1 mode=$2
    printf '%s: ' "$image"
    if ! docker run --rm -v "$BIN:/smoke/tuxup:ro" -v "$ROOT:/smoke/repo:ro" "$image" sh -eu -c '
        bin=/smoke/tuxup
        case "$1" in
          supported)
            if ! command -v python3 >/dev/null 2>&1; then
                if command -v apt-get >/dev/null 2>&1; then apt-get update -qq && apt-get install -y -qq python3; else echo "python3 unavailable for JSON validation" >&2; exit 1; fi
            fi
            sh /smoke/repo/scripts/install.sh --dry-run --install-dir /tmp/tuxup-install
            "$bin" --version
            "$bin" list
            "$bin" plan navidrome
            "$bin" apply navidrome --dry-run
            "$bin" status
            "$bin" harden --dry-run
            printf '\''{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}\n{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}\n'\'' | "$bin" mcp > /tmp/mcp.jsonl
            python3 -c '\''import json,sys; rows=[json.loads(x) for x in open("/tmp/mcp.jsonl")]; assert len(rows)==2; assert all(x.get("jsonrpc")=="2.0" and "result" in x for x in rows); assert rows[0]["id"]==1 and rows[1]["id"]==2 and isinstance(rows[1]["result"].get("tools"),list)'\''
            ;;
          alpine)
            # Keep the plan syntax separate: only apply accepts --dry-run.
            for action in plan apply; do
                if [ "$action" = plan ]; then
                    if "$bin" plan navidrome > /tmp/out 2>&1; then cat /tmp/out; echo "plan unexpectedly succeeded" >&2; exit 1; fi
                else
                    if "$bin" apply navidrome --dry-run > /tmp/out 2>&1; then cat /tmp/out; echo "apply unexpectedly succeeded" >&2; exit 1; fi
                fi
                if ! grep -i '\''unsupported operating system'\'' /tmp/out >/dev/null; then cat /tmp/out; echo "$action failed for the wrong reason" >&2; exit 1; fi
            done
            ;;
        esac
    ' matrix "$mode"; then
        echo FAIL
        return 1
    fi
    echo PASS
}

failed=0
for image in debian:bookworm-slim ubuntu:22.04 ubuntu:24.04; do
    run_image "$image" supported || failed=1
done
run_image alpine:3.20 alpine || failed=1
[ "$failed" -eq 0 ] || exit 1
