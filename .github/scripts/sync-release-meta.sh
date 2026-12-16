#!/usr/bin/env bash
# Rebuilds SHA256SUMS.txt on an existing GitHub Release from all uploaded
# korsai-<version>-*.sha256 assets and updates the Homebrew tap formula once
# aarch64-apple-darwin (plus the Linux bundles) are present.
#
# Called by both publish-release and any late-finishing build-macos job so that
# a queued macOS runner that completes after publish-release still fixes
# SHA256SUMS.txt (for install.sh) and Formula/korsai.rb (for Homebrew).
#
# Usage:
#   .github/scripts/sync-release-meta.sh <version>
set -euo pipefail

VERSION="${1:?usage: sync-release-meta.sh <version>}"
TAG="v${VERSION}"
REPO="${GITHUB_REPOSITORY:?GITHUB_REPOSITORY must be set}"
TAP_REPO="${TAP_REPO:-${REPO%/*}/homebrew-tap}"
TAP_DEPLOY_KEY="${TAP_DEPLOY_KEY:-}"

WORK="$(mktemp -d)"
trap 'rm -rf "${WORK}"' EXIT

gh release download "${TAG}" \
  --repo "${REPO}" \
  --pattern "korsai-${VERSION}-*.sha256" \
  --dir "${WORK}"

shopt -s nullglob
SHA_FILES=("${WORK}"/korsai-"${VERSION}"-*.sha256)
if [ "${#SHA_FILES[@]}" -eq 0 ]; then
  echo "::warning::No .sha256 assets found on ${TAG}; nothing to sync."
  exit 0
fi

cat "${SHA_FILES[@]}" | sed 's/  \*/  /' | LC_ALL=C sort -k2 > "${WORK}/SHA256SUMS.txt"
echo "Updated SHA256SUMS.txt for ${TAG}:"
cat "${WORK}/SHA256SUMS.txt"
gh release upload "${TAG}" "${WORK}/SHA256SUMS.txt" --repo "${REPO}" --clobber

if [ -z "${TAP_DEPLOY_KEY}" ]; then
  echo "::warning::HOMEBREW_TAP_DEPLOY_KEY is not set; skipping ${TAP_REPO} update."
  exit 0
fi

case "${VERSION}" in
  *-*)
    echo "Skipping Homebrew tap update for prerelease ${VERSION}."
    exit 0
    ;;
esac

MAC_ARM_FILE="${WORK}/korsai-${VERSION}-aarch64-apple-darwin.tar.gz.sha256"
MAC_X64_FILE="${WORK}/korsai-${VERSION}-x86_64-apple-darwin.tar.gz.sha256"
LIN_X64_FILE="${WORK}/korsai-${VERSION}-x86_64-unknown-linux-gnu.tar.gz.sha256"
LIN_ARM_FILE="${WORK}/korsai-${VERSION}-aarch64-unknown-linux-gnu.tar.gz.sha256"

if [ ! -f "${MAC_ARM_FILE}" ]; then
  echo "::warning::aarch64-apple-darwin bundle is not on ${TAG} yet; deferring ${TAP_REPO} update so Apple Silicon Homebrew users are not broken."
  exit 0
fi
if [ ! -f "${LIN_X64_FILE}" ] || [ ! -f "${LIN_ARM_FILE}" ]; then
  echo "::warning::Linux bundles are missing on ${TAG}; skipping ${TAP_REPO} update."
  exit 0
fi

SHA_MAC_ARM="$(awk '{print $1}' "${MAC_ARM_FILE}")"
SHA_MAC_X64=""
[ -f "${MAC_X64_FILE}" ] && SHA_MAC_X64="$(awk '{print $1}' "${MAC_X64_FILE}")"
SHA_LIN_X64="$(awk '{print $1}' "${LIN_X64_FILE}")"
SHA_LIN_ARM="$(awk '{print $1}' "${LIN_ARM_FILE}")"

# A write deploy key on homebrew-tap; GitHub's host key is pinned rather than trusted on first use.
KEY="${WORK}/tap_deploy_key"
printf '%s\n' "${TAP_DEPLOY_KEY}" > "${KEY}"
chmod 600 "${KEY}"
echo "github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl" > "${WORK}/known_hosts"
export GIT_SSH_COMMAND="ssh -i ${KEY} -o IdentitiesOnly=yes -o UserKnownHostsFile=${WORK}/known_hosts"

TAP_DIR="${WORK}/tap"
git clone "git@github.com:${TAP_REPO}.git" "${TAP_DIR}"
mkdir -p "${TAP_DIR}/Formula"

write_formula() {
  {
    cat <<EOF
class Korsai < Formula
  desc "Deterministic Rust linter against AI slop via rustc_driver"
  homepage "https://github.com/${REPO}"
  version "${VERSION}"
  license "MIT"
  preserve_rpath

  on_macos do
    on_arm do
      url "https://github.com/${REPO}/releases/download/${TAG}/korsai-${VERSION}-aarch64-apple-darwin.tar.gz"
      sha256 "${SHA_MAC_ARM}"
    end
EOF
    if [ -n "${SHA_MAC_X64}" ]; then
      cat <<EOF
    on_intel do
      url "https://github.com/${REPO}/releases/download/${TAG}/korsai-${VERSION}-x86_64-apple-darwin.tar.gz"
      sha256 "${SHA_MAC_X64}"
    end
EOF
    fi
    cat <<EOF
  end

  on_linux do
    on_intel do
      url "https://github.com/${REPO}/releases/download/${TAG}/korsai-${VERSION}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "${SHA_LIN_X64}"
    end
    on_arm do
      url "https://github.com/${REPO}/releases/download/${TAG}/korsai-${VERSION}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "${SHA_LIN_ARM}"
    end
  end

  def install
    libexec.install Dir["*"]
    bin.install_symlink libexec/"bin/korsai"
    bin.install_symlink libexec/"bin/korsai" => "cargo-korsai"
  end

  test do
    assert_match "korsai #{version}", shell_output("#{bin}/korsai --version")
    assert_match "korsai #{version}", shell_output("#{bin}/cargo-korsai korsai --version")
  end
end
EOF
  } > "${TAP_DIR}/Formula/korsai.rb"
}

cd "${TAP_DIR}"
git config user.name 'github-actions[bot]'
git config user.email '41898282+github-actions[bot]@users.noreply.github.com'

for attempt in 1 2 3; do
  write_formula
  git add Formula/korsai.rb
  if git diff --cached --quiet; then
    echo "Formula/korsai.rb is already up to date for ${TAG}."
    exit 0
  fi
  git commit -m "korsai ${TAG}"
  if git push origin main; then
    exit 0
  fi
  echo "Push attempt ${attempt} to ${TAP_REPO} conflicted; rebasing and retrying..."
  git reset --hard origin/main
  git fetch origin main
  git reset --hard origin/main
done

echo "::error::Failed to push Formula/korsai.rb to ${TAP_REPO} after 3 attempts."
exit 1
