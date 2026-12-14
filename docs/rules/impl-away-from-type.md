# `impl-away-from-type`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

On by default; `--profile slop` leaves it out.

## What it catches

- An inherent `impl` block written in a module other than the module of its
  type: `mod consumer { impl super::state::State { pub fn advance(..) } }`.
- An `impl` of a workspace trait for a workspace type, written in a module of
  neither the type nor the trait.

The type is resolved by rustc, so an `impl` through a type alias or a
re-exported path counts like one that names the type directly. A module
inside the type's module (or the trait's) is not away: it sees the type's
private fields, so splitting a long `impl` into files under `state/` beside
`state.rs` is fine.

## Example

From a run on the rule's test fixture:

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

## Why it matters

A reader looks for the operations of a type beside the type. An `impl` in a
consumer module hides part of the type's API, and its methods see the private
fields of the type only through the type's public items, so the type grows
accessors for them. Agents move methods into the module that needs them to
clear a `field-leak` finding; the leak stays, only in another file.

## How to fix

- Move the `impl` block into the module of its type.
- For a trait impl, move it beside the type or beside the trait.
- If the methods need items of the consumer module, write them there as
  functions that take the type and use its public API.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[impl-away-from-type]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[impl-away-from-type]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(impl-away-from-type) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.impl-away-from-type] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- `module-cycle` does not count a call from the module of a type into a method
  of that type written in a sibling module. This rule reports the `impl` of
  that method, so the two rules split the job.
- An `impl` whose move would close a circle of modules is still reported, with
  another fix. Its items use a module that, through the code that stays, uses
  the module of the type, so the type's module cannot depend on what the impl
  needs. That is a layering problem, not a reason to keep the block away from
  its type. The fix names the circle and says to resolve the dependency: move
  the code the impl uses down, split the module of the type, or move the type.
  The rule does not go quiet for such a block, because a quiet rule teaches
  authors to avoid `module-cycle` by placing impls elsewhere. A method of the
  type counts as code of the type's module, wherever it is written. For a trait
  impl, the module of a trait in another package always closes a circle of
  packages, so the fix never names it. A `use` line and the header of an `impl`
  count on neither side.
- Moving the methods out as free functions over public fields is not seen by
  this rule. `accessor-beside-pub-field` and `field-leak` judge the fields.
- Impls written by a macro, impls in tests, impls of traits from outside the
  workspace (`Display`, `From`) and impls for types of another package are not
  judged.
- An `impl` under a disabled `cfg` is not seen.
