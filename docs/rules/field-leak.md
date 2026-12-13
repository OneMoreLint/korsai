# `field-leak`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

Opt-in: run it with `--profile architecture` or `--profile all`, or enable it in `korsai.toml`.

## What it catches

Struct fields that code outside the owning type mutates or receives mutable
access to, directly or through accessors.

## Example

From a run on the rule's test fixture:

```text
warning[field-leak]: `RunQueue::items` is known outside `RunQueue`: 2 places in 1 module
  --> src/sched/policy.rs:7:11
   |
 7 |     queue.items.push(task);
   |           ^^^^^
   = evidence: src/sched/policy.rs:7:11: `runqueue::sched::policy::admit`
   = evidence: src/sched/policy.rs:12:22: `runqueue::sched::policy::next`
   = evidence: also known outside: head
   = evidence: kept: limit
   = fix: make `RunQueue::items` private and move the code in `runqueue::sched::policy::admit`, `runqueue::sched::policy::next` that uses it into methods of `RunQueue`
   = legit if: `RunQueue` is plain data with no invariant tying `RunQueue::items` to its other fields; then add `// korsai-ignore[field-leak]: <reason>`
```

## Why it matters

When outside code edits a struct's fields, the struct cannot keep its
invariants, and every caller must know its representation. Generated code
reaches for `pub` fields and `&mut` getters because they compile.

## How to fix

Make the field private and give the owning type an operation that does the
work. Consuming builders (`mut self -> Self`) and read-only accessors are fine.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[field-leak]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[field-leak]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(field-leak) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or set `[rules.field-leak] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Opt-in (`architecture` profile).
- CLI argument structs (`clap` derives), scalar enums, `Option<scalar>` fields,
  derived impls and standard adapters (`get_mut`, `into_inner`) are skipped.
- Data-transfer structs whose purpose is to expose fields still get reported;
  suppress them or exclude their path.
