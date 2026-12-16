# `dependency-for-one-item`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

Flags a workspace crate whose `[dependencies]` pulls in another workspace crate only to use a single item. One-item dependency edges couple builds unnecessarily, misrepresent the crate graph, and usually mean a helper lives in the wrong crate.

## What it catches

- A workspace crate with a normal `[dependencies]` edge to another workspace crate when production code uses exactly one item from that dependency.
- Each function, method, type, constant, and field counts as its own item (calling both `Range::new` and `Range::clamp` counts as two items).
- A `use` through the dependency (`use facade::Range;`) and a `pub use` or `pub type` of one of its items count as uses.

```toml
# crate `app`
[dependencies]
util = { path = "../util" }
```

```rust
// crate `app`
fn main() {
    println!("{}", util::clamp(12, 0, 10)); // only item used from `util`
}
```

## Example

```text
warning[dependency-for-one-item]: `app` depends on `util` for one item, `util::clamp`
  --> app/src/main.rs:2:20
   |
 2 |     println!("{}", util::clamp(12, 0, 10));
   |                    ^^^^^^^^^^^
   = evidence: the only item of `util` that production code of `app` uses is `util::clamp`
   = evidence: `util::clamp` is defined at util/src/lib.rs:16:8
   = evidence: no other workspace crate uses `util::clamp`
   = evidence: `util` exports items that `util::clamp` does not reach
   = fix: move `util::clamp` into `app` and remove `util` from the `[dependencies]` of `app`
```

## How to fix

- Move the item into the consuming crate and remove the dependency from `[dependencies]`.

## Exemptions & limitations

- **Shared items:** Skipped if another workspace crate also uses the item (the dependency is its shared home).
- **Crate entry points:** Skipped when the single item transitively reaches every other exported item of the dependency through its fields, variants, methods, and bodies (e.g., a plugin type). A crate that exports *only* that item is still reported.
- **Glob re-exports & unused deps:** A glob re-export (`pub use util::*;`) exempts the dependency, and dependencies with zero production uses are not reported.
- **Unchecked dependency kinds:** External crates, `[dev-dependencies]`, and `[build-dependencies]` are skipped.
- **Inline re-export paths:** An inline path through a facade crate (`facade::Range::new(0, 10)`) counts only for the defining crate, whereas a `use` of that path counts for both.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[dependency-for-one-item]: <reason>` for the whole file):

```rust
// korsai-ignore[dependency-for-one-item]: <reason>
```
