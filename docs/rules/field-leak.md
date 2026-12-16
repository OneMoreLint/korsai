# `field-leak`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

Flags struct fields that code outside the owning type mutates or receives mutable access to. Letting callers edit fields directly breaks encapsulation, prevents the struct from enforcing invariants, and couples callers to its internal layout.

## What it catches

- Struct fields mutated from outside the owning type—either directly on `pub` fields or through `&mut` accessors.
- Reports external access sites alongside other leaked and encapsulated fields on the same struct.

## Example

```text
warning[field-leak]: `RunQueue::items` is known outside `RunQueue`: 2 places in 1 module
  --> src/sched/policy.rs:7:11
   |
 7 |     queue.items.push(task);
   |           ^^^^^
   = evidence: used here by `runqueue::sched::policy::admit`
   = evidence: src/sched/policy.rs:12:22: used by `runqueue::sched::policy::next`
   = evidence: also known outside: head
   = evidence: kept: limit
   = fix: make `RunQueue::items` private and move the code in `runqueue::sched::policy::admit`, `runqueue::sched::policy::next` that uses it into methods of `RunQueue`
   = legit if: `RunQueue` is plain data with no invariant tying `RunQueue::items` to its other fields; then add `// korsai-ignore[field-leak]: <reason>`
```

## How to fix

- Make the field private and move the mutation logic into a method on the owning type.
- Use consuming builders (`mut self -> Self`) or read-only accessors when callers need controlled construction or inspection.

## Exemptions & limitations

- **Skipped automatically:** CLI argument structs (`clap` derives), scalar enums, `Option<scalar>` fields, derived impls, and standard adapters (`get_mut`, `into_inner`).
- **Plain DTOs:** Data-transfer structs meant to expose public fields are still reported; suppress them inline or exclude their path.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[field-leak]: <reason>` for the whole file):

```rust
// korsai-ignore[field-leak]: <reason>
```
