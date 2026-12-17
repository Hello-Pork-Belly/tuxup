#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/tuxup-install-test.XXXXXX")
trap 'rm -rf "$tmp"' 0 HUP INT TERM
output=$(TUXUP_TEST_OS=Linux TUXUP_TEST_ARCH=x86_64 "$root/scripts/install.sh" --dry-run --version v0.3.0 --install-dir "$tmp/bin")
printf '%s\n' "$output" | grep 'tuxup-x86_64-unknown-linux-musl.tar.gz' >/dev/null
mkdir -p "$tmp/release" "$tmp/temp"
asset=tuxup-x86_64-unknown-linux-musl.tar.gz
printf 'not a real archive\n' > "$tmp/release/$asset"
printf '0000000000000000000000000000000000000000000000000000000000000000  %s\n' "$asset" > "$tmp/release/SHA256SUMS"
set +e
TUXUP_TEST_OS=Linux TUXUP_TEST_ARCH=x86_64 TUXUP_BASE_URL="file://$tmp/release" TMPDIR="$tmp/temp" "$root/scripts/install.sh" --install-dir "$tmp/bin" >/dev/null 2>&1
result=$?
set -e
[ "$result" -ne 0 ] || { echo 'checksum mismatch unexpectedly succeeded' >&2; exit 1; }
[ -z "$(find "$tmp/temp" -mindepth 1 -print -quit)" ] || { echo 'installer temporary files were not cleaned' >&2; exit 1; }
set +e
TUXUP_TEST_OS=Linux TUXUP_TEST_ARCH=x86_64 TUXUP_TEST_NO_HASH=1 TUXUP_BASE_URL="file://$tmp/release" TMPDIR="$tmp/temp" "$root/scripts/install.sh" --install-dir "$tmp/bin" >/dev/null 2>&1
result=$?
set -e
[ "$result" -ne 0 ] || { echo 'missing hash tool unexpectedly succeeded' >&2; exit 1; }
[ -z "$(find "$tmp/temp" -mindepth 1 -print -quit)" ] || { echo 'installer temporary files were not cleaned' >&2; exit 1; }
echo 'installer offline tests passed: dry-run, checksum mismatch, missing hash tool, cleanup'
