# `silent-error`

**Profile:** slop · **Severity:** error · **Category:** Error discipline

On by default.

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

## Example

From a run on the rule's test fixture:

```text
error[silent-error]: `col_locations::arm_dropped` silently discards errors: `Err(_) => return Default::default()`
  --> src/lib.rs:28:9
   |
28 |         Err(_) => return Default::default(),
   |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = evidence: `Err(_) => return Default::default()` drops a `FetchError` without returning, logging or explaining it
   = fix: in `col_locations::arm_dropped`, replace `Err(_) => return Default::default()` with `?` or real handling; where dropping an error is right, say why in a comment on that line
   = legit if: every error dropped here cannot happen or does not matter, such as best-effort cleanup; then add `// korsai-ignore[silent-error]: <reason>`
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

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[silent-error]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[silent-error]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(silent-error) — <reason>` still works, with a note naming the new form.

A comment that states the intent on the same line or the line above also marks a discard as deliberate (`let _ = self.print(); // Swallow broken pipe errors`), and so does one inside the `Err` arm. It has to say so: the README lists the words that count.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.silent-error] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Benign cases are skipped by name: `Drop` impls, tests (including dev-only
  test-support crates and dev-only features), `Infallible`, `fmt::Error`,
  `TryFromIntError`, `SystemTimeError`, `chrono::OutOfRangeError`, `VarError`,
  `AccessError` (`std` and `tokio`), `OnceLock::set` / `OnceCell::set` /
  `SetOnce::set`, `rustls::crypto::CryptoProvider::install_default`,
  `EnvFilter::try_from_default_env` / `try_from_env`, `handle.abort()` followed
  by `let _ = handle.await`, `tokio::time::timeout` around `Notify::notified`
  or `CancellationToken::cancelled`, `SendError` / `TrySendError`, `flush()`,
  `stdout`/`stderr` writes, fallbacks evaluated directly inside `log::*` /
  `tracing::*` macros, and `r.as_ref().map(..).unwrap_or*` (including field
  projections such as `p.read.as_ref()...`) when that same place is handled
  later in the block. An error type outside that list that is harmless in your
  code base needs a suppression.
- `if let Ok(..)` without an `else` is reported only for I/O, network, database
  and parse errors; other error types are left alone.
- A discard that logs the error first, at any level
  (`.map_err(|e| warn!(..)).unwrap_or_default()`, `.inspect_err(|e| warn!(..)).ok();`,
  `.unwrap_or_else(|_| { warn!(..); x })`), is not silent: it is left to
  [`log-and-swallow`](log-and-swallow.md).
- A closure that records the failure in captured state
  (`.unwrap_or_else(|_| { unavailable = true; x })`), a negative result that a
  `try_*` sibling exposes (`NothingFound`), and a `&mut self` method that
  records a diagnostic before it returns a marker `Err` are reported. korsai
  does not follow state written by a callee or a closure; suppress them.
- `.unwrap_or(Err(..))` and `.unwrap_or_else(|_| Err(..))` are not reported:
  the error becomes another error.
