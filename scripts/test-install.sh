#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/tuxup-install-test.XXXXXX")
trap 'rm -rf "$tmp"' 0 HUP INT TERM
empty_dir() {
    for entry in "$1"/* "$1"/.[!.]* "$1"/..?*; do
        [ -e "$entry" ] && return 1
    done
    return 0
}
asset_x=tuxup-x86_64-unknown-linux-musl.tar.gz
asset_a=tuxup-aarch64-unknown-linux-musl.tar.gz
output=$(TUXUP_TEST_OS=Linux TUXUP_TEST_ARCH=x86_64 "$root/scripts/install.sh" --dry-run --version v0.3.0 --install-dir "$tmp/install/bin")
printf '%s\n' "$output" | grep "$asset_x" >/dev/null
output=$(TUXUP_TEST_OS=Linux TUXUP_TEST_ARCH=x86_64 "$root/scripts/install.sh" --dry-run --install-dir "$tmp/install/bin")
printf '%s\n' "$output" | grep 'releases/latest/download' >/dev/null
output=$(TUXUP_TEST_OS=Linux TUXUP_TEST_ARCH=arm64 "$root/scripts/install.sh" --dry-run --install-dir "$tmp/install/bin")
printf '%s\n' "$output" | grep "$asset_a" >/dev/null
if TUXUP_TEST_OS=Darwin TUXUP_TEST_ARCH=x86_64 "$root/scripts/install.sh" --dry-run >/dev/null 2>&1; then
    echo 'non-Linux OS unexpectedly accepted' >&2
    exit 1
fi
mkdir -p "$tmp/release" "$tmp/installer-tmp"
mkdir "$tmp/release/unpacked"
printf '#!/bin/sh\necho offline-ok\n' > "$tmp/release/unpacked/tuxup"
chmod 0755 "$tmp/release/unpacked/tuxup"
tar -czf "$tmp/release/$asset_x" -C "$tmp/release/unpacked" tuxup
if command -v sha256sum >/dev/null 2>&1; then
    (cd "$tmp/release" && sha256sum "$asset_x" > SHA256SUMS)
elif command -v shasum >/dev/null 2>&1; then
    (cd "$tmp/release" && shasum -a 256 "$asset_x" > SHA256SUMS)
else
    echo 'sha256sum or shasum is required for installer tests' >&2
    exit 1
fi
TUXUP_TEST_OS=Linux TUXUP_TEST_ARCH=x86_64 TUXUP_BASE_URL="file://$tmp/release" TMPDIR="$tmp/installer-tmp" "$root/scripts/install.sh" --install-dir "$tmp/new-dir/bin" >/dev/null
[ "$("$tmp/new-dir/bin/tuxup")" = offline-ok ] || { echo 'installed offline executable did not run' >&2; exit 1; }
empty_dir "$tmp/installer-tmp" || { echo 'installer temp files remained after success' >&2; exit 1; }
printf '0000000000000000000000000000000000000000000000000000000000000000  %s\n' "$asset_x" > "$tmp/release/SHA256SUMS"
if TUXUP_TEST_OS=Linux TUXUP_TEST_ARCH=x86_64 TUXUP_BASE_URL="file://$tmp/release" TMPDIR="$tmp/installer-tmp" "$root/scripts/install.sh" --install-dir "$tmp/bin" >/dev/null 2>&1; then
    echo 'checksum mismatch unexpectedly succeeded' >&2
    exit 1
fi
empty_dir "$tmp/installer-tmp" || { echo 'installer temp files remained after mismatch' >&2; exit 1; }
# Restrict PATH so the actual missing-hash-tool branch executes; the downloader
# is injected separately and all other required utilities are explicitly listed.
mkdir "$tmp/restricted-bin"
for utility in awk dirname id mkdir mktemp rm; do ln -s "$(command -v "$utility")" "$tmp/restricted-bin/$utility"; done
cat > "$tmp/downloader" <<'DOWNLOADER'
#!/bin/sh
url=$1
dest=$2
case "$url" in file://*) source=${url#file://} ;; *) exit 1 ;; esac
cp "$source" "$dest"
DOWNLOADER
chmod 0755 "$tmp/downloader"
ln -s "$(command -v cp)" "$tmp/restricted-bin/cp"
if PATH="$tmp/restricted-bin" TUXUP_TEST_OS=Linux TUXUP_TEST_ARCH=x86_64 TUXUP_BASE_URL="file://$tmp/release" TUXUP_DOWNLOADER="$tmp/downloader" TMPDIR="$tmp/installer-tmp" "$root/scripts/install.sh" --install-dir "$tmp/bin" >/dev/null 2>&1; then
    echo 'missing checksum utility unexpectedly succeeded' >&2
    exit 1
fi
empty_dir "$tmp/installer-tmp" || { echo 'installer temp files remained after missing-tool failure' >&2; exit 1; }
echo 'installer offline tests passed: dry-run, architecture, OS rejection, happy path, checksum mismatch, missing hash utility, cleanup'
