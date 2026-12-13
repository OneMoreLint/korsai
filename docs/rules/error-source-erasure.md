# `error-source-erasure`

**Profile:** slop · **Severity:** error · **Category:** Error discipline

On by default.

## What it catches

Code that only uses an error as text to build an error type that could have
kept it as its source:

```rust
fs::read_to_string(path).map_err(|e| anyhow!("failed to read config: {e}"))?;
fs::read_to_string(path).map_err(|e| AppError::Parse(e.to_string()))?;
text.parse::<u16>().map_err(|e| io::Error::other(e.to_string()))?;

match connect(url).await {
    Ok(socket) => Ok(socket),
    Err(e) => Err(anyhow!("connect: {e}")), // also `return Err(..)`, `bail!("{e}")`
}
```

It looks at `.map_err(|e| ..)` closures, `Err(e)` arms of a `match` and
`if let Err(e)` branches. In a branch, the text must go into an `Err(..)` the
branch builds (directly, through `return`, or through `bail!`). The text is
`e.to_string()`, `format!` / `anyhow!` / `eyre!` / `bail!` arguments (any
`format_args!` expansion) or `anyhow::Error::msg`, recognized by their
definitions. A method that gives back an error is followed: in
`anyhow!("at {path}: {}", e.into_inner())` the inner error is formatted. Using
the error in a logging macro beside the conversion does not keep it.

The error is reported when:

- it implements `std::error::Error` (or is `anyhow::Error`, `eyre::Report`,
  `Box<dyn Error>`), and is `Send + Sync + 'static`, so a chain-keeping
  container could take it;
- the target is `anyhow::Error` / `eyre::Report`, `std::io::Error`,
  `Box<dyn Error>`, a workspace type with a variant or field holding an error
  (`Io(io::Error)`, `source: Box<dyn Error>`, `anyhow::Error`), or a type whose
  constructor from text has a sibling that takes the error itself: an associated
  function of the same type, without `self`, whose one parameter is bounded by
  `std::error::Error` or `Into<Box<dyn Error ..>>` and that returns the same type
  (alloy's `TransportErrorKind::custom_str(&format!("{e}"))` beside
  `TransportErrorKind::custom(e)`).

A variant of the target counts as evidence when the erased error converts into
the error type that variant holds (`Into`). A variant that holds an unrelated
error type (`Pack(PackError)` while a `serde_json::Error` becomes
`Syntax { message }`) counts only when the erased error is a workspace type that
holds an error itself, so a chain below it is ours to keep. A leaf error (a
syntax error, `Utf8Error`) is not reported then. korsai does not read `source()`
implementations: a workspace error that holds an `io::Error` without exposing it
as its source is still reported.

## Example

From a run on the rule's test fixture:

```text
error[error-source-erasure]: `erasure_map_err::read_to_string_lossy` turns the `std::io::Error` from `std::fs::read_to_string` into text with `to_string()`, dropping its `source()` chain
  --> src/lib.rs:62:5
   |
62 |     fs::read_to_string(path).map_err(|e| AppError::Parse(e.to_string()))
   |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = evidence: `map_err` only uses the error through `to_string()` to build the `AppError`
   = evidence: `AppError::Io` holds a `std::io::Error`, so `AppError` can carry a source
   = fix: in `map_err`, keep the `std::io::Error` from `std::fs::read_to_string` as the source of the `AppError`: `AppError::Io` holds a `std::io::Error`, so `AppError` can carry a source
   = legit if: the error crosses a boundary where its cause must not leak, such as a message sent to a client; then add `// korsai-ignore[error-source-erasure]: <reason>`
```

## Why it matters

`source()` is how callers and error reporters (`{:#}`, `anyhow`'s `Caused by:`,
tracing's error fields) walk from "config load failed" down to "permission
denied". Turning the error into text keeps the words and loses the type: nobody
can downcast it, match on its kind, or see its own causes. Coding agents write
`anyhow!("{e}")` where `.context(..)` keeps everything.

## How to fix

- With `anyhow` / `eyre`: `.context("failed to read config")` or
  `.with_context(|| format!(..))`; in an `Err(e)` arm,
  `Err(anyhow::Error::new(e).context("connect"))`.
- With a typed error: a variant that holds the error (`#[source]` / `#[from]`
  with `thiserror`) and `.map_err(AppError::Io)` or `?`.
- With `std::io::Error`: `io::Error::other(e)` instead of `e.to_string()`.
- With a foreign type that has one: its constructor that takes the error
  (`TransportErrorKind::custom(e)`).

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[error-source-erasure]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[error-source-erasure]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(error-source-erasure) — <reason>` still works, with a note naming the new form.

A comment that states the intent (`// intentionally drop the error: ...`) on the line above, or inside the closure or branch, also keeps the rule quiet.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.error-source-erasure] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Precision

On agent-written workspaces (five private repositories, ~255 KLOC) all 26
findings were conversions that `.context(..)` or a source-keeping constructor
would have kept, and the rule found every instance a manual search did. On
`bstr`, `serde_json`, `regex-automata`, `clap_builder` and `jiff` it reports
nothing.

## Known limitations

- `map_err(|_| X::Something)` is not reported: on the corpus it replaced
  low-information errors with a user-facing message, or kept secrets out of a
  message, every time.
- Text passed through a function before it becomes the error
  (`anyhow!("{}", redact(&e.to_string()))`) is not reported: the message is
  being worked on (secrets removed, cut short), and the error itself might leak
  what was removed.
- Foreign target types without a constructor that takes the error count as
  text-only boundaries (`serde::de::Error::custom`, `PyErr`, `JsValue`). A
  constructor taking a concrete `Box<dyn Error>` (`tonic::Status::from_error`)
  is not recognized.
- A closure or branch that passes the error to any function (`report(&e)`) or
  reads a field of it (`e.path`) is assumed to keep it; a method that reads data
  off it (`e.kind()`, `e.path()`) is not a use as text.
- In an `Err(e)` branch, text first stored in a local
  (`let msg = e.to_string(); Err(X(msg))`) is not followed.
