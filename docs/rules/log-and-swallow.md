# `log-and-swallow`

**Profile:** architecture · **Severity:** warning · **Category:** Error discipline

Catches `Result`-returning functions that only log an error and proceed as if their main effect succeeded. A log line is not error handling—callers see `Ok`, never retry, and failures hide until state is already wrong.

## What it catches

- `Err(e)` arms, `if let Err(e)` branches, and `else` arms of `if let Ok(..)` / `let Ok(..) = .. else` whose only statements are `log`/`tracing` `warn!`/`error!` or `eprintln!`/`println!`/`eprint!`/`print!`/`dbg!` (matched by definition, not name), and that return `Ok(..)`, fall through, or yield a constant (`Default::default()`, `Vec::new()`, literal, `None`, etc.).
- `unwrap_or_else(|e| { warn!(..); default })`, `or_else(|e| { warn!(..); Ok(default) })`, and `map_err`/`inspect_err` logging followed by `.ok()`, `.unwrap_or_default()`, `.unwrap_or(..)`, or `.unwrap_or_else(..)`.
- Branches returning `Ok(..)` directly are always checked; fall-throughs and stand-in values are reported only when the call is the function's **main effect** (runs unconditionally—not inside an `if`, `match`, or loop—and no subsequent `?` or fallible call/await follows it, counted from the `let` binding for stored `Result`s).

```rust
pub fn save_state(path: &Path, state: &str) -> anyhow::Result<()> {
    if let Err(e) = fs::write(path, state) {
        error!("could not persist state: {e}");
    }
    Ok(()) // the caller is told the state was saved
}
```

## Example

```text
warning[log-and-swallow]: `swallow_log::load_config` logs the `std::io::Error` from `std::fs::read_to_string` and returns `Ok(Config::default())`
  --> src/lib.rs:45:16
   |
45 |     let text = match fs::read_to_string(path) {
   |                ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = evidence: the `Err` arm only calls `log::warn!`, then returns `Ok(Config::default())`
   = evidence: it returns `Result`, so `?` could have passed the error on
   = fix: in `swallow_log::load_config`, return the `std::io::Error` from `std::fs::read_to_string` with `?` (add context with `.context(..)` or a variant of your error type) instead of logging it, or handle it
   = legit if: going on after the failure is the intended behavior and callers do not need to know; then say why in a comment in the `Err` arm
```

## How to fix

- Propagate with `?`, adding context (`.context(..)` or a typed error variant).
- Handle the failure: retry, fall back to something that works, or record the failure in the return value.
- If deliberate degradation is intended, explain why in a comment in/above the branch (`// best effort: ...`) or in the function's doc comment.

## Exemptions & limitations

- **Documented intent:** Any comment inside the handling branch, a `//` comment on the line above the branch/arm/statement, or a doc comment mentioning failure/fallback (`fail`, `error`, `panic`, `unread`, `not read`, `unavailable`, `missing`, `without`, `fallback`, `falls back`, `best effort`, `ignore`, `warn`) outside `# Errors`/`# Panics` sections silences the finding.
- **Errors without values:** A `Result` whose error type has no values (`Infallible`, an empty enum) never takes the logging branch and is not reported.
- **Expected-outcome log levels:** `debug!`, `info!`, `trace!`, and `log!`/`event!` with a level argument are treated as expected outcomes and never reported (by this rule or `silent-error`).
- **Scope:** Functions returning `Option` (cannot carry the error), conditional steps (`if dirty { .. }`), and fallbacks followed by more fallible reads are skipped; findings are warnings because deliberate degradation is common in polling loops and secondary steps.
- **Limitations:** Cannot tell if the enclosing function is one iteration of an event loop (judged by return type only); custom logging helpers (`self.log_error(&e)`) are not recognized.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[log-and-swallow]: <reason>` for the whole file):

```rust
// korsai-ignore[log-and-swallow]: <reason>
```

A comment inside or directly above the handling branch, or a doc comment describing the fallback, also silences the finding.
