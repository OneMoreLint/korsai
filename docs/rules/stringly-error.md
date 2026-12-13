# `stringly-error`

**Profile:** slop · **Severity:** error · **Category:** Error discipline

On by default.

## What it catches

Public functions and `async fn`s that return `Result<_, String>`,
`Result<_, &str>` or `Result<_, Cow<str>>`, also through type aliases.

```rust
pub fn parse_port(text: &str) -> Result<u16, String> { .. }
```

## Example

From a run on the rule's test fixture:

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

## Why it matters

A string error cannot be matched on, carries no source chain and invites
`format!` at every call site. Generated code often picks `String` because it
compiles everywhere; the cost shows up later when callers need to tell "not
found" from "permission denied".

## How to fix

Return a typed error: an `enum` implementing `std::error::Error` (by hand or
with `thiserror`), or `Box<dyn Error + Send + Sync>` / `anyhow::Error` at
application boundaries.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[stringly-error]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[stringly-error]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(stringly-error) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.stringly-error] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Private functions are not reported.
- Only the error type in the signature is checked; a typed error that wraps a
  bare `String` is not reported.
