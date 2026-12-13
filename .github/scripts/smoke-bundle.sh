#!/bin/sh
# Runs a packaged bundle the way a user's machine would: through a symlink in another
# directory, with no rustup, no ~/.cargo/bin and an empty HOME. Checks that
#   korsai --version        prints "korsai <version>"
#   korsai check            reports no findings in tests/fixtures/clean
#   cargo korsai --version  works through a cargo-korsai symlink (cargo from the bundle)
#
#   .github/scripts/smoke-bundle.sh <archive.tar.gz> [docker-image ...]
#   .github/scripts/smoke-bundle.sh <archive.zip>       (Windows, from Git Bash)
#
# With images, runs the same checks inside each container (only /bin/sh is needed there),
# e.g. ubuntu:22.04 debian:bookworm almalinux:8 for a Linux bundle.
set -eu

if [ "${1:-}" = "--inner" ]; then
    # --inner <bundle_dir> <fixture_dir> <version> <work_dir>
    bundle="$2" fixture="$3" version="$4" work="$5"
    mkdir -p "$work/symbin" "$work/home"
    cp -R "$fixture" "$work/fixture_clean"
    ln -sf "$bundle/bin/korsai" "$work/symbin/korsai"
    ln -sf "$bundle/bin/korsai" "$work/symbin/cargo-korsai"
    run() { env -i PATH="$work/symbin:/usr/bin:/bin" HOME="$work/home" "$@"; }

    actual="$(run korsai --version | tr -d '\r')"
    echo "korsai --version: ${actual}"
    [ "$actual" = "korsai ${version}" ] || { echo "expected 'korsai ${version}'" >&2; exit 1; }

    run korsai check "$work/fixture_clean"

    actual="$(cd "$work/fixture_clean" && env -i PATH="$work/symbin:$bundle/bin:/usr/bin:/bin" HOME="$work/home" cargo korsai --version)"
    echo "cargo korsai --version: ${actual}"
    [ "$actual" = "korsai ${version}" ] || { echo "cargo korsai: expected 'korsai ${version}'" >&2; exit 1; }
    exit 0
fi

archive="${1:?usage: smoke-bundle.sh <archive.tar.gz> [docker-image ...]}"
shift
root="$(cd "$(dirname "$0")/../.." && pwd)"
script="$root/.github/scripts/smoke-bundle.sh"

case "$archive" in
    *.zip)
        # Git Bash copies instead of linking, which would move korsai away from its
        # sysroot, so the bundle runs from its own bin/ with only Windows' own
        # directories besides it on PATH: no rustup, no cargo, and an empty home.
        name="$(basename "$archive" .zip)"
        rest="${name#korsai-}"
        version="${rest%-*-pc-windows-msvc}"
        tmp="$(mktemp -d)"
        trap 'rm -rf "$tmp"' EXIT
        7z x -bd -o"$tmp" "$archive" >/dev/null
        bundle="$tmp/$name"
        mkdir -p "$tmp/home"
        cp -R "$root/tests/fixtures/clean" "$tmp/fixture_clean"
        home="$(cygpath -w "$tmp/home")"
        run() {
            env -i PATH="$bundle/bin:/c/Windows/System32:/c/Windows" SYSTEMROOT="${SYSTEMROOT}" \
                TEMP="${TEMP}" TMP="${TMP}" HOME="$home" USERPROFILE="$home" "$@"
        }

        actual="$(run korsai --version | tr -d '\r')"
        echo "korsai --version: ${actual}"
        [ "$actual" = "korsai ${version}" ] || { echo "expected 'korsai ${version}'" >&2; exit 1; }

        run korsai check "$(cygpath -w "$tmp/fixture_clean")"

        actual="$(cd "$tmp/fixture_clean" && run cargo korsai --version | tr -d '\r')"
        echo "cargo korsai --version: ${actual}"
        [ "$actual" = "korsai ${version}" ] || { echo "cargo korsai: expected 'korsai ${version}'" >&2; exit 1; }
        exit 0
        ;;
esac
name="$(basename "$archive" .tar.gz)"
rest="${name#korsai-}"
version="${rest%-*-apple-darwin}"            # the target triple has dashes, the version may too
version="${version%-*-unknown-linux-gnu}"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bundle"
tar -xzf "$archive" -C "$tmp/bundle" --strip-components=1

if [ "$#" -eq 0 ]; then
    echo "== smoke test on the host"
    sh "$script" --inner "$tmp/bundle" "$root/tests/fixtures/clean" "$version" "$tmp/work"
    exit 0
fi

for image in "$@"; do
    echo "== smoke test in ${image}"
    docker run --rm \
        -v "$tmp/bundle:/opt/korsai:ro" \
        -v "$root/tests/fixtures/clean:/fixture:ro" \
        -v "$script:/smoke.sh:ro" \
        "$image" \
        sh -c 'grep -m1 -h PRETTY_NAME /etc/os-release; (ldd --version 2>&1 || true) | head -n 1; sh /smoke.sh --inner /opt/korsai /fixture "$0" /tmp/korsai-smoke' "$version"
done
