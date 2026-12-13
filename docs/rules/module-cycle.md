# `module-cycle`

Profile: `architecture` (opt-in) · Severity: error. Run it with `--profile architecture` or `--profile all`, or enable it in `korsai.toml`.

## What it catches

Sibling modules of one package that depend on each other in a circle
through behavior or values (calls, constants, constructors). Pure type
mentions in signatures do not count.

## Why it matters

A cycle means neither module can be understood, tested or moved on its own.
When agents add features by reaching into whatever module has the needed item,
cycles accumulate silently.

## How to fix

Move the items both modules need into a lower module, merge the modules, or
invert one dependency (pass a value or callback in instead of reaching out).

## How to suppress

Put a comment with a reason on the reported line or on the line above it (the
reason is required; without one the suppression is ignored and the finding
says so):

```rust
// korsai: allow(module-cycle) — <why this is fine here>
```

`--` or `:` also work as the separator. For a whole file, put an inner doc
comment in the file's header:

```rust
//! korsai: allow(module-cycle) — <why this is fine in this file>
```

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or
set `[rules.module-cycle] enabled = false`. To adopt korsai on existing code, record
current findings with `korsai check --write-baseline korsai-baseline.json` and
run with `--baseline korsai-baseline.json`.

## Known limitations

- Opt-in (`architecture` profile): well-designed crates have intentional
  cycles, for example `serde_json`'s `Value` with `Map` and its `de`/`ser`
  modules, or `jiff`'s civil date and time types.
- Cycles caused only by items compiled under a disabled `cfg` are not seen.
