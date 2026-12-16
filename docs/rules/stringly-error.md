# `stringly-error`

**Profile:** slop · **Severity:** error · **Category:** Error discipline

Catches public functions and `async fn`s that return `String`, `&str`, or `Cow<str>` as their error type. String errors cannot be matched on, carry no `source()` chain, and force callers to parse text when they later need to tell failures apart.

## What it catches

- Public functions and `async fn`s returning `Result<_, String>`, `Result<_, &str>`, or `Result<_, Cow<str>>`, including through type aliases.

```rust
pub fn parse_port(text: &str) -> Result<u16, String> { .. }
```

## Example

```text
error[stringly-error]: `col_locations::stringly` returns a stringly-typed error (`Result<_, String>` or `&str`)
  --> src/lib.rs:21:8
   |
21 | pub fn stringly() -> Result<u32, String> {
   |        ^^^^^^^^
   = evidence: `col_locations::stringly` is public, so callers outside its module get the failure only as text
   = fix: give `col_locations::stringly` an error enum with a variant per failure that implements `std::error::Error`, or return `anyhow::Error` when callers only report it
   = legit if: every caller only shows the message to a person and never tells failures apart; then add `// korsai-ignore[stringly-error]: <reason>`
```

## How to fix

- Return a typed error `enum` implementing `std::error::Error` (by hand or with `thiserror`).
- At application boundaries where callers only display failures, return `anyhow::Error` or `Box<dyn Error + Send + Sync>`.

## Exemptions & limitations

- **Private functions:** Non-public functions are not reported.
- **Limitations:** Only the error type in the signature is checked; a typed error struct or enum wrapping a bare `String` is not reported.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[stringly-error]: <reason>` for the whole file):

```rust
// korsai-ignore[stringly-error]: <reason>
```
