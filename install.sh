#!/bin/sh
# Standalone installer for korsai (https://github.com/OneMoreLint/korsai).
# Installs a self-contained bundle (no rustup or nightly toolchain required).
#
# Usage:
#   curl -LsSf https://github.com/OneMoreLint/korsai/releases/latest/download/install.sh | sh
#   KORSAI_VERSION=v0.1.0 sh install.sh
#
# Environment:
#   KORSAI_VERSION       release tag to install (default: latest release)
#   KORSAI_HOME          install prefix (default: ~/.local/share/korsai); must be empty,
#                        missing, or an earlier korsai install
#   KORSAI_BIN_DIR       where the korsai and cargo-korsai links go (default: ~/.local/bin)
#   KORSAI_RELEASES_URL  release base URL (default: https://github.com/OneMoreLint/korsai/releases);
#                        point it at a local mirror to test, see .github/scripts/test-install.sh
set -eu

RELEASES_URL="${KORSAI_RELEASES_URL:-https://github.com/OneMoreLint/korsai/releases}"
INSTALL_ROOT="${KORSAI_HOME:-$HOME/.local/share/korsai}"
BIN_DIR="${KORSAI_BIN_DIR:-$HOME/.local/bin}"
MARKER=".korsai-install"

die() {
    echo "korsai: $*" >&2
    exit 1
}

detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"
    case "$os" in
        Darwin)
            # A Rosetta shell reports x86_64 on Apple Silicon; prefer the native build.
            if [ "$arch" = "x86_64" ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = "1" ]; then
                arch="arm64"
            fi
            case "$arch" in
                arm64|aarch64) echo "aarch64-apple-darwin" ;;
                x86_64)        echo "x86_64-apple-darwin" ;;
                *) die "unsupported macOS architecture: $arch" ;;
            esac
            ;;
        Linux)
            case "$arch" in
                x86_64|amd64)  echo "x86_64-unknown-linux-gnu" ;;
                aarch64|arm64) echo "aarch64-unknown-linux-gnu" ;;
                *) die "unsupported Linux architecture: $arch" ;;
            esac
            ;;
        *)
            die "unsupported OS: $os (install from source with cargo)"
            ;;
    esac
}

if command -v curl >/dev/null 2>&1; then
    DOWNLOADER=curl
elif command -v wget >/dev/null 2>&1; then
    DOWNLOADER=wget
else
    DOWNLOADER=""
fi

download() {
    case "$DOWNLOADER" in
        curl) curl -fsSL --retry 3 "$1" -o "$2" ;;
        wget) wget -q --tries=3 "$1" -O "$2" ;;
    esac
}

