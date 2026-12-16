# `stringly-matched-error`

**Profile:** slop · **Severity:** error · **Category:** Error discipline

Catches production code that tells a workspace function's errors apart by their text (`contains`, `starts_with`, `ends_with`, `==`/`!=`, or string-literal `match`). Branching on human-facing messages breaks silently whenever wording changes.

## What it catches

- String comparisons (`contains`, `starts_with`, `ends_with`, `==`/`!=` against a string literal, or a `match` with string-literal arms) on a workspace function's error or its text.
- Traces errors from `Err(e)` patterns (`match`, `if let`, `let .. else`), `map_err`/`or_else`/`unwrap_or_else`/`inspect_err` closure parameters, and `unwrap_err`/`expect_err`, through `let` bindings and text methods (`to_string`, `as_str`, `as_ref`, `to_owned`, `clone`, `trim`, `to_lowercase`).
- Emits one finding per workspace function whose error is text-matched, anchored at the first caller with other callers as evidence.

```rust
pub fn open(name: &str) -> Result<u32, StoreError> { .. }

pub fn open_again(name: &str) -> Result<u32, StoreError> {
    match open(name) {
        Err(e) if e.to_string().starts_with("busy") => open(name),
        other => other,
    }
}
```

## Example

```text
error[stringly-matched-error]: callers tell the errors of `fx::store::open` apart by their text with `starts_with`
  --> src/store.rs:46:19
   |
46 |         Err(e) if e.to_string().starts_with("busy") => open(name),
   |                   ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = evidence: `e.to_string().starts_with("busy")` reads the text of the `store::StoreError` that `fx::store::open` returns
   = fix: match on the variants of `store::StoreError` instead of its text; add a variant to `store::StoreError` for a failure that has none
   = legit if: the text comes from outside the program and has no structure to match, such as the message of a remote peer; then add `// korsai-ignore[stringly-matched-error]: <reason>`
```

## How to fix

- When the error is `String` or `&str`, give the function an error `enum` with a variant per failure callers check, and match on variants.
- When the error is already typed, match on its variants (adding a variant for any case that lacks one).

## Exemptions & limitations

- **Safe patterns & scope:** `matches!(e, StoreError::Busy)`, inspecting a typed error's payload field (`Err(StoreError::Missing(name)) => name.contains(..)`), logging the error, errors from functions outside the workspace, and test code are not reported.
- **Limitations:** Does not follow `format!("{e}")`, unlisted methods or fields on the error, bindings nested inside an `Err` pattern (`Err(Error::Other(message))`), or errors passed as a parameter into another helper function.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[stringly-matched-error]: <reason>` for the whole file):

```rust
// korsai-ignore[stringly-matched-error]: <reason>
```
