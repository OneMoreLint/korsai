# `duplicate-body`

**Profile:** slop · **Severity:** error · **Category:** Architecture & state

Flags functions in different workspace packages that share the same signature and body. Copied helpers drift when a bug fix lands in only one copy, and readers cannot tell whether two implementations differ on purpose.

## What it catches

- **Exact semantic duplicates (≥ 8 expressions):** Functions in different workspace packages with the same resolved signature and body—locals are compared by binding order, paths by resolved definition, and generics by position (so renames and different `use` imports still match).
- **Near duplicates (≥ 16 expressions):** Larger bodies that differ only in literal values or operand order of commutative operators (`+`, `*`, `&`, `|`, `^`, `==`, `!=`) on numbers, `bool`, and `char`.

```rust
// crate `math`
pub fn lerp(t: f32, a: f32, b: f32) -> f32 { a + t * (b - a) }

// crate `app` (depends on `math`) — flagged as duplicate of `math::lerp`
pub fn lerp(t: f32, a: f32, b: f32) -> f32 { a + t * (b - a) }
```

## Example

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

## How to fix

- When one copy lives in a dependency of the other packages, delete the duplicates and call the dependency's copy.
- When copies differ only in literal values, parameterize those values on the kept function.
- When neither package depends on the other, move one copy into a shared crate both can depend on.

## Exemptions & limitations

- **Excluded code:** Same-package duplicates, standard library trait impls (`Display::fmt`, `From::from`), macro-generated functions, tests, generated files, and external crates are not compared.
- **Statement order:** Reordered statements are treated as different bodies even when independent.
- **Unannotated locals:** Field accesses compare by field name and method calls by resolved method; inferred types of locals without explicit annotations are not compared.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[duplicate-body]: <reason>` for the whole file):

```rust
// korsai-ignore[duplicate-body]: <reason>
```