# The /releases/latest page redirects to /releases/tag/<tag>. Reading the redirect
# avoids api.github.com, whose 60 requests/hour unauthenticated limit is routinely
# exhausted on shared CI runners.
resolve_version() {
    if [ -n "${KORSAI_VERSION:-}" ]; then
        case "$KORSAI_VERSION" in
            v*) echo "$KORSAI_VERSION" ;;
            *)  echo "v$KORSAI_VERSION" ;;
        esac
        return
    fi
    url="${RELEASES_URL}/latest"
    case "$DOWNLOADER" in
        curl) location="$(curl -fsSL -o /dev/null -w '%{url_effective}' "$url")" || location="" ;;
        wget) location="$(wget -q -S -O /dev/null "$url" 2>&1 | sed -n 's/^ *[Ll]ocation: *//p' | tr -d '\r' | tail -n 1)" || location="" ;;
    esac
    tag="${location##*/tag/}"
    case "$tag" in
        ""|*/*|*" "*) die "could not resolve the latest release from $url (got '${location}'); set KORSAI_VERSION=vX.Y.Z" ;;
    esac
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
        die "checksum mismatch (expected $expected, got $actual)"
    fi
}

# Only ever replace a directory this installer owns: one carrying the marker, a bundle
# laid out by an installer that predates the marker, or an empty directory. Anything else
# (KORSAI_HOME=$HOME/.local, say) is refused rather than deleted.
check_install_root() {
    [ -e "$INSTALL_ROOT" ] || [ -L "$INSTALL_ROOT" ] || return 0
    if [ ! -d "$INSTALL_ROOT" ] || [ -L "$INSTALL_ROOT" ]; then
        die "refusing to replace $INSTALL_ROOT: it is not a directory. Set KORSAI_HOME to a dedicated directory."
    fi
    [ -f "$INSTALL_ROOT/$MARKER" ] && return 0
    if [ -f "$INSTALL_ROOT/bin/korsai" ] && [ -f "$INSTALL_ROOT/bin/korsai-driver" ] && [ -d "$INSTALL_ROOT/lib/rustlib" ]; then
        return 0
    fi
    if [ -z "$(ls -A "$INSTALL_ROOT")" ]; then
        return 0
    fi
    die "refusing to replace $INSTALL_ROOT: it is not empty and holds no korsai install ($MARKER is missing). Set KORSAI_HOME to an empty or dedicated directory."
}

link_into_bin_dir() {
    name="$1"
    dest="${BIN_DIR}/${name}"
    if [ -e "$dest" ] && [ ! -L "$dest" ]; then
        die "refusing to overwrite ${dest}: it is a regular file, not a link to an earlier korsai install"
    fi
    ln -sf "${INSTALL_ROOT}/bin/korsai" "$dest"
}

main() {
    [ -n "$DOWNLOADER" ] || die "curl or wget is required to download korsai; install one of them and re-run"
    command -v tar >/dev/null 2>&1 || die "tar is required to unpack korsai"

    target="$(detect_target)"
    tag="$(resolve_version)"
    version="${tag#v}"
    bundle="korsai-${version}-${target}"
    base_url="${RELEASES_URL}/download/${tag}"
    check_install_root

    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT

    echo "Installing korsai ${tag} (${target})..."
    if ! download "${base_url}/${bundle}.tar.gz" "${tmp}/${bundle}.tar.gz"; then
        if [ "$target" = "x86_64-apple-darwin" ]; then
            die "release ${tag} has no Intel macOS bundle (${bundle}.tar.gz); Intel Macs are supported from the release after 0.1.0, or install from source with cargo"
        fi
        die "could not download ${base_url}/${bundle}.tar.gz; check that release ${tag} exists and ships ${target}"
    fi
    download "${base_url}/${bundle}.tar.gz.sha256" "${tmp}/${bundle}.tar.gz.sha256" \
        || die "could not download ${base_url}/${bundle}.tar.gz.sha256"
    verify_sha256 "${tmp}/${bundle}.tar.gz" "${tmp}/${bundle}.tar.gz.sha256"

    parent="$(dirname "$INSTALL_ROOT")"
    mkdir -p "$parent" "$BIN_DIR"
    stage="$(mktemp -d "${parent}/.korsai-stage.XXXXXX")"
    trap 'rm -rf "$tmp" "$stage"' EXIT
    tar -xzf "${tmp}/${bundle}.tar.gz" -C "$stage" --strip-components=1
    [ -x "$stage/bin/korsai" ] || die "archive ${bundle}.tar.gz does not contain bin/korsai"
    printf '%s\n' "$tag" > "$stage/$MARKER"

    if [ -e "$INSTALL_ROOT" ]; then
        old="$(mktemp -d "${parent}/.korsai-old.XXXXXX")"
        mv "$INSTALL_ROOT" "$old/"
        mv "$stage" "$INSTALL_ROOT"
        rm -rf "$old"
    else
        mv "$stage" "$INSTALL_ROOT"
    fi

    link_into_bin_dir korsai
    link_into_bin_dir cargo-korsai

    installed="$("${INSTALL_ROOT}/bin/korsai" --version)" || die "installed binary failed to run: ${INSTALL_ROOT}/bin/korsai --version"
    echo "Installed ${installed} to ${BIN_DIR}/korsai (also ${BIN_DIR}/cargo-korsai for \`cargo korsai\`)"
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
