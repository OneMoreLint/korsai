#!/usr/bin/env bash
# Exercises install.sh against a local fake of GitHub Releases: no network, no GitHub API.
#
#   .github/scripts/test-install.sh                 # dummy bundles for every target
#   .github/scripts/test-install.sh dist/korsai-0.1.0-aarch64-apple-darwin.tar.gz
#
# With a real bundle the installed korsai must also run `korsai check` on
# tests/fixtures/clean. INSTALL_SH_SHELL picks the shell that runs install.sh (default sh;
# use dash on Debian to catch bashisms).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
INSTALLER="$REPO_ROOT/install.sh"
SHELL_BIN="$(command -v "${INSTALL_SH_SHELL:-sh}")"
REAL_BUNDLE="${1:-}"

WORK="$(mktemp -d)"
server_pid=""
cleanup() {
  if [ -n "$server_pid" ]; then kill "$server_pid" 2>/dev/null || true; fi
  rm -rf "$WORK"
}
trap cleanup EXIT

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi
}

publish() { # publish <tag> <archive>
  local dir="$WORK/releases/download/$1"
  mkdir -p "$dir"
  cp "$2" "$dir/"
  (cd "$dir" && sha256 "$(basename "$2")" > "$(basename "$2").sha256")
}

if [ -n "$REAL_BUNDLE" ]; then
  name="$(basename "$REAL_BUNDLE" .tar.gz)"          # korsai-<version>-<target>
  rest="${name#korsai-}"
  VERSION="${rest%-*-apple-darwin}"            # the target triple has dashes, the version may too
  VERSION="${VERSION%-*-unknown-linux-gnu}"
  TAG="v$VERSION"
  publish "$TAG" "$REAL_BUNDLE"
else
  VERSION="9.9.9"
  TAG="v$VERSION"
  for target in aarch64-apple-darwin x86_64-apple-darwin x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
    stage="$WORK/stage/korsai-$VERSION-$target"
    mkdir -p "$stage/bin" "$stage/lib/rustlib"
    printf '#!/bin/sh\necho "korsai %s"\n' "$VERSION" > "$stage/bin/korsai"
    cp "$stage/bin/korsai" "$stage/bin/korsai-driver"
    chmod +x "$stage/bin/korsai" "$stage/bin/korsai-driver"
    tar -C "$WORK/stage" -czf "$WORK/stage/korsai-$VERSION-$target.tar.gz" "korsai-$VERSION-$target"
    publish "$TAG" "$WORK/stage/korsai-$VERSION-$target.tar.gz"
  done
fi

python3 -I "$REPO_ROOT/.github/scripts/fake-release-server.py" "$WORK/releases" "$TAG" "$WORK/port" &
server_pid=$!
# Cold CI runners (macos-15-intel) can take several seconds to start python3.
for _ in $(seq 300); do
  [ -s "$WORK/port" ] && break
  kill -0 "$server_pid" 2>/dev/null || { echo "fake release server exited before it started" >&2; exit 1; }
  sleep 0.1
done
[ -s "$WORK/port" ] || { echo "fake release server did not start within 30s" >&2; exit 1; }
KORSAI_RELEASES_URL="http://127.0.0.1:$(cat "$WORK/port")"
export KORSAI_RELEASES_URL

passed=0
failed=0
ok() { echo "ok   - $1"; passed=$((passed + 1)); }
not_ok() { echo "FAIL - $1" >&2; failed=$((failed + 1)); }

# run_install <home> <bin> [VAR=value...]; output lands in $WORK/out
run_install() {
  local home="$1" bin="$2"
  shift 2
  env HOME="$WORK/home" KORSAI_HOME="$home" KORSAI_BIN_DIR="$bin" "$@" \
    "$SHELL_BIN" "$INSTALLER" > "$WORK/out" 2>&1
}

# A PATH holding only what install.sh needs, minus the commands named.
shim_path() {
  local dir
  dir="$(mktemp -d "$WORK/shim.XXXXXX")"
  for tool in sh uname sysctl curl wget sed tr tail awk sha256sum shasum perl ls mktemp \
              rm dirname mkdir tar gzip mv ln cat head; do
    case " $* " in *" $tool "*) continue ;; esac
    if path="$(command -v "$tool")"; then ln -s "$path" "$dir/$tool"; fi
  done
  echo "$dir"
}

mkdir -p "$WORK/home"

