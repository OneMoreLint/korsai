# `stringly-matched-error`

**Profile:** slop · **Severity:** error · **Category:** Error discipline

On by default.

## What it catches

Production code that tells the errors of a workspace function apart by their
text. The checks are `contains`, `starts_with` and `ends_with` on the error or
its `to_string()`, `==` or `!=` against a string literal, and a `match` with
string literal arms.

```rust
pub fn open(name: &str) -> Result<u32, StoreError> { .. }

pub fn open_again(name: &str) -> Result<u32, StoreError> {
    match open(name) {
        Err(e) if e.to_string().starts_with("busy") => open(name),
        other => other,
    }
}
```

The rule follows the error from an `Err(e)` pattern (`match`, `if let`,
`let .. else`), from the parameter of a `map_err`, `or_else`, `unwrap_or_else`
or `inspect_err` closure, and from `unwrap_err` / `expect_err`. It also follows
`let` bindings of the `Result`, of the error and of its text, and the text
methods `to_string`, `as_str`, `as_ref`, `to_owned`, `clone`, `trim` and
`to_lowercase`. One finding names the function whose error is read, at its
first such caller; the other callers are evidence.

`matches!(e, StoreError::Busy)`, a field of a typed error
(`Err(StoreError::Missing(name)) => name.contains(..)`), logging the error and
the errors of functions outside the workspace are not reported. Test code is
not reported: a test that checks a message checks the message.

## Example

From a run on the rule's test fixture:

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

## Why it matters

A message is written for a person. When a caller decides on its text, a
reworded message, a translation or an added detail changes what the program
does, and the compiler cannot tell. A typed error gives each failure a name
that the compiler checks at every caller. `stringly-error` reports the
signature; this rule reports the place where the text is parsed.

## How to fix

When the error is a `String` or a `&str`, give the function an error enum with
a variant for each failure that callers check, and match on the variants. When
the error is already typed, match on its variants; add a variant for a failure
that has none.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[stringly-matched-error]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[stringly-matched-error]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(stringly-matched-error) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.stringly-matched-error] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Text made with `format!("{e}")` or read through a field or a method of the
  error other than those listed is not followed.
- A binding inside the `Err` pattern (`Err(Error::Other(message))`) is not
  followed.
- The rule follows locals within one function. An error that a helper takes as
  a parameter and inspects is not reported.
