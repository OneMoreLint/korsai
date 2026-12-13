# `log-and-swallow`

Profile: `architecture` (opt-in with `--profile architecture` or `--profile all`) · Severity: error.

## What it catches

An error handled only by logging it, after which the code goes on as if the call
had succeeded, in a function that could have propagated it (it returns `Result`
or `Option`):

- an `Err(e)` arm, `if let Err(e)` branch, `else` of `if let Ok(..)`, or `else`
  of `let Ok(..) = .. else` whose statements are only `warn!` / `error!` (`log`
  or `tracing`) or `eprintln!` / `println!` / `eprint!` / `print!` / `dbg!`, and
  that then falls through, returns `Ok(..)` / `Some(..)`, or yields a constant
  (`Default::default()`, `Vec::new()`, a literal, `None`, ...);
- `r.unwrap_or_else(|e| { warn!(..); default })`,
  `r.or_else(|e| { warn!(..); Ok(default) })`;
- `r.inspect_err(|e| warn!(..)).ok()` / `r.map_err(|e| warn!(..)).ok()` used as
  a value.

```rust
pub fn save_state(path: &Path, state: &str) -> anyhow::Result<()> {
    if let Err(e) = fs::write(path, state) {
        error!("could not persist state: {e}");
    }
    Ok(()) // the caller is told the state was saved
}
```

The finding names the function, the error type and the call it came from, and
the notes say which macro was the only handling and how the code went on.
Logging macros are recognized by their definition (the `log` and `tracing`
crates, std's diagnostic items), not by name.

## Why it matters

A log line is not error handling. The caller sees success, retries nothing and
reports nothing; the failure lives in a log nobody reads until the data is
already wrong. Coding agents reach for "log and continue" to keep a flow
running when they do not know what the caller wants.

## How to fix

- Propagate with `?`, adding context (`.context(..)`, a typed variant).
- Handle it: retry, fall back to something that works, record the failure in
  the returned value.
- If going on is right (a best-effort secondary step), say so in a comment in
  the branch or on the line above (`// best effort: ...`).

## How to suppress

```rust
// korsai: allow(log-and-swallow) — <why going on is right here>
```

on the reported line or the line above, or `//! korsai: allow(log-and-swallow) —
<reason>` in the file's header. See [`silent-error`](silent-error.md#how-to-suppress)
for `korsai.toml` and baselines.

## Why it is not in the default profile

Measured on agent-written workspaces (five private repositories, ~255 KLOC), 3
of 30 findings were worth changing. Most of the others were deliberate
degradation that the code cannot show: optional data read with a fallback
(`None`, `0.0`, an empty map) handled downstream, per-block or per-event
refresh methods whose caller loops, secondary steps after the main effect had
succeeded (a commit after the files were written, a button update after the
answer), and contracts stated only in a doc comment or the log message. On
`bstr`, `serde_json`, `regex-automata`, `clap_builder` and `jiff` it reports
nothing.

## Known limitations

- Whether the enclosing function is itself one iteration of an event loop is
  not known: it is judged by the function's return type only.
- Logging through a project's own helper function (`self.log_error(&e)`) is not
  recognized as logging, so such branches are not reported.
- `debug!` / `info!` / `trace!` and `log!` / `event!` with a level argument are
  taken as an expected outcome and never reported.
