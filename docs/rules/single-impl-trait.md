# `single-impl-trait`

**Profile:** slop · **Severity:** error · **Category:** Dead & hollow layers

On by default.

## What it catches

Internal traits (in binaries, `publish = false` crates, or not reachable from
a publishable crate's API) with no production implementation, or with exactly
one production implementation and no test double.

## Example

From a run on the rule's test fixture:

```text
error[single-impl-trait]: trait `shop::adapters::Directory` has only 1 implementation and no test doubles
   --> src/adapters.rs:113:11
    |
113 | pub trait Directory {
    |           ^^^^^^^^^
    = evidence: one production type implements `shop::adapters::Directory`, and no test implements it
    = fix: use the implementing type directly, move the methods of `shop::adapters::Directory` into its inherent `impl`, and delete the trait
    = legit if: a second implementation is planned soon, or the trait marks a boundary that other crates or a test double will fill; then add `// korsai-ignore[single-impl-trait]: <reason>`
```

## Why it matters

A trait with one implementation is indirection without a second user: more
code to read, dynamic dispatch or generics for nothing. Agents add
"for testability" traits that no test ever implements.

## How to fix

- Delete a trait that nothing implements.
- Replace a single-implementation trait with the concrete type; introduce the
  trait again when a second implementation or a test double appears.
- If the trait is an intentional extension point, suppress the finding and say
  so.

## Not reported

- A trait with an implementation for a type of another crate. The orphan rule forbids an
  inherent `impl` there, so an extension trait is the only way.
- A trait with an implementation that is generic over a type parameter
  (`impl<V: Bound> Trait for Wrapper<V>`); one such impl covers many types.

## Known limitations

- korsai sees one feature and target configuration. An implementation behind a `#[cfg]` that is
  off in that configuration (a `wasm32`-only impl, for example) does not count, so a trait can
  look like it has one implementation. Suppress the finding with a reason.

## Options

```toml
[rules.single-impl-trait]
# A test double counts as a second implementation (the default). With `false`,
# only production implementations count, so a trait with one production
# implementation and a test double is reported too.
count_test_impls = true
# Where a `Self` type must be defined for its implementation to count.
# "trait-crate" (the default): only types of the trait's own crate count, so a
# trait for a type of another crate is an extension trait and is exempt.
# "workspace": types of any workspace crate count, and only an implementation
# for a type outside the workspace exempts the trait as an extension trait.
self_scope = "trait-crate"
```

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[single-impl-trait]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[single-impl-trait]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(single-impl-trait) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or set `[rules.single-impl-trait] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Public traits of publishable library crates are exempt.
- A generic trait (`Handler<M>`) implemented several times for one type
  counts each implementation.
