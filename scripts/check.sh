#!/bin/sh
# Run before each commit: self-check korsai, pedantic clippy, and integration tests.
set -eu
cd "$(dirname "$0")/.."
cargo clippy --all-targets -- -D warnings -W clippy::pedantic
cargo test
cargo run --release --bin korsai -- check .
