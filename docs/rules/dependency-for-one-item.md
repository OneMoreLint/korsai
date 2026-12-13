# `dependency-for-one-item`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

On by default; `--profile slop` leaves it out.

## What it catches

A workspace crate with a normal dependency (`[dependencies]`) on another
workspace crate, when its production code uses exactly one item of that
dependency.

```toml
# crate `app`
[dependencies]
util = { path = "../util" }
```

```rust
// crate `app`
fn main() {
    println!("{}", util::clamp(12, 0, 10));
}
```

Each function, method, type, constant and field counts as its own item: a
crate that calls `Range::new` and `Range::clamp` uses more than one item of
`util`.
A `use` through the dependency (`use facade::Range;`) and a `pub use` or
`pub type` of one of its items count as uses of the dependency. A glob
re-export of the dependency (`pub use util::*;`) exempts it. A dependency of
which production code uses no item is not reported.

These edges are not reported either:

- Another workspace crate uses the item too. The dependency is then the
  shared home of the item, and there is nothing to move.
- The item reaches every other item that the dependency exports: through its
  fields, variants and methods, and through the items that their bodies name
  within the dependency, transitively. Such an item is the entry point of the
  dependency, such as a plugin type whose `build` adds the systems of its
  crate. A dependency that exports only the item is a case of this rule.

## Example

From a run on the rule's test fixture:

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

## Why it matters

A dependency edge for one item often means that the item lives in the wrong
crate: a helper that belongs to its only user, or to the concept that it
serves. The edge couples the build of both crates, and it makes the
dependency graph claim a relation that the code does not have.

## How to fix

Move the item to its user and remove the dependency.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[dependency-for-one-item]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[dependency-for-one-item]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(dependency-for-one-item) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.dependency-for-one-item] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Dependencies outside the workspace, dev-dependencies and build-dependencies
  are not checked.
- A path written inline through a re-exporting crate
  (`facade::Range::new(0, 10)`) counts for the crate that defines the item,
  not for the re-exporting crate. A `use` of the same path counts for both.
