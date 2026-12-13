# `error-source-erasure`

Profile: `slop` (on by default) · Severity: error.

## What it catches

A `.map_err(|e| ..)` closure that only uses the error as text to build an
error type that could have kept it as its source:

```rust
fs::read_to_string(path).map_err(|e| anyhow!("failed to read config: {e}"))?;
fs::read_to_string(path).map_err(|e| AppError::Parse(e.to_string()))?;
text.parse::<u16>().map_err(|e| io::Error::other(e.to_string()))?;
```

The text is `e.to_string()`, `format!` / `anyhow!` / `eyre!` arguments (any
`format_args!` expansion) or `anyhow::Error::msg`, recognized by their
definitions. The error is reported when:

- it implements `std::error::Error` (or is `anyhow::Error`, `eyre::Report`,
  `Box<dyn Error>`), and is `Send + Sync + 'static`, so a chain-keeping
  container could take it;
- the target is `anyhow::Error` / `eyre::Report`, `std::io::Error`,
  `Box<dyn Error>`, or a workspace type with a variant or field holding an
  error (`Io(io::Error)`, `source: Box<dyn Error>`, `anyhow::Error`).

## Why it matters

`source()` is how callers and error reporters (`{:#}`, `anyhow`'s `Caused by:`,
tracing's error fields) walk from "config load failed" down to "permission
denied". Turning the error into text keeps the words and loses the type: nobody
can downcast it, match on its kind, or see its own causes. Coding agents write
`anyhow!("{e}")` where `.context(..)` keeps everything.

## How to fix

- With `anyhow` / `eyre`: `.context("failed to read config")` or
  `.with_context(|| format!(..))`.
- With a typed error: a variant that holds the error (`#[source]` / `#[from]`
  with `thiserror`) and `.map_err(AppError::Io)` or `?`.
- With `std::io::Error`: `io::Error::other(e)` instead of `e.to_string()`.

## How to suppress

```rust
// korsai: allow(error-source-erasure) — <why only the text may survive>
```

on the reported line or the line above. A comment stating the intent (`//
intentionally drop the error: ...`) on the line above or inside the closure
also keeps the rule quiet. See [`silent-error`](silent-error.md#how-to-suppress)
for `korsai.toml` and baselines.

## Precision

On agent-written workspaces (five private repositories, ~255 KLOC) 10 of 11
findings were conversions that `.context(..)` would have kept (the other
redacts the message on purpose); on `bstr`, `serde_json`, `regex-automata`,
`clap_builder`, `jiff` and the review's repro workspaces it reports nothing.

## Known limitations

- Only `map_err` closures are checked: `Err(e) => return Err(X(e.to_string()))`
  in a `match` is not.
- `map_err(|_| X::Something)` is not reported: on the corpus it replaced
  low-information errors with a user-facing message, or kept secrets out of a
  message, every time.
- Foreign target types other than `anyhow`, `eyre` and `std::io::Error` count as
  text-only boundaries (`serde::de::Error::custom`, `tonic::Status`, `PyErr`).
- A closure that passes the error to any function (`report(&e)`) is assumed to
  keep it.
