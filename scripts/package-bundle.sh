#!/usr/bin/env bash
# Package a standalone, relocatable korsai bundle containing:
#   bin/{korsai,korsai-driver,rustc,cargo}
#   lib/{libLLVM.*,librustc_driver-*}
#   lib/rustlib/<host>/lib/{*.rlib,libstd-*,libtest-*}
#   lib/rustlib/<host>/bin/
#
# Usage:
#   scripts/package-bundle.sh [output_dir] [version_tag]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="${1:-$ROOT/dist}"
VERSION="${2:-$(awk -F'"' '/^version =/{print $2; exit}' "$ROOT/Cargo.toml")}"
HOST="$(rustc -vV | awk '/^host:/{print $2}')"
SYSROOT="$(rustc --print sysroot)"

BUNDLE_NAME="korsai-${VERSION}-${HOST}"
STAGE_DIR="$OUT_DIR/$BUNDLE_NAME"
ARCHIVE="$OUT_DIR/${BUNDLE_NAME}.tar.gz"

echo "Building korsai (${VERSION}) for ${HOST} with portable rpath..."
(cd "$ROOT" && KORSAI_PORTABLE_RPATH=1 cargo build --release --locked --bins)

rm -rf "$STAGE_DIR" "$ARCHIVE" "${ARCHIVE}.sha256"
mkdir -p \
  "$STAGE_DIR/bin" \
  "$STAGE_DIR/lib" \
  "$STAGE_DIR/lib/rustlib/$HOST/lib"

# 1. korsai binaries + matching rustc & cargo
cp "$ROOT/target/release/korsai" "$STAGE_DIR/bin/korsai"
cp "$ROOT/target/release/korsai-driver" "$STAGE_DIR/bin/korsai-driver"
cp "$SYSROOT/bin/rustc" "$STAGE_DIR/bin/rustc"
if [ -f "$SYSROOT/bin/cargo" ]; then
  cp "$SYSROOT/bin/cargo" "$STAGE_DIR/bin/cargo"
fi

# 2. Core compiler shared libraries needed at runtime by korsai-driver and rustc
shopt -s nullglob
for lib in \
  "$SYSROOT"/lib/libLLVM*.dylib \
  "$SYSROOT"/lib/libLLVM*.so* \
  "$SYSROOT"/lib/librustc_driver*.dylib \
  "$SYSROOT"/lib/librustc_driver*.so*; do
  cp -a "$lib" "$STAGE_DIR/lib/"
done

# 3. Standard library rlibs (plus their paired split .rmeta files) and runtime dylibs,
#    skipping the ~250 MB of rustc-dev compiler-internal .rmeta files.
TARGET_LIB="$SYSROOT/lib/rustlib/$HOST/lib"
for f in "$TARGET_LIB"/*.rlib; do
  cp -a "$f" "$STAGE_DIR/lib/rustlib/$HOST/lib/"
  rmeta="${f%.rlib}.rmeta"
  if [ -f "$rmeta" ]; then
    cp -a "$rmeta" "$STAGE_DIR/lib/rustlib/$HOST/lib/"
  fi
done
for f in \
  "$TARGET_LIB"/libstd-*.dylib \
  "$TARGET_LIB"/libstd-*.so \
  "$TARGET_LIB"/libtest-*.dylib \
  "$TARGET_LIB"/libtest-*.so; do
  cp -a "$f" "$STAGE_DIR/lib/rustlib/$HOST/lib/"
done

# 4. Internal linker / helper tools (rust-lld, gcc-ld) used for build scripts & proc-macros
if [ -d "$SYSROOT/lib/rustlib/$HOST/bin" ]; then
  cp -a "$SYSROOT/lib/rustlib/$HOST/bin" "$STAGE_DIR/lib/rustlib/$HOST/bin"
fi
shopt -u nullglob

# 5. Strip write-host metadata and pack archive
mkdir -p "$OUT_DIR"
tar -C "$OUT_DIR" -czf "$ARCHIVE" "$BUNDLE_NAME"

if command -v sha256sum >/dev/null 2>&1; then
  (cd "$OUT_DIR" && sha256sum "${BUNDLE_NAME}.tar.gz" > "${BUNDLE_NAME}.tar.gz.sha256")
else
  (cd "$OUT_DIR" && shasum -a 256 "${BUNDLE_NAME}.tar.gz" > "${BUNDLE_NAME}.tar.gz.sha256")
fi

echo "Packaged: $ARCHIVE ($(du -h "$ARCHIVE" | awk '{print $1}'))"
cat "${ARCHIVE}.sha256"
