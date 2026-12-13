# `stringly-error`

Profile: `slop` (on by default) · Severity: error.

## What it catches

Public functions and `async fn`s that return `Result<_, String>`,
`Result<_, &str>` or `Result<_, Cow<str>>`, also through type aliases.

```rust
pub fn parse_port(text: &str) -> Result<u16, String> { .. }
```

## Why it matters

A string error cannot be matched on, carries no source chain and invites
`format!` at every call site. Generated code often picks `String` because it
compiles everywhere; the cost shows up later when callers need to tell "not
found" from "permission denied".

## How to fix

Return a typed error: an `enum` implementing `std::error::Error` (by hand or
with `thiserror`), or `Box<dyn Error + Send + Sync>` / `anyhow::Error` at
application boundaries.

## How to suppress

Put a comment with a reason on the reported line or on the line above it (the
reason is required; without one the suppression is ignored and the finding
says so):

```rust
// korsai: allow(stringly-error) — <why this is fine here>
```

`--` or `:` also work as the separator. For a whole file, put an inner doc
comment in the file's header:

```rust
//! korsai: allow(stringly-error) — <why this is fine in this file>
```

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or
set `[rules.stringly-error] enabled = false`. To adopt korsai on existing code, record
current findings with `korsai check --write-baseline korsai-baseline.json` and
run with `--baseline korsai-baseline.json`.

## Known limitations

- Private functions are not reported.
- Only the error type in the signature is checked; a typed error that wraps a
  bare `String` is not reported.