# 1. Latest release resolved through the /latest redirect, fresh prefix.
H="$WORK/t1/share/korsai"; B="$WORK/t1/bin"
if run_install "$H" "$B" && grep -q "Installed korsai $VERSION" "$WORK/out" \
  && [ "$(cat "$H/.korsai-install")" = "$TAG" ] \
  && [ "$("$B/korsai" --version)" = "korsai $VERSION" ] \
  && [ "$("$B/cargo-korsai" --version)" = "korsai $VERSION" ]; then
  ok "fresh install resolves latest via redirect, writes marker, links korsai + cargo-korsai"
else
  not_ok "fresh install"; cat "$WORK/out" >&2
fi

if [ -n "$REAL_BUNDLE" ]; then
  cp -R "$REPO_ROOT/tests/fixtures/clean" "$WORK/fixture_clean"
  if env -i PATH="/usr/bin:/bin" HOME="$WORK/home" "$B/korsai" check "$WORK/fixture_clean" > "$WORK/out" 2>&1 \
    && grep -q "korsai: no findings" "$WORK/out"; then
    ok "installed bundle runs korsai check through the BIN_DIR symlink with a stripped env"
  else
    not_ok "installed bundle check"; cat "$WORK/out" >&2
  fi
fi

# 2. Reinstall over a marked prefix (upgrade path).
touch "$H/stale-file"
if run_install "$H" "$B" KORSAI_VERSION="$VERSION" && [ ! -e "$H/stale-file" ]; then
  ok "reinstall replaces a marked prefix; KORSAI_VERSION without leading v"
else
  not_ok "reinstall over marked prefix"; cat "$WORK/out" >&2
fi

# 3. A prefix laid out by the pre-marker installer is still upgraded.
rm "$H/.korsai-install"
if run_install "$H" "$B" KORSAI_VERSION="$TAG" && [ -f "$H/.korsai-install" ]; then
  ok "upgrades an unmarked install made by an older installer"
else
  not_ok "legacy upgrade"; cat "$WORK/out" >&2
fi

# 4. A user directory that is not a korsai install is never deleted.
H4="$WORK/t4/.local"
mkdir -p "$H4/share"; echo keep > "$H4/share/precious"
if ! run_install "$H4" "$WORK/t4/bin" && grep -q "refusing to replace" "$WORK/out" \
  && [ "$(cat "$H4/share/precious")" = keep ]; then
  ok "refuses a non-empty, non-korsai KORSAI_HOME and leaves it intact"
else
  not_ok "foreign KORSAI_HOME guard"; cat "$WORK/out" >&2
fi

# 5. An empty existing directory is fine.
H5="$WORK/t5/korsai"; mkdir -p "$H5"
if run_install "$H5" "$WORK/t5/bin"; then
  ok "installs into an existing empty directory"
else
  not_ok "empty KORSAI_HOME"; cat "$WORK/out" >&2
fi

# 6. A regular file named korsai in BIN_DIR is not overwritten.
mkdir -p "$WORK/t6/bin"; echo mine > "$WORK/t6/bin/korsai"
if ! run_install "$WORK/t6/korsai" "$WORK/t6/bin" && grep -q "refusing to overwrite" "$WORK/out" \
  && [ "$(cat "$WORK/t6/bin/korsai")" = mine ]; then
  ok "does not clobber a foreign korsai file in KORSAI_BIN_DIR"
else
  not_ok "BIN_DIR guard"; cat "$WORK/out" >&2
fi

# 7. A missing release asset fails with a clear message (Intel Macs get their own wording).
if ! run_install "$WORK/t7/korsai" "$WORK/t7/bin" KORSAI_VERSION=v0.0.0 \
  && grep -qE "could not download|has no Intel macOS bundle" "$WORK/out"; then
  ok "missing release asset reports what could not be downloaded"
else
  not_ok "missing asset message"; cat "$WORK/out" >&2
fi

# 8. Neither curl nor wget.
if ! run_install "$WORK/t8/korsai" "$WORK/t8/bin" PATH="$(shim_path curl wget)" \
  && grep -q "curl or wget is required" "$WORK/out"; then
  ok "no downloader: clear error"
else
  not_ok "no downloader message"; cat "$WORK/out" >&2
fi

# 9. wget fallback, including the /latest redirect.
if command -v wget >/dev/null 2>&1; then
  if run_install "$WORK/t9/korsai" "$WORK/t9/bin" PATH="$(shim_path curl)" \
    && [ "$("$WORK/t9/bin/korsai" --version)" = "korsai $VERSION" ]; then
    ok "wget fallback resolves latest and installs"
  else
    not_ok "wget fallback"; cat "$WORK/out" >&2
  fi
else
  echo "skip - wget fallback (wget not installed)"
fi

echo "install.sh: $passed passed, $failed failed"
[ "$failed" -eq 0 ]
