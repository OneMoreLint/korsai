# `tangle`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

Opt-in: run it with `--profile architecture` or `--profile all`, or enable it in `korsai.toml`.

## What it catches

Strongly connected groups of types and functions that span several modules or
are too large to hold in mind (more than 7 members).

## Example

From a run on the rule's test fixture:

```text
warning[tangle]: 2 things know each other in a circle, across 2 modules
  --> src/kernel/tasks.rs:19:16
   |
19 |         timers.arm(id, 10);
   |                ^^^
   = evidence: members: boot::kernel::tasks::Tasks, boot::kernel::timers::Timers
   = evidence: written in: boot::kernel::tasks, boot::kernel::timers
   = evidence: src/kernel/tasks.rs:19:16: `boot::kernel::tasks::Tasks` knows `boot::kernel::timers::Timers` by 1 item: Timers::arm
   = evidence: src/kernel/timers.rs:19:23: `boot::kernel::timers::Timers` knows `boot::kernel::tasks::Tasks` by 1 item: Tasks::wake
   = evidence: circle: boot::kernel::tasks::Tasks -> boot::kernel::timers::Timers, boot::kernel::timers::Timers -> boot::kernel::tasks::Tasks
   = fix: cut the circle where it is thinnest: `boot::kernel::tasks::Tasks` knows `boot::kernel::timers::Timers` only through `Timers::arm`, so move that, or invert the dependency behind a trait or a callback
   = legit if: the circle is one concept, such as a recursive data structure and the functions that walk it; then add `// korsai-ignore[tangle]: <reason>`
```

## Why it matters

A tangle is a cycle at the item level: changing any member risks every
other. Agents patch features in place, adding back-references until a group of
types can only change together.

## How to fix

Pull the shared core into its own module, split responsibilities so
dependencies point one way, or invert a dependency behind a trait or callback.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[tangle]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[tangle]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(tangle) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or set `[rules.tangle] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Opt-in (`architecture` profile): large, carefully designed libraries contain
  big strongly connected groups on purpose; on `jiff` korsai found a 139-item
  tangle across 41 modules.
- Split inherent `impl` blocks, single-module mutual recursion and constant
  tables are skipped.
