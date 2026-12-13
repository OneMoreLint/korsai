# `wide-directory`

**Profile:** architecture · **Severity:** warning · **Category:** Layout

Opt-in: run it with `--profile architecture` or `--profile all`, or enable it in `korsai.toml`.

## What it catches

Directories with more than 15 source files and subdirectories, not counting
pure test or bench files and the directory's own `mod.rs`/`lib.rs`/`main.rs`.

## Example

From a run on the rule's test fixture:

```text
warning[wide-directory]: `src/` is wide: it holds 16 files and directories, more than 15
  --> src/lib.rs:1:1
   |
 1 | pub mod m00;
   | ^^^
   = evidence: 16 files: m00.rs, m01.rs, m02.rs, m03.rs, m04.rs, m05.rs, m06.rs, +9 more
   = fix: group related files in `src/` into submodules, or split it by responsibility
   = legit if: the entries are parallel and independent, such as one file per command or per format; then add `// korsai-ignore-file[wide-directory]: <reason>` at the top of the file that declares them
```

## Why it matters

A flat directory with dozens of files has no visible structure; readers and
agents cannot tell which files belong together.

## How to fix

Group related files into submodules, or split the directory by
responsibility.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[wide-directory]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[wide-directory]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(wide-directory) — <reason>` still works, with a note naming the new form.

The finding sits at the top of the file that declares the directory's modules (`mod.rs`, `lib.rs`, `main.rs` or `<dir>.rs`), so put `// korsai-ignore-file[wide-directory]: <why>` in that file.

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or set `[rules.wide-directory] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Opt-in (`architecture` profile).
- A `crates/` directory of a large workspace can trip this rule; use
  `exclude_paths` or a suppression in the directory's module root.
