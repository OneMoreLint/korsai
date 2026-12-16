# `accessor-beside-pub-field`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

Catches pure inherent `&self` getters for a field that callers can already read directly. Eliminates split access paths where some callers use the field and others call a getter that encapsulates nothing.

## What it catches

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

- Inherent `&self` methods that only return, copy, `.clone()`, or borrow one direct field of `self` without mutating state.
- Reported when the field is visible at least as far as the method: both are in a library's public API, or the method is not in the public API and the field has any `pub(..)` visibility.

## Example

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

## How to fix

- Make the field private and keep the accessor so the type controls access.
- Or delete the accessor and let callers read the field directly.
- **Autofix:** `korsai fix` makes fields private when every field on the struct is a bare `pub`, rolling back if the workspace stops compiling. Other visibilities or choosing to delete the accessor are left for a human.

## Exemptions & limitations

- **Visibility granularity:** A `pub(crate)` field with a library public-API getter is exempt (the getter gives external users read-only access), whereas a `pub(crate)` field with a `pub(super)` getter in a binary is still reported because korsai only distinguishes library public API from any `pub(..)`.
- **Non-getters ignored:** Indirect or `Deref` field reads (`self.inner.count`), builders (`with_*` consuming `self`), setters (`&mut self`), by-value `self` getters, multi-field reads, and computing accessors (`self.len == 0`, `self.bits + 0`) are not reported.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[accessor-beside-pub-field]: <reason>` for the whole file):

```rust
// korsai-ignore[accessor-beside-pub-field]: <reason>
```
