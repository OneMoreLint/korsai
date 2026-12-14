# `pub-without-workspace-user`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

On by default; `--profile slop` leaves it out.

## What it catches

A `pub` function, method, type or constant in the library of a package with
`publish = false`, when production code of the library uses it and nothing
else does: no other workspace crate, and no binary, test, example or bench
target of the same package.

```rust
// crate `core-lib`, publish = false
impl Engine {
    pub fn run(&mut self, steps: u32) -> u32 {
        for _ in 0..steps {
            self.advance();
        }
        scale(self.ticks)
    }

    pub fn advance(&mut self) {
        self.ticks += 1;
    }
}

pub fn scale(ticks: u32) -> u32 {
    ticks * 2
}

// crate `app`
let mut engine = core_lib::Engine::new();
engine.run(3);
```

`Engine::advance` and `scale` are reported. `Engine::run` is not: `app` calls
it. A use of a member counts for the item that holds it. A `pub use` in
another workspace crate counts as a use. A type that a function used outside the
library takes or returns counts as used too, and so does the type of a `pub`
field of a type used outside the library.

Only items that the crate root reaches are checked. A `pub fn` in a private module
that nothing re-exports is left out: nobody outside the crate can name it, and
rustc's `dead_code` already sees it.

rustc's `unreachable_pub` sees one crate. This rule sees the whole workspace:
an item can be reachable from the crate root and still have no user outside
its crate.

## Example

From a run on the rule's test fixture:

```text
warning[pub-without-workspace-user]: `core_lib::Engine::advance` is `pub`, but only its own library uses it
  --> core/src/lib.rs:17:12
   |
17 |     pub fn advance(&mut self) {
   |            ^^^^^^^
   = evidence: `core_lib` sets `publish = false`, so no crate outside the workspace can use `Engine::advance`
   = evidence: first used at core/src/lib.rs:12:18
   = evidence: no other workspace crate and no binary, test or example target uses `Engine::advance` or its members
   = fix: change `pub` to `pub(crate)` on `Engine::advance`, and widen it again when another crate needs it
```

## Why it matters

`pub` says that other crates depend on the item. When none does, the item
reads as API, and a change to it looks like a breaking change. `pub(crate)`
states the real scope, and rustc's dead-code analysis then sees the item.

## How to fix

Change `pub` to `pub(crate)`. Widen the item again when another crate needs it.

`korsai fix` makes this change itself, and puts it back when the workspace no longer builds.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[pub-without-workspace-user]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[pub-without-workspace-user]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(pub-without-workspace-user) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.pub-without-workspace-user] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- A package that can be published is skipped: users outside the workspace are
  not visible.
- An item that only tests use, or that nothing uses, is left to `unwired-code`.
- Members of a trait, trait impls, fields and enum variants are not checked.
- Only functions and inherent methods with a body count as signatures. A type
  that only a trait method or a `pub const` of a used item names is reported.
