#!/bin/sh
# Run before each commit. Until onemorelint matches deslop-please on the shared
# fixtures and on deslop-please's own source, deslop-please (the fork that
# ships time-in-test) checks this repository. DESLOP_PLEASE names its binary.
set -eu
cd "$(dirname "$0")/.."
deslop="${DESLOP_PLEASE:-deslop-please}"
"$deslop" --lang rust
cargo clippy --all-targets -- -D warnings -W clippy::pedantic
