# `tangle`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

Flags strongly connected cycles of tightly coupled types and functions. Item-level cycles mean changing any member risks breaking the rest, locking a group of types so they can only evolve together.

## What it catches

- Strongly connected groups of types and functions that either span multiple modules or exceed 7 members.
- Reports the cycle members, modules involved, and the thinnest edge to break.

## Example

```text
warning[tangle]: 2 things know each other in a circle, across 2 modules
  --> src/kernel/tasks.rs:19:16
   |
19 |         timers.arm(id, 10);
   |                ^^^
   = evidence: members: boot::kernel::tasks::Tasks, boot::kernel::timers::Timers
   = evidence: written in: boot::kernel::tasks, boot::kernel::timers
   = evidence: `boot::kernel::tasks::Tasks` knows `boot::kernel::timers::Timers` by 1 item: Timers::arm
   = evidence: src/kernel/timers.rs:19:23: `boot::kernel::timers::Timers` knows `boot::kernel::tasks::Tasks` by 1 item: Tasks::wake
   = evidence: circle: boot::kernel::tasks::Tasks -> boot::kernel::timers::Timers, boot::kernel::timers::Timers -> boot::kernel::tasks::Tasks
   = fix: cut the circle where it is thinnest: `boot::kernel::tasks::Tasks` knows `boot::kernel::timers::Timers` only through `Timers::arm`, so move that, or invert the dependency behind a trait or a callback
   = legit if: the circle is one concept, such as a recursive data structure and the functions that walk it; then add `// korsai-ignore[tangle]: <reason>`
```

## How to fix

- Extract the shared core into its own module.
- Split responsibilities so dependencies flow in one direction.
- Invert one dependency behind a trait or callback.

## Exemptions & limitations

- **Skipped structures:** Split inherent `impl` blocks, single-module mutual recursion, constant tables, and module-private free helper functions in a single-module tangle (excluded from the 7-member threshold, and deprioritized behind cross-module and type-level ties when choosing the reported cycle and thinnest edge) are skipped.
- **Intentional tangles:** Emitted as a warning because large libraries can have deliberate strongly connected groups (for example, `jiff` has a 139-item tangle across 41 modules).

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[tangle]: <reason>` for the whole file):

```rust
// korsai-ignore[tangle]: <reason>
```
