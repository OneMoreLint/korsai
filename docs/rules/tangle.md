# `tangle`

Profile: `architecture` (opt-in) · Severity: error. Run it with `--profile architecture` or `--profile all`, or enable it in `korsai.toml`.

## What it catches

Strongly connected groups of types and functions that span several modules or
are too large to hold in mind (more than 7 members).

## Why it matters

A tangle is a cycle at the item level: changing any member risks every
other. Agents patch features in place, adding back-references until a group of
types can only change together.

## How to fix

Pull the shared core into its own module, split responsibilities so
dependencies point one way, or invert a dependency behind a trait or callback.

## How to suppress

Put a comment with a reason on the reported line or on the line above it (the
reason is required; without one the suppression is ignored and the finding
says so):

```rust
// korsai: allow(tangle) — <why this is fine here>
```

`--` or `:` also work as the separator. For a whole file, put an inner doc
comment in the file's header:

```rust
//! korsai: allow(tangle) — <why this is fine in this file>
```

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or
set `[rules.tangle] enabled = false`. To adopt korsai on existing code, record
current findings with `korsai check --write-baseline korsai-baseline.json` and
run with `--baseline korsai-baseline.json`.

## Known limitations

- Opt-in (`architecture` profile): large, carefully designed libraries contain
  big strongly connected groups on purpose; on `jiff` korsai found a 139-item
  tangle across 41 modules.
- Split inherent `impl` blocks, single-module mutual recursion and constant
  tables are skipped.
