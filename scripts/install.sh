#!/bin/sh
set -eu

usage() {
    echo "Usage: install.sh [--version TAG] [--install-dir DIR] [--dry-run]" >&2
}
version=${TUXUP_VERSION:-latest}
install_dir=${TUXUP_INSTALL_DIR:-/usr/local/bin}
dry_run=0
os_override=${TUXUP_TEST_OS:-${UNAME_S:-}}
arch_override=${TUXUP_TEST_ARCH:-${UNAME_M:-}}
while [ "$#" -gt 0 ]; do
    case "$1" in
        --os) [ "$#" -ge 2 ] || { usage; exit 2; }; os_override=$2; shift 2 ;;
        --arch) [ "$#" -ge 2 ] || { usage; exit 2; }; arch_override=$2; shift 2 ;;
        --version) [ "$#" -ge 2 ] || { usage; exit 2; }; version=$2; shift 2 ;;
        --install-dir) [ "$#" -ge 2 ] || { usage; exit 2; }; install_dir=$2; shift 2 ;;
        --dry-run) dry_run=1; shift ;;
        *) usage; exit 2 ;;
    esac
done
os=${os_override:-$(uname -s)}
machine=${arch_override:-$(uname -m)}
case "$os" in Linux) ;; *) echo 'tuxup installer supports Linux only' >&2; exit 1 ;; esac
case "$machine" in x86_64|amd64) arch=x86_64 ;; aarch64|arm64) arch=aarch64 ;; *) echo 'unsupported CPU architecture' >&2; exit 1 ;; esac
[ "$version" = latest ] && tag=v0.3.0 || tag=$version
case "$tag" in v*) ;; *) tag=v$tag ;; esac
asset="tuxup-${arch}-unknown-linux-musl.tar.gz"
base=${TUXUP_BASE_URL:-${TUXUP_RELEASE_BASE:-https://github.com/Hello-Pork-Belly/tuxup/releases/download/$tag}}
if [ "$dry_run" -eq 1 ]; then
    printf 'Would install %s/%s to %s\n' "$base" "$asset" "$install_dir"
    exit 0
fi
tmp=$(mktemp -d "${TMPDIR:-/tmp}/tuxup-install.XXXXXX")
cleanup() { rm -rf "$tmp"; }
trap cleanup 0
trap 'exit 1' HUP INT TERM
fetch() {
    url=$1 dest=$2
    if command -v curl >/dev/null 2>&1; then curl -fsSL "$url" -o "$dest"
    elif command -v wget >/dev/null 2>&1; then wget -q "$url" -O "$dest"
    else echo 'curl or wget is required' >&2; return 1
    fi
}
fetch "$base/$asset" "$tmp/$asset"
fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS"
if [ "${TUXUP_TEST_NO_HASH:-0}" = 1 ]; then
    echo 'sha256sum or shasum is required; refusing unverified install' >&2
    exit 1
elif command -v sha256sum >/dev/null 2>&1; then
    (cd "$tmp" && grep "  $asset\$" SHA256SUMS | sha256sum -c -)
elif command -v shasum >/dev/null 2>&1; then
    (cd "$tmp" && grep "  $asset\$" SHA256SUMS | shasum -a 256 -c -)
else
    echo 'sha256sum or shasum is required; refusing unverified install' >&2
    exit 1
fi
mkdir "$tmp/unpacked"
tar -xzf "$tmp/$asset" -C "$tmp/unpacked"
bin=$(find "$tmp/unpacked" -type f -name tuxup -print | head -n 1)
[ -n "$bin" ] || { echo 'release archive does not contain tuxup' >&2; exit 1; }
if [ ! -w "$install_dir" ]; then
    command -v sudo >/dev/null 2>&1 || { echo "cannot write $install_dir (install sudo or choose --install-dir)" >&2; exit 1; }
    sudo mkdir -p "$install_dir"
    sudo install -m 0755 "$bin" "$install_dir/tuxup"
else
    mkdir -p "$install_dir"
    install -m 0755 "$bin" "$install_dir/tuxup"
fi
printf 'Installed tuxup to %s/tuxup\n' "$install_dir"
