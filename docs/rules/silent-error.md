# `silent-error`

Profile: `slop` (on by default) · Severity: error.

## What it catches

Production code that throws away an error without looking at it:

- `let _ = <expr returning Result>;`
- `.ok();` used as a statement
- `.unwrap_or(..)`, `.unwrap_or_default()` and `.unwrap_or_else(|_| ..)` on a `Result`
- `Err(_) => {}` match arms

```rust
pub fn save(config: &Config) {
    let _ = fs::write("config.toml", config.to_string()); // the write may fail unnoticed
}
```

## Why it matters

A dropped error is a bug that never shows up in tests or logs. Coding agents
reach for `let _ =` and `.unwrap_or_default()` to make the compiler stop
complaining about an unused `Result`: the code compiles, the happy path works,
and the failure path is gone.

## How to fix

- Propagate with `?` and let the caller decide.
- Handle the error: retry, fall back with a log line, or turn it into a
  domain error.
- If ignoring it really is right (best-effort cleanup, a closed channel at
  shutdown), suppress the finding and write down why.

## How to suppress

Put a comment with a reason on the reported line or on the line above it (the
reason is required; without one the suppression is ignored and the finding
says so):

```rust
// korsai: allow(silent-error) — <why this is fine here>
```

`--` or `:` also work as the separator. For a whole file, put an inner doc
comment in the file's header:

```rust
//! korsai: allow(silent-error) — <why this is fine in this file>
```

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or
set `[rules.silent-error] enabled = false`. To adopt korsai on existing code, record
current findings with `korsai check --write-baseline korsai-baseline.json` and
run with `--baseline korsai-baseline.json`.

## Known limitations

- Benign cases are skipped by name: `Drop` impls, tests, `Infallible`,
  `fmt::Error`, `TryFromIntError`, `VarError`, `SendError`/`TrySendError`,
  `flush()`, `stdout`/`stderr` writes and others listed in the README. An error
  type outside that list that is harmless in your code base needs a
  suppression.
- Only the listed patterns are detected; other ways to drop an error (for
  example `if let Ok(..)` without an `else`) are not reported.
- A discard that logs the error first, at any level
  (`.map_err(|e| warn!(..)).unwrap_or_default()`, `.inspect_err(|e| warn!(..)).ok();`,
  `.unwrap_or_else(|_| { warn!(..); x })`), is not silent: it is left to
  [`log-and-swallow`](log-and-swallow.md), which is not in the default profile.
