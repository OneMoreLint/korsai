# `accessor-beside-pub-field`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

On by default; `--profile slop` leaves it out.

## What it catches

A pure getter: an inherent method that takes `&self`, only hands out one
field of `self` (returned, copied, `.clone()`d or borrowed), and writes
nothing, while the field itself is visible at least as far as the method:

```rust
pub struct Q {
    pub bits: u8,
}

impl Q {
    pub fn bits(&self) -> u8 {
        self.bits
    }
}
```

The field reaches at least as far as the method when the field is part of
the public API of the library and so is the method, or when the method is not
part of the public API and the field has any `pub(..)` visibility.

## Example

From a run on the rule's test fixture:

```text
warning[accessor-beside-pub-field]: `Q::bits` hands out the field `bits`, which its callers can already reach without it
  --> src/q.rs:12:12
   |
12 |     pub fn bits(&self) -> u8 {
   |            ^^^^
   = evidence: the field `Q::bits` at src/q.rs:2:9 is not private, so callers reach it without `Q::bits`
   = fix: make the field `bits` private and keep `fx::q::Q::bits`, or delete `fx::q::Q::bits` and let callers use the field
   = legit if: the field is open on purpose, such as for construction or pattern matching, and `Q::bits` is a deliberate second path; then add `// korsai-ignore[accessor-beside-pub-field]: <reason>`
```

## Why it matters

Two paths to one value split the callers: some read the field, some call the
method, and a later change to one path misses the other. The method also hides
nothing, because the field stays open.

## How to fix

- Make the field private and keep the accessor, so the type keeps control of
  the value.
- Or delete the accessor and let callers use the field.

`korsai fix` makes the first change itself when every field is a bare `pub`, and puts it back when the workspace no longer builds.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[accessor-beside-pub-field]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[accessor-beside-pub-field]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(accessor-beside-pub-field) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.accessor-beside-pub-field] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- korsai knows only whether a field has some `pub(..)` visibility and whether
  an item is part of a library's public API. A `pub(crate)` field with a
  `pub(super)` getter in a binary is reported, though the field reaches
  further than the getter.
- A `pub(crate)` field with a getter in the public API of a library is not
  reported: the getter gives outside users a read-only path.
- Only accessors of the type's own fields count. A method that reads a field
  of a field (`self.inner.count`), or a field reached through `Deref`, is not
  an accessor here.
- Builders (`with_*`, consuming `self`), setters (`&mut self`), getters that
  take `self` by value, and methods that read more than one field are not
  pure getters and are not reported.
- An accessor that computes (`self.len == 0`, `self.bits + 0`) is not an
  accessor here.
