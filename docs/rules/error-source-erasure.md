# `error-source-erasure`

**Profile:** slop · **Severity:** error · **Category:** Error discipline

Catches code that turns an error into text (`to_string()`, `format!`, `anyhow!("{e}")`) when the target error type could keep it as its `source()`. Erasing the error breaks downcasting, kind matching, and cause chains (`{:#}`, `Caused by:`).

## What it catches

- `.map_err(|e| ..)` closures, `Err(e)` match arms, and `if let Err(e)` branches that build an `Err(..)` (directly, via `return`, or `bail!`) using only the error's text: `e.to_string()`, any `format_args!` macro (`format!`, `anyhow!`, `eyre!`, `bail!`), or `anyhow::Error::msg`. Methods returning an inner error (e.g. `e.into_inner()`) are followed; logging beside the conversion does not keep the error.
- Fires when the source error implements `std::error::Error` (or is `anyhow::Error`, `eyre::Report`, `Box<dyn Error>`) and is `Send + Sync + 'static`, and the target is `anyhow::Error`/`eyre::Report`, `std::io::Error`, `Box<dyn Error>`, a workspace type with a variant/field holding an error, or a type whose text constructor has a sibling associated function taking `std::error::Error` or `Into<Box<dyn Error ..>>` (e.g. `TransportErrorKind::custom_str` vs `custom`).
- For workspace target enums, a variant counts when the erased error converts into it via `Into`; a variant holding an unrelated error counts only when the erased error is itself a workspace error holding another error (leaf errors like syntax/`Utf8Error` are skipped).

```rust
fs::read_to_string(path).map_err(|e| anyhow!("failed to read config: {e}"))?;
fs::read_to_string(path).map_err(|e| AppError::Parse(e.to_string()))?;
text.parse::<u16>().map_err(|e| io::Error::other(e.to_string()))?;

match connect(url).await {
    Ok(socket) => Ok(socket),
    Err(e) => Err(anyhow!("connect: {e}")), // also `return Err(..)`, `bail!("{e}")`
}
```

## Example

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

## How to fix

- With `anyhow`/`eyre`: use `.context("..")` or `.with_context(|| ..)`; in an `Err(e)` arm, use `Err(anyhow::Error::new(e).context(".."))`.
- With a typed error: add a variant holding the error (`#[source]` / `#[from]` with `thiserror`) and use `.map_err(AppError::Io)` or `?`.
- With `std::io::Error` or foreign types: call the error-preserving constructor (`io::Error::other(e)`, `TransportErrorKind::custom(e)`).

## Exemptions & limitations

- **Errors without values:** A source error type without values (`Infallible`, an empty enum) never reaches the conversion and is not reported.
- **Intentional drops & redaction:** `map_err(|_| X::Something)` and text transformed through a function before wrapping (`anyhow!("{}", redact(&e.to_string()))`) are skipped.
- **Structured inspection:** Passing the error to a function (`report(&e)`), reading a field (`e.path`), or calling data-reading methods (`e.kind()`, `e.path()`) is assumed to preserve needed info.
- **Foreign boundaries:** Foreign targets without a sibling `Error`/`Into<Box<dyn Error>>` constructor count as text-only (`serde::de::Error::custom`, `PyErr`, `JsValue`); constructors taking a concrete `Box<dyn Error>` (`tonic::Status::from_error`) are not recognized.
- **Limitations:** `source()` impls are not read (a workspace error storing `io::Error` without exposing `source()` is still reported); text stored in an intermediate local in an `Err(e)` branch (`let msg = e.to_string(); Err(X(msg))`) is not followed.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[error-source-erasure]: <reason>` for the whole file):

```rust
// korsai-ignore[error-source-erasure]: <reason>
```

An intent comment (`// intentionally drop the error: ...`) in the block of `//` lines directly above, or inside the closure/branch, also silences the finding.
