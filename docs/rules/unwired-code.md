# `unwired-code`

Profile: `slop` (on by default) · Severity: error.

## What it catches

Production functions, types and constants that no production code uses:

- items referenced only from tests,
- items kept alive by a bare `#[allow(dead_code)]`,
- unused `pub` items in binaries and `publish = false` crates.

## Why it matters

Coding agents build subsystems, test them in isolation and never call them
from `main`. The code compiles, the tests pass, and the feature does not
exist. `#[allow(dead_code)]` silences the compiler's only warning about it.

## How to fix

Wire the item into the production code path, or delete it together with its
tests. When an item is deliberately kept unused (a feature-gated platform
helper, an FFI entry point), say why with `#[allow(dead_code, reason = "..")]`
or a korsai suppression.

## How to suppress

Put a comment with a reason on the reported line or on the line above it (the
reason is required; without one the suppression is ignored and the finding
says so):

```rust
// korsai: allow(unwired-code) — <why this is fine here>
```

`--` or `:` also work as the separator. For a whole file, put an inner doc
comment in the file's header:

```rust
//! korsai: allow(unwired-code) — <why this is fine in this file>
```

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or
set `[rules.unwired-code] enabled = false`. To adopt korsai on existing code, record
current findings with `korsai check --write-baseline korsai-baseline.json` and
run with `--baseline korsai-baseline.json`.

## Known limitations

- Reachable public API of publishable library crates is exempt: korsai cannot
  see its users.
- Items whose definition korsai cannot locate in a source file (for example,
  code pulled in with `include!` from `OUT_DIR`) are reported without a
  location and cannot be suppressed inline; use `exclude_paths`, `--ignore` or
  a baseline.
- Items used only under a `cfg` that is off in the analyzed configuration look
  unused; run with the matching `--features`/`--target` or suppress them.
