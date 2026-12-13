# `wide-directory`

Profile: `architecture` (opt-in) · Severity: error. Run it with `--profile architecture` or `--profile all`, or enable it in `korsai.toml`.

## What it catches

Directories with more than 15 source files and subdirectories, not counting
pure test or bench files and the directory's own `mod.rs`/`lib.rs`/`main.rs`.

## Why it matters

A flat directory with dozens of files has no visible structure; readers and
agents cannot tell which files belong together.

## How to fix

Group related files into submodules, or split the directory by
responsibility.

## How to suppress

Put a comment with a reason on the reported line or on the line above it (the
reason is required; without one the suppression is ignored and the finding
says so):

```rust
// korsai: allow(wide-directory) — <why this is fine here>
```

`--` or `:` also work as the separator. For a whole file, put an inner doc
comment in the file's header:

```rust
//! korsai: allow(wide-directory) — <why this is fine in this file>
```

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or
set `[rules.wide-directory] enabled = false`. To adopt korsai on existing code, record
current findings with `korsai check --write-baseline korsai-baseline.json` and
run with `--baseline korsai-baseline.json`.

## Known limitations

- Opt-in (`architecture` profile).
- A `crates/` directory of a large workspace can trip this rule; use
  `exclude_paths` or a suppression in the directory's module root.
