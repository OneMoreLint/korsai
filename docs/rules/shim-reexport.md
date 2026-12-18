# `shim-reexport`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

Catches cross-crate `pub use` re-exports or bare `pub type` aliases that a crate's external API does not need, or that callers bypass by importing from another crate. Cleans up leftover migration shims that split import paths and obscure real dependencies.

## What it catches

```rust
// crate `facade`
pub use core_lib::model::Compression;

// crate `app`
use core_lib::model::Compression as Direct;
use facade::Compression;
```

Reports a `pub use` or bare-path `pub type` alias in one workspace crate for an item of another workspace crate when either holds:

- **Unused by public API:** No externally used public signature of the re-exporting crate (function, inherent method, `pub` field, `pub const`/`static`, `pub trait`/trait item, or exported type's generic bounds) names the item.
- **Split imports:** Code outside the re-exporting crate imports the item both through the re-export and through another crate (even if a public signature names it).

## Example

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

## How to fix

- Delete the re-export and import the item from its defining crate wherever it is used.
- **Autofix:** `korsai fix` removes single-path, non-renamed `pub use` lines and rewrites `use` imports to the existing canonical or defining path, rolling back if the workspace stops compiling (e.g., missing dependency). Multi-item `use` groups, renamed re-exports, and `pub type` aliases are left for a human.

## Options

```toml
[workspace.metadata.korsai.rules.shim-reexport]
# Packages that intentionally aggregate dependencies, beyond the umbrella crates and
# `prelude` modules korsai recognizes by itself.
facades = ["my-facade"]
```

## Exemptions & limitations

- **Facades & preludes:** Re-exports in a module named `prelude` or ending in `_prelude` (`testing_prelude`), and all re-exports of a package whose library gathers the API of other workspace packages (it re-exports items of at least three of them and defines at most one type, function or constant of its own per ten re-exports), are deliberate API, as if the package were listed under `facades`. A package that re-exports one package only, or that re-exports beside code of its own, is still checked.
- **Intentional aliases & macro support:** Generic/const-applied `pub type` aliases (`pub type DimWorld = World<Dim>`), `#[cfg(...)]`-gated siblings of the same name in one module, and `#[doc(hidden)]` or `__`-prefixed items/modules are exempt.
- **Macro-written re-exports:** A `pub use` or alias that a macro writes is not reported, including one a proc macro gives the span of a token of its input (`quote_spanned!`), recognized by a name that is not written where its span points.
- **Unchecked re-exports & inline paths:** Glob re-exports (`pub use other::*`) and module/crate re-exports are not checked; only `use` paths starting at a workspace crate count (inline paths like `facade::Compression::new(1)` do not).
- **Expanded type aliases:** A defining crate's type alias is expanded in signatures, so `pub use other::Result` counts as named only when a signature writes `Result` as a path.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[shim-reexport]: <reason>` for the whole file):

```rust
// korsai-ignore[shim-reexport]: <reason>
```
