# `tuple-return-indexed`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

On by default; `--profile slop` leaves it out.

## What it catches

A workspace function that declares a tuple of two or more values as its return
type, where production calls read a field of the returned tuple by position.

```rust
pub fn split(text: &str) -> (String, String) {
    ..
}

pub fn measure(text: &Text) -> usize {
    split(&text.0).0.len()
}
```

The calls can come from any crate of the workspace. Method calls
(`text.bounds().2`) and path calls both count. A binding does not hide the
read: `let size = grid.size(); size.1` is reported too, when the local is
immutable and bound to the call itself.

The read can follow `?` and `.await`: `parse(text)?.0`, `fetch(text).await.1`,
`load(text).await?.1`, and `let span = parse(text)?; span.1`. The tuple counts
when the declared return type is the tuple itself, `Result<(A, B), E>` or
`Option<(A, B)>` for `?`, and an `async fn` or `impl Future<Output = (A, B)>`
for `.await`; the layers apply from the inside out.

These are not reported:

- calls that destructure the tuple, such as `let (head, tail) = split(text);`;
- a generic return type that a call fills with a tuple, such as
  `fn same<T>(value: T) -> T` or `fn lift<T>(value: T) -> Result<T, E>`;
- the field of a tuple struct (`Width(usize)`), also through `?`, and a function of another
  crate outside the workspace (`str::split_at`);
- reads in test code, and reads written by another package's macro.

One finding covers one function. It points at the function and lists the
reads as evidence.

## Example

From a run on the rule's test fixture:

```text
warning[tuple-return-indexed]: calls of `fx::span::split` read `.0` of the returned tuple by position
  --> src/span.rs:9:8
   |
 9 | pub fn split(text: &str) -> (String, String) {
   |        ^^^^^
   = evidence: src/span.rs:15:5: reads `.0`
   = fix: return a struct from `fx::span::split` whose fields name the parts of the tuple
   = legit if: the tuple is a pair by nature, such as a key and its value, whose positions need no names; then add `// korsai-ignore[tuple-return-indexed]: <reason>`
```

## Why it matters

`split(text).0` does not say which part of the result it reads. A reader must
open the signature to learn it, and two fields of one type can be swapped
without an error. A struct names each part at every read, and a new field
does not shift the others.

## How to fix

Return a struct whose fields name the parts of the tuple, such as
`struct Halves { head: String, tail: String }`. When the tuple is a pair by
nature, destructure it at the call and name the parts there.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[tuple-return-indexed]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[tuple-return-indexed]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(tuple-return-indexed) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.tuple-return-indexed] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Only `?` and `.await` are followed on the call. A read after another
  adapter (`parse(text).ok()?.0`, `.map(..)`, `.unwrap().0`) is not seen, and
  a function that returns a boxed or pinned future (`Pin<Box<dyn Future>>`)
  is not followed through `.await`.
- A `let mut` local, a local bound through another local, and a tuple that
  leaves the function (a field, an argument, a return) are not followed.
- A call through a closure or a function pointer is not seen.
- A trait method is reported at its declaration in the trait, whatever
  implementation the call reaches.
