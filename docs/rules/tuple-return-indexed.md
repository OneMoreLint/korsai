# `tuple-return-indexed`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

Flags workspace functions returning a tuple when production calls index its fields by position (`.0`, `.1`). Positional reads like `split(text).0` hide which value is being used, allow same-type fields to be swapped silently, and shift meaning if a field is inserted.

## What it catches

- Workspace functions declaring a tuple of two or more values as their return type (directly, or wrapped in `Result`/`Option` for `?` and `async fn`/`impl Future` for `.await`, applied inside out) where production calls from any workspace crate read `.0`, `.1`, etc.
- Tracks method calls, path calls, chains through `?` and `.await` (`parse(text)?.0`, `load(text).await?.1`), and immutable locals bound directly to the call (`let size = grid.size(); size.1`).
- Emits one finding per function, listing each indexed read as evidence.

```rust
pub fn split(text: &str) -> (String, String) { .. }

pub fn measure(text: &Text) -> usize {
    split(&text.0).0.len() // flagged
}
```

## Example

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

## How to fix

- Return a named struct whose fields describe each part (e.g., `struct Halves { head: String, tail: String }`).
- If the tuple is a natural pair, destructure it at the call site (`let (head, tail) = split(text);`).

## Exemptions & limitations

- **Destructured calls & non-tuples:** Destructured bindings, generic return types instantiated with a tuple (`fn same<T>(v: T) -> T`), tuple structs (`Width(usize)`, even through `?`), and external-crate functions (`str::split_at`) are skipped.
- **Unfollowed wrappers & bindings:** Only `?` and `.await` are unwrapped—adapters (`.ok()?`, `.map(..)`, `.unwrap()`), `Pin<Box<dyn Future>>`, `let mut` locals, re-bound locals, and tuples escaping via fields/args/returns are not followed.
- **Tests, macros & indirect calls:** Test reads, external-package macro expansions, closures, and function pointers are skipped.
- **Trait methods:** Reported at the trait declaration regardless of which implementation the call resolves to.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[tuple-return-indexed]: <reason>` for the whole file):

```rust
// korsai-ignore[tuple-return-indexed]: <reason>
```
