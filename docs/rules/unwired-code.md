# `unwired-code`

**Profile:** slop · **Severity:** error · **Category:** Dead & hollow layers

On by default.

## What it catches

Production functions, types and constants that no production code uses:

- items referenced only from tests,
- items kept alive by a bare `#[allow(dead_code)]`,
- unused `pub` items in binaries and `publish = false` crates.

## Example

From a run on the rule's test fixture:

```text
error[unwired-code]: `mixed::reported` is unused in production and suppressed with `#[allow(dead_code)]`
  --> src/main.rs:13:4
   |
13 | fn reported() -> u32 {
   |    ^^^^^^^^
   = evidence: the `#[allow(dead_code)]` gives no `reason`, so it reads as hiding dead code
   = fix: delete `mixed::reported`, or call it from production code and drop the allow
   = legit if: `mixed::reported` is used where korsai cannot see, such as by symbol name, through FFI, or by a build configuration not checked here; then add `#[allow(dead_code, reason = "<reason>")]`
```

## Why it matters

Coding agents build subsystems, test them in isolation and never call them
from `main`. The code compiles, the tests pass, and the feature does not
exist. `#[allow(dead_code)]` silences the compiler's only warning about it.

## How to fix

Wire the item into the production code path, or delete it together with its
tests. When an item is deliberately kept unused (a feature-gated platform
helper, an FFI entry point), say why with `#[allow(dead_code, reason = "..")]`
or a korsai suppression.

`korsai fix` deletes the items that nothing references, not even a test, with their doc comments and attributes (a type with its `impl` blocks), and puts them back when the workspace no longer builds. Items that tests use stay: their tests need a person.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[unwired-code]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[unwired-code]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(unwired-code) — <reason>` still works, with a note naming the new form.

`#[allow(dead_code, reason = "...")]` on the item also keeps it out of the rule, as the finding's `legit if:` line says; a bare `#[allow(dead_code)]` does not.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.unwired-code] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Reachable public API of publishable library crates is exempt: korsai cannot
  see its users.
- Items whose definition korsai cannot locate in a source file (for example,
  code pulled in with `include!` from `OUT_DIR`) are reported without a
  location and cannot be suppressed inline; use `exclude_paths`, `--ignore` or
  a baseline.
- Items used only under a `cfg` that is off in the analyzed configuration look
  unused; run with the matching `--features`/`--target` or suppress them.
