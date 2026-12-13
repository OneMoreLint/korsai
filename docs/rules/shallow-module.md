# `shallow-module`

Profile: `architecture` (opt-in) · Severity: error. Run it with `--profile architecture` or `--profile all`, or enable it in `korsai.toml`.

## What it catches

Modules whose public surface exposes a large share of their functions, so the
interface is as complex as the implementation.

## Why it matters

A deep module hides a lot of work behind a small interface. A shallow one
makes callers learn everything inside it. Agents tend to make every helper
`pub` "in case it's needed".

## How to fix

Make helpers private or `pub(crate)`, and expose a few entry points that do
whole jobs.

## How to suppress

Put a comment with a reason on the reported line or on the line above it (the
reason is required; without one the suppression is ignored and the finding
says so):

```rust
// korsai: allow(shallow-module) — <why this is fine here>
```

`--` or `:` also work as the separator. For a whole file, put an inner doc
comment in the file's header:

```rust
//! korsai: allow(shallow-module) — <why this is fine in this file>
```

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or
set `[rules.shallow-module] enabled = false`. To adopt korsai on existing code, record
current findings with `korsai check --write-baseline korsai-baseline.json` and
run with `--baseline korsai-baseline.json`.

## Known limitations

- Opt-in (`architecture` profile).
- Utility modules that are a collection of independent functions by design are
  reported; suppress them with a file-level allow.
