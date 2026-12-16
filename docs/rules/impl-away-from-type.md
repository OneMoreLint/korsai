# `impl-away-from-type`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

Flags `impl` blocks written outside their type's (or workspace trait's) module. Scattering methods into consumer modules hides part of the type's API and forces it to expose internal fields or accessors—often just shifting a `field-leak` into another file.

## What it catches

- An inherent `impl` block written in a module other than its type's module (e.g., `mod consumer { impl super::state::State { ... } }`).
- An `impl` of a workspace trait for a workspace type written in a module of neither the type nor the trait.
- Types are resolved by `rustc`, so impls written through a type alias or re-export count the same as naming the type directly.

## Example

```text
warning[impl-away-from-type]: `impl State` is written in `fx::consumer`, away from its type `State`
  --> src/consumer.rs:1:1
   |
 1 | impl super::state::State {
   | ^^^^
   = evidence: the type is `fx::state::State` at src/state.rs:1:12
   = fix: move `impl State` into `fx::state`, beside `State`; if its methods need items of `fx::consumer`, write them there as functions that take `State` and use its public API
   = legit if: `fx::consumer` is meant to extend `fx::state::State`, such as a module that adds the type's operations for one feature; then add `// korsai-ignore[impl-away-from-type]: <reason>`
```

## How to fix

- Move an inherent `impl` into the module of its type (or a submodule beneath it).
- Move a workspace trait `impl` beside either the type or the trait.
- If the methods need items from the consumer module, rewrite them there as free functions taking the type via its public API.

## Exemptions & limitations

- **Child submodules:** Submodules inside the type's (or trait's) module are allowed—they can see private fields, so splitting a large `impl` into files under `state/` beside `state.rs` is fine.
- **Cycle-closing moves:** An `impl` whose move would close a module cycle is still reported, with a fix naming the cycle and advising to resolve the layering (move shared code down, split the type's module, or move the type). Methods count as code of the type's module; `use` items and `impl` headers count on neither side; cross-package trait modules are never suggested as targets.
- **Split with `module-cycle`:** `module-cycle` ignores calls from a type's module into sibling-module methods of that type because this rule catches the misplaced `impl`.
- **Free functions over `pub` fields:** Moving methods out as free functions is outside this rule; `field-leak` and `accessor-beside-pub-field` judge those fields.
- **Skipped cases:** Macro-generated impls, impls in tests, impls of external traits (`Display`, `From`), impls for foreign-package types, and impls under disabled `cfg` flags.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[impl-away-from-type]: <reason>` for the whole file):

```rust
// korsai-ignore[impl-away-from-type]: <reason>
```
