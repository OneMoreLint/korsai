# `duplicate-body`

**Profile:** slop · **Severity:** error · **Category:** Architecture & state

On by default.

## What it catches

Functions in different packages of the workspace that are copies of each
other: the same signature and the same body.

The comparison is on the resolved code, not on the text. Locals count by the
order in which they are bound, so a rename does not change a function.
Every path counts by the definition it resolves to, so `use` lines and
written paths do not change it either. Generic parameters count by position.
A body needs at least 8 expressions.

```rust
// crate `math`
pub fn lerp(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}

// crate `app`, which depends on `math`
pub fn lerp(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}
```

A body with at least 16 expressions is also reported when the copies differ
only in literal values, or in the order of the operands of `+`, `*`, `&`, `|`,
`^`, `==` or `!=` on numbers, `bool` and `char`.

```rust
// crate `math`
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// crate `app`
pub fn retuned(lo: f32, hi: f32, value: f32) -> f32 {
    let k = ((value - lo) / (hi - lo)).clamp(0.0, 1.0);
    k * k * (3.5 - k * 2.0)
}
```

Implementations of standard library traits (`Display::fmt`, `From::from`),
functions that a macro writes, tests and generated files are not compared.
Copies in one package are not reported.

## Example

From a run on the rule's test fixture:

```text
error[duplicate-body]: `app::lerp`, `math::lerp` have the same signature and body
  --> app/src/lib.rs:1:8
   |
 1 | pub fn lerp(t: f32, a: f32, b: f32) -> f32 {
   |        ^^^^
   = evidence: here: `app::lerp`
   = evidence: math/src/lib.rs:1:8: `math::lerp`
   = fix: delete `app::lerp` and call `math::lerp` from the dependency instead
```

## Why it matters

A copied helper drifts. A fix goes into one copy, and the other copy keeps
the bug. Readers cannot tell whether the copies differ on purpose. When one
copy is in a dependency, the other package can call it now.

## How to fix

When one copy is in a package that the other packages depend on, delete the
other copies and call that one. The finding names it and points to the copy
to delete. When the copies differ in literal values, give the kept function
parameters for those values. When no package depends on another, move one
copy into a crate that all of them can depend on.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[duplicate-body]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[duplicate-body]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(duplicate-body) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.duplicate-body] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Statements in a different order make a different body, also when they do
  not depend on each other.
- Field accesses count by the field name, and method calls by the method
  they resolve to; the types of locals without a written type are not
  compared.
- Only workspace crates are read, so a copy of a function of an outside crate
  is not found.
