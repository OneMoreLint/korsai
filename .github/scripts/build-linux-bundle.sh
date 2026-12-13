#!/usr/bin/env bash
# Builds the Linux release bundle inside an old-glibc container so that it runs on
# distributions older than the CI runner (ubuntu-latest has glibc 2.39; binaries linked
# there need GLIBC_2.34+ symbols and fail on Debian 11, Ubuntu 20.04 or RHEL 8).
#
#   .github/scripts/build-linux-bundle.sh <output_dir> [version]
#
# KORSAI_BUILD_IMAGE   container image (default: quay.io/pypa/manylinux_2_28_<arch>, glibc 2.28)
# KORSAI_BUILD_CACHE   host directory for rustup, the cargo registry and the target dir
#                      (default: target/linux-build, ignored by git); cache it in CI
#
# Needs only docker on the host; works the same on a Linux runner and on a Mac.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${1:?usage: build-linux-bundle.sh <output_dir> [version]}"
VERSION="${2:-}"

case "$(uname -m)" in
  x86_64 | amd64) arch=x86_64 ;;
  aarch64 | arm64) arch=aarch64 ;;
  *) echo "unsupported build architecture: $(uname -m)" >&2; exit 1 ;;
esac
IMAGE="${KORSAI_BUILD_IMAGE:-quay.io/pypa/manylinux_2_28_${arch}}"
CACHE="${KORSAI_BUILD_CACHE:-$ROOT/target/linux-build}"

mkdir -p "$OUT_DIR" "$CACHE/home" "$CACHE/rustup" "$CACHE/cargo"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
CACHE="$(cd "$CACHE" && pwd)"

echo "Building the Linux bundle in ${IMAGE}..."
# The build runs as the invoking user so the host can clean up and cache what it writes.
# rustup reads rust-toolchain.toml, so the container gets exactly the pinned nightly.
docker run --rm \
  --user "$(id -u):$(id -g)" \
  -v "$ROOT:/src" \
  -v "$CACHE:/cache" \
  -v "$OUT_DIR:/out" \
  -w /src \
  -e HOME=/cache/home \
  -e RUSTUP_HOME=/cache/rustup \
  -e CARGO_HOME=/cache/cargo \
  -e CARGO_TARGET_DIR="/cache/target-${arch}" \
  -e CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-auto}" \
  -e VERSION="$VERSION" \
  "$IMAGE" \
  bash -euo pipefail -c '
    export PATH="$CARGO_HOME/bin:$PATH"
    if [ ! -x "$CARGO_HOME/bin/rustup" ]; then
      curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs \
        | RUSTUP_INIT_SKIP_PATH_CHECK=yes sh -s -- -y --profile minimal --default-toolchain none --no-modify-path
    fi
    rustup toolchain install
    echo "glibc in the build image: $(ldd --version | head -n 1)"
    if [ -n "$VERSION" ]; then
      scripts/package-bundle.sh /out "$VERSION"
    else
      scripts/package-bundle.sh /out
    fi
  '
