# Show the recipes
default:
    @just --list

# Everything CI checks: formatting, clippy, the tests, and korsai checking itself
check: fmt clippy test dogfood

# Formatting matches rustfmt
fmt:
    cargo fmt --check

# Clippy pedantic with warnings denied
clippy:
    cargo clippy --all-targets --locked -- -D warnings -W clippy::pedantic

# Unit and fixture tests
test:
    cargo test --locked

# korsai built from this checkout checks this checkout, with the default rules and all rules
dogfood:
    cargo build --release --locked --bins
    ./target/release/korsai check .
    ./target/release/korsai check . --profile all
