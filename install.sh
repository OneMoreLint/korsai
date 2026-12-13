#!/bin/sh
# Standalone installer for korsai (https://github.com/OneMoreLint/korsai).
# Installs a self-contained bundle (no rustup or nightly toolchain required).
#
# Usage:
#   curl -LsSf https://github.com/OneMoreLint/korsai/releases/latest/download/install.sh | sh
#   KORSAI_VERSION=v0.1.0 sh install.sh
set -eu

REPO="OneMoreLint/korsai"
INSTALL_ROOT="${KORSAI_HOME:-$HOME/.local/share/korsai}"
BIN_DIR="${KORSAI_BIN_DIR:-$HOME/.local/bin}"

detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"
    case "$os" in
        Darwin)
            case "$arch" in
                arm64|aarch64) echo "aarch64-apple-darwin" ;;
                x86_64)        echo "x86_64-apple-darwin" ;;
                *) echo "korsai: unsupported macOS architecture: $arch" >&2; exit 1 ;;
            esac
            ;;
        Linux)
            case "$arch" in
                x86_64|amd64)  echo "x86_64-unknown-linux-gnu" ;;
                aarch64|arm64) echo "aarch64-unknown-linux-gnu" ;;
                *) echo "korsai: unsupported Linux architecture: $arch" >&2; exit 1 ;;
            esac
            ;;
        *)
            echo "korsai: unsupported OS: $os (install from source with cargo)" >&2
            exit 1
            ;;
    esac
}

resolve_version() {
    if [ -n "${KORSAI_VERSION:-}" ]; then
        echo "$KORSAI_VERSION"
        return
    fi
    url="https://api.github.com/repos/${REPO}/releases/latest"
    tag="$(curl -fsSL "$url" | sed -n 's/.*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
    if [ -z "$tag" ]; then
        echo "korsai: could not resolve latest release tag from $url" >&2
        exit 1
    fi
    echo "$tag"
}

verify_sha256() {
    archive="$1"
    sha_file="$2"
    expected="$(awk '{print $1}' "$sha_file")"
    if command -v sha256sum >/dev/null 2>&1; then
        actual="$(sha256sum "$archive" | awk '{print $1}')"
    elif command -v shasum >/dev/null 2>&1; then
        actual="$(shasum -a 256 "$archive" | awk '{print $1}')"
    else
        echo "korsai: warning: neither sha256sum nor shasum found; skipping checksum verification" >&2
        return 0
    fi
    if [ "$expected" != "$actual" ]; then
        echo "korsai: checksum mismatch (expected $expected, got $actual)" >&2
        exit 1
    fi
}

main() {
    target="$(detect_target)"
    tag="$(resolve_version)"
    version="${tag#v}"
    bundle="korsai-${version}-${target}"
    base_url="https://github.com/${REPO}/releases/download/${tag}"

    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT

    echo "Installing korsai ${tag} (${target})..."
    curl -fsSL "${base_url}/${bundle}.tar.gz" -o "${tmp}/${bundle}.tar.gz"
    curl -fsSL "${base_url}/${bundle}.tar.gz.sha256" -o "${tmp}/${bundle}.tar.gz.sha256"
    verify_sha256 "${tmp}/${bundle}.tar.gz" "${tmp}/${bundle}.tar.gz.sha256"

    mkdir -p "$(dirname "$INSTALL_ROOT")" "$BIN_DIR"
    rm -rf "${INSTALL_ROOT}.tmp"
    mkdir -p "${INSTALL_ROOT}.tmp"
    tar -xzf "${tmp}/${bundle}.tar.gz" -C "${INSTALL_ROOT}.tmp" --strip-components=1
    rm -rf "$INSTALL_ROOT"
    mv "${INSTALL_ROOT}.tmp" "$INSTALL_ROOT"

    ln -sf "${INSTALL_ROOT}/bin/korsai" "${BIN_DIR}/korsai"

    echo "Installed korsai to ${BIN_DIR}/korsai"
    case ":${PATH}:" in
        *":${BIN_DIR}:"*) ;;
        *)
            echo ""
            echo "Add ${BIN_DIR} to your PATH:"
            echo "  export PATH=\"${BIN_DIR}:\$PATH\""
            ;;
    esac
}

main "$@"
