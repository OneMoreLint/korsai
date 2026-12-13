# `field-leak`

Profile: `architecture` (opt-in) · Severity: error. Run it with `--profile architecture` or `--profile all`, or enable it in `korsai.toml`.

## What it catches

Struct fields that code outside the owning type mutates or receives mutable
access to, directly or through accessors.

## Why it matters

When outside code edits a struct's fields, the struct cannot keep its
invariants, and every caller must know its representation. Generated code
reaches for `pub` fields and `&mut` getters because they compile.

## How to fix

Make the field private and give the owning type an operation that does the
work. Consuming builders (`mut self -> Self`) and read-only accessors are fine.

## How to suppress

Put a comment with a reason on the reported line or on the line above it (the
reason is required; without one the suppression is ignored and the finding
says so):

```rust
// korsai: allow(field-leak) — <why this is fine here>
```

`--` or `:` also work as the separator. For a whole file, put an inner doc
comment in the file's header:

```rust
//! korsai: allow(field-leak) — <why this is fine in this file>
```

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or
set `[rules.field-leak] enabled = false`. To adopt korsai on existing code, record
current findings with `korsai check --write-baseline korsai-baseline.json` and
run with `--baseline korsai-baseline.json`.

## Known limitations

- Opt-in (`architecture` profile).
- CLI argument structs (`clap` derives), scalar enums, `Option<scalar>` fields,
  derived impls and standard adapters (`get_mut`, `into_inner`) are skipped.
- Data-transfer structs whose purpose is to expose fields still get reported;
  suppress them or exclude their path.
