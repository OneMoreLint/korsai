# `shim-reexport`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

On by default; `--profile slop` leaves it out.

## What it catches

A `pub use` or a `pub type` alias in one workspace crate for an item of another
workspace crate, when one of these holds:

- No public signature of the re-exporting crate used from outside the crate
  (function, inherent method, `pub` field, `pub const`/`static`, `pub trait` or
  trait item, or exported type's generic bounds) names the item.
- Code outside the re-exporting crate imports the item both through the
  re-export and through another crate.

```rust
// crate `facade`
pub use core_lib::model::Compression;

// crate `app`
use core_lib::model::Compression as Direct;
use facade::Compression;
```

A re-export that a public signature needs is part of the crate's API: callers
of `pub fn parse(..) -> Result<u8, Error>` need a name for `Error`. That
re-export is not reported, as long as callers do not also import the item
from its own crate.

A `pub type` that applies generic or const arguments (`pub type DimWorld =
World<Dim>`) defines a new type shape and is not reported; only an alias whose
right side is a bare path counts. A `#[cfg(...)]`-gated `pub type` or `pub use`
with a `#[cfg(...)]` sibling of the same name in the same module selects a
target by configuration and is not reported. An item that is `#[doc(hidden)]`,
or whose name or module name starts with `__`, is macro support that callers
never import by hand and is not reported.

## Example

From a run on the rule's test fixture:

```text
warning[shim-reexport]: `facade::Compression` re-exports `core_lib::model::Compression`, but no public signature of `facade` names it, and callers import it through more than one path
  --> facade/src/lib.rs:1:26
   |
 1 | pub use core_lib::model::Compression;
   |                          ^^^^^^^^^^^
   = evidence: the item is `core_lib::model::Compression` at core/src/model.rs:1:12
   = evidence: no public function of `facade` that is called from outside `facade` takes or returns `Compression`
   = evidence: imported as `core_lib::model::Compression` at app/src/main.rs:1:37
   = evidence: imported as `facade::Compression` at app/src/main.rs:2:13
   = fix: delete the re-export `facade::Compression` and import `core_lib::model::Compression` from its own crate where it is used
```

## Why it matters

A re-export that the crate's own API does not need is a shim: it is often what
is left after an item moves to another crate. It gives the item a second path,
callers split between the two paths, and the dependency on the defining crate
hides behind the re-exporting one.

## How to fix

Delete the re-export. Import the item from the crate that defines it wherever
it is used.

`korsai fix` makes this change itself for a `pub use` of one path alone on its line that keeps the item's name: it deletes the re-export and rewrites each `use` through it to the path other imports of the item already use, or to where the item is defined. It puts the change back when the workspace no longer builds, such as when a caller does not depend on the defining crate.

## Options

```toml
[workspace.metadata.korsai.rules.shim-reexport]
# Packages that gather the API of their dependencies on purpose, such as a
# prelude or an umbrella crate. Their re-exports are not reported.
facades = ["prelude"]
```

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[shim-reexport]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[shim-reexport]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(shim-reexport) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.shim-reexport] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Glob re-exports (`pub use other::*`) and re-exports of a module or a crate
  are not checked.
- Only `use` paths that start at a workspace crate count as imports. A path
  written inline in code (`facade::Compression::new(1)`) does not.
- A type alias of the defining crate is expanded in signatures: `pub use
  other::Result` is named only by a signature that writes `Result` as a path.
