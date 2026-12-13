# `single-impl-trait`

Profile: `slop` (on by default) · Severity: error.

## What it catches

Internal traits (in binaries, `publish = false` crates, or not reachable from
a publishable crate's API) with no production implementation, or with exactly
one production implementation and no test double.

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

## How to suppress

Put a comment with a reason on the reported line or on the line above it (the
reason is required; without one the suppression is ignored and the finding
says so):

```rust
// korsai: allow(single-impl-trait) — <why this is fine here>
```

`--` or `:` also work as the separator. For a whole file, put an inner doc
comment in the file's header:

```rust
//! korsai: allow(single-impl-trait) — <why this is fine in this file>
```

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or
set `[rules.single-impl-trait] enabled = false`. To adopt korsai on existing code, record
current findings with `korsai check --write-baseline korsai-baseline.json` and
run with `--baseline korsai-baseline.json`.

## Known limitations

- Public traits of publishable library crates are exempt.
- A generic trait (`Handler<M>`) implemented several times for one type
  counts each implementation.
