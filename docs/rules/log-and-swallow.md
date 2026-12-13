# `log-and-swallow`

**Profile:** architecture · **Severity:** warning · **Category:** Error discipline

On by default; `--profile slop` leaves it out.

## What it catches

An error handled only by logging it, after which a function that could have
propagated it (it returns `Result`) goes on as if its main effect had
succeeded:

- an `Err(e)` arm, `if let Err(e)` branch, `else` of `if let Ok(..)`, or `else`
  of `let Ok(..) = .. else` whose statements are only `warn!` / `error!` (`log`
  or `tracing`) or `eprintln!` / `println!` / `eprint!` / `print!` / `dbg!`, and
  that then returns `Ok(..)`, falls through, or yields a constant
  (`Default::default()`, `Vec::new()`, a literal, `None`, ...);
- `r.unwrap_or_else(|e| { warn!(..); default })`,
  `r.or_else(|e| { warn!(..); Ok(default) })`;
- `r.map_err(|e| warn!(..))` or `r.inspect_err(|e| warn!(..))` followed by
  `.ok()`, `.unwrap_or_default()`, `.unwrap_or(x)` or `.unwrap_or_else(..)`, as
  a value or as a statement.

```rust
pub fn save_state(path: &Path, state: &str) -> anyhow::Result<()> {
    if let Err(e) = fs::write(path, state) {
        error!("could not persist state: {e}");
    }
    Ok(()) // the caller is told the state was saved
}
```

A branch that returns `Ok(..)` itself is always judged. A branch that falls
through, or a stand-in value the code goes on with, is reported only when the
swallowed call is the function's main effect:

- it runs on every path through the function: not inside an `if` branch or a
  `match` arm, nor a loop;
- no other fallible work follows it: no `?`, and no other call or `.await`
  giving a `Result` (adapters such as `map_err` or `context` do not count). For
  a `Result` kept in a local (`let (a, b) = join!(..)`), the work counted starts
  where the local was bound.

The finding names the function, the error type and the call it came from, and
the notes say which macro was the only handling and how the code went on.
Logging macros are recognized by their definition (the `log` and `tracing`
crates, std's diagnostic items), not by name.

## Example

From a run on the rule's test fixture:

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
  the branch or on the line above (`// best effort: ...`), or in the function's
  doc comment (`/// A failed read keeps the last price.`).

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[log-and-swallow]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[log-and-swallow]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(log-and-swallow) — <reason>` still works, with a note naming the new form.

Any comment in the handling branch, or a plain `//` comment on the line above the branch, the `Err` arm or the statement holding it (inside the function), counts as the reason. So does a doc comment of the function that speaks of failure (`fail`, `error`, `panic`, `unread`, `not read`, `unavailable`, `missing`, `without`, `fallback`, `falls back`, `best effort`, `ignore`, `warn`), outside its `# Errors` / `# Panics` sections, which document what is propagated.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.log-and-swallow] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Why its findings are warnings

Measured on agent-written workspaces (five private repositories, ~255 KLOC),
the first version reported 45 sites, 2 of them worth changing. Most were
deliberate degradation: optional data read with a fallback handled downstream,
per-pass steps of polling loops, secondary steps after the main effect had
succeeded (a commit after the files were written, a button update after the
answer), and contracts stated in a comment or doc comment. The main-effect
criterion, the comment rules and leaving out `Option` functions bring that to
1 finding, which is worth changing, at the cost of one of the 2 (a fallback in
a function that goes on to more fallible reads). One finding is too few to call
the rule precise. On `bstr`, `serde_json`, `regex-automata`, `clap_builder` and
`jiff` it reports nothing.

## Known limitations

- Whether the enclosing function is itself one iteration of an event loop is
  not known: it is judged by the function's return type only.
- A conditional save (`if dirty { if let Err(e) = save() { warn!(..) } }`) and a
  fallback followed by more fallible reads are not reported, though some of them
  are worth changing.
- `Option` functions are not judged: `None` cannot carry the error, though
  `Option<T>` returned to a caller that wanted to know why is a smell of its own.
- Logging through a project's own helper function (`self.log_error(&e)`) is not
  recognized as logging, so such branches are not reported.
- `debug!` / `info!` / `trace!` and `log!` / `event!` with a level argument are
  taken as an expected outcome and never reported (by this rule or by
  `silent-error`).
