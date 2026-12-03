#!/bin/sh
# andx installer.
#
# Downloads a release binary, verifies its sha256 checksum, and installs it.
# The checksum file is fetched from the same release and is mandatory.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/<owner>/andx/main/scripts/install.sh | sh
#   ANDX_VERSION=0.2.0 sh scripts/install.sh
#
# Environment:
#   ANDX_VERSION       version to install (default: latest)
#   ANDX_INSTALL_DIR   install directory (default: $HOME/.local/bin)
#   ANDX_BASE_URL      override the release base URL (mirrors, tests)
#   ANDX_ALLOW_HTTP    set to 1 to permit plain-HTTP base URLs (tests only)
set -eu

REPO="${ANDX_REPO:-andx-project/andx}"
VERSION="${ANDX_VERSION:-latest}"
INSTALL_DIR="${ANDX_INSTALL_DIR:-$HOME/.local/bin}"
ALLOW_HTTP="${ANDX_ALLOW_HTTP:-0}"

die() {
    printf 'error: %s\n' "$1" >&2
    exit 1
}

info() {
    printf '%s\n' "$1"
}

# --- platform detection ------------------------------------------------------
os=$(uname -s)
arch=$(uname -m)

case "$os" in
    Linux) os_part="unknown-linux-musl" ;;
    Darwin) os_part="apple-darwin" ;;
    *)
        die "unsupported operating system: $os (andx MVP targets Linux x86_64; macOS and Windows are planned)"
        ;;
esac

case "$arch" in
    x86_64 | amd64) arch_part="x86_64" ;;
    aarch64 | arm64) arch_part="aarch64" ;;
    *) die "unsupported architecture: $arch" ;;
esac

target="${arch_part}-${os_part}"

# --- resolve URLs ------------------------------------------------------------
if [ -n "${ANDX_BASE_URL:-}" ]; then
    base_url="${ANDX_BASE_URL%/}"
elif [ "$VERSION" = "latest" ]; then
    base_url="https://github.com/${REPO}/releases/latest/download"
else
    base_url="https://github.com/${REPO}/releases/download/v${VERSION}"
fi

case "$base_url" in
    https://*) ;;
    http://*)
        [ "$ALLOW_HTTP" = "1" ] || die "refusing to install over plain HTTP: $base_url"
        ;;
    *) die "unexpected base URL: $base_url" ;;
esac

asset="andx-${target}"
bin_url="${base_url}/${asset}"
sum_url="${base_url}/${asset}.sha256"

command -v curl >/dev/null 2>&1 || die "curl is required"

# --- download ----------------------------------------------------------------
tmp_dir=$(mktemp -d "${TMPDIR:-/tmp}/andx-install.XXXXXX") || die "cannot create a temp directory"
trap 'rm -rf "$tmp_dir"' EXIT INT TERM

info "Downloading andx ${VERSION} (${target})..."
curl -fsSL --retry 3 --connect-timeout 30 -o "${tmp_dir}/andx" "$bin_url" \
    || die "failed to download $bin_url"
curl -fsSL --retry 3 --connect-timeout 30 -o "${tmp_dir}/andx.sha256" "$sum_url" \
    || die "failed to download the checksum file $sum_url"

# --- verify ------------------------------------------------------------------
expected=$(tr -d ' \t\r\n' < "${tmp_dir}/andx.sha256" | cut -c1-64)
case "$expected" in
    *[!0-9a-f]*) die "the checksum file is malformed: $sum_url" ;;
esac
[ "${#expected}" -eq 64 ] || die "the checksum file is malformed: $sum_url"

if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "${tmp_dir}/andx" | cut -d' ' -f1)
elif command -v shasum >/dev/null 2>&1; then
    actual=$(shasum -a 256 "${tmp_dir}/andx" | cut -d' ' -f1)
else
    die "neither sha256sum nor shasum is available; cannot verify the download"
fi

[ "$expected" = "$actual" ] || die "checksum mismatch: expected $expected, got $actual"

# --- install -----------------------------------------------------------------
mkdir -p "$INSTALL_DIR" || die "cannot create $INSTALL_DIR"
install_path="${INSTALL_DIR}/andx"

# Install atomically so an interrupted run cannot leave a broken binary behind.
cp "${tmp_dir}/andx" "${install_path}.new" || die "cannot write to $INSTALL_DIR"
chmod 755 "${install_path}.new"
mv "${install_path}.new" "$install_path"

info "Installed $install_path"

case ":${PATH}:" in
    *":${INSTALL_DIR}:"*) ;;
    *)
        info ""
        info "$INSTALL_DIR is not on your PATH. Add it with:"
        info "  export PATH=\"${INSTALL_DIR}:\$PATH\""
        ;;
esac

info ""
info "Next steps:"
info "  andx doctor"
info "  andx init hello"
