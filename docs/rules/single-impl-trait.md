# `single-impl-trait`

**Profile:** slop · **Severity:** error · **Category:** Dead & hollow layers

On by default.

## What it catches

Internal traits (in binaries, `publish = false` crates, or not reachable from
a publishable crate's API) with no production implementation, or with exactly
one production implementation and no test double.

A trait with several production implementations and no test double is reported too
when production code uses only one of them through the trait:

- every bound site that names the trait gets the same `Self` type. A bound site is a
  `T: Trait` bound, an `impl Trait` argument, or a coercion to `dyn Trait`. The types
  come from the calls, signatures and fields that fill the parameter, directly or
  through other generics that pass it on.
- calls and bound sites reach at most one implementation. An implementation is
  reached when a call of a trait method resolves to it, when a call names its type as
  `Self`, or when its type fills a bound site.

A `T: Trait` bound counts only when `T` reaches a call through the trait, here or in a
generic that `T` is passed on to, or a coercion to `dyn Trait`. A dummy
`fn touch<T: Trait>(_: &T)` does not make a second type count.

A type without fields that fills no parameter except the bound sites of the trait (a
dummy, a no-op or an empty host) does not count beside the real type. The evidence names
it. With `count_test_impls = true`, the types that test code passes to a bound site count
too, so a second implementation that only tests use keeps the trait.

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

A trait whose bound sites get one type only:

```text
error[single-impl-trait]: trait `fx::Shape` has 2 implementations, but every bound site gets only `Circle`
  --> src/main.rs:1:7
   |
 1 | trait Shape {
   |       ^^^^^
   = evidence: production code fills 2 bound sites that name `fx::Shape` with `Circle` only (the first at src/main.rs:25:13); the other implementations are called directly or not at all
   = fix: take `Circle` at those sites, move the methods of `fx::Shape` into inherent `impl`s of the types that implement it, and delete the trait
   = legit if: the other implementations fill these sites in code korsai does not see (tests, other features, crates outside the workspace, macro output), or the trait is a world view a kernel takes as `&W` and its other implementation is the crate's one empty host, a shape that a project rule can allow; then add `// korsai-ignore[single-impl-trait]: <reason>`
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
- A trait with several implementations that korsai cannot follow everywhere: a bound on
  an associated type, a return-position `impl Trait`, a bound on a type that is not a
  parameter, a bound on a parameter of a trait impl or of an item that a publishable
  library exports, and a coercion to `dyn Trait` from a type korsai cannot name.
- A trait with several implementations and a test double while `count_test_impls` is
  `true`. Test code fills the bound sites with the double; korsai records the types of
  production code only.
- A trait with several implementations and no bound site, when calls reach two or more
  of them.

## Known limitations

- korsai does not monomorphize. A call through `T: Trait` reaches the implementations of
  the types that fill `T`, not the implementations that a monomorphized body calls. An
  implementation that only generated code (a derive, an attribute macro) calls looks
  unreached. A trait with an associated constant or type counts every implementation as
  reached, because code uses those without a call.
- An implementation for `()` or another type of the standard library is an extension
  trait for this rule and exempts the trait.
- korsai sees one feature and target configuration. An implementation behind a `#[cfg]` that is
  off in that configuration (a `wasm32`-only impl, for example) does not count, so a trait can
  look like it has one implementation. Suppress the finding with a reason.

## Options

```toml
[workspace.metadata.korsai.rules.single-impl-trait]
# A test double counts as a second implementation (the default). With `false`,
# only production implementations count, so a trait with one production
# implementation and a test double is reported too. The option also decides
# whether the types that tests pass to a bound site count.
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

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.single-impl-trait] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Public traits of publishable library crates are exempt.
- A generic trait (`Handler<M>`) implemented several times for one type
  counts each implementation.
