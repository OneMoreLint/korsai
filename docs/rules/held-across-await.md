# `held-across-await`

**Profile:** slop · **Severity:** error · **Category:** Async safety

Catches thread-local span guards, synchronous lock guards, `RefCell` borrows, and modeled non-suspendable guards kept alive across `.await` points in production async code. Holding these across a yield corrupts tracing spans on shared executor threads, deadlocks OS locks, or triggers `RefCell` borrow panics—even when the future is not required to be `Send`.

## What it catches

Uses rustc's MIR `CoroutineLayout` to inspect every value that actually survives across a real `.await` suspension point (including `async fn`, `async {}`, `async || {}`, temporary lifetime extension in `if let`/`match`, and owning wrappers such as `Option<G>`, `Result<G, E>`, `Box<G>`, `Vec<G>`, tuples, or custom structs):

- **Tracing span & dispatcher guards** (via `models/tracing.toml`): `tracing::span::Entered`, `tracing::span::EnteredSpan`, `tracing::dispatcher::DefaultGuard`, `tracing_core::dispatcher::DefaultGuard`.
- **Synchronous locks**: `std::sync::{MutexGuard, MappedMutexGuard, RwLockReadGuard, RwLockWriteGuard, MappedRwLockReadGuard, MappedRwLockWriteGuard}`, plus `lock_api` / `parking_lot` guards (via `models/parking-lot.toml`).
- **`RefCell` borrows**: `core::cell::Ref`, `core::cell::RefMut`.
- **Custom guards**: any type listed under `[workspace.metadata.korsai.models.held_across_await]`.

```rust
pub async fn handle(span: tracing::Span) {
    let _entered = span.entered(); // reported: still alive at `.await`
    fetch().await;
}
```

## Example

```text
error[held-across-await]: `tracing::span::EnteredSpan` is held across `.await` in `app::handle`
  --> src/lib.rs:4:9
   |
 4 |     let _entered = span.entered();
   |         ^^^^^^^^
   = evidence: `tracing::span::EnteredSpan` stores the active span in thread-local state; yielding at `.await` leaves it entered while other tasks run on the same thread
   = evidence: src/lib.rs:5:12: held across `.await`
   = fix: in `app::handle`, attach the span to the future with `tracing::Instrument::instrument` (`fut.instrument(span).await`) or `#[tracing::instrument]`, or drop `tracing::span::EnteredSpan` before `.await`
   = legit if: this future drives a dedicated single-task executor with no concurrent tasks sharing thread-local tracing state; then add `// korsai-ignore[held-across-await]: <reason>`
```

## How to fix

- **Tracing spans:** attach the span with `fut.instrument(span).await` (`tracing::Instrument`) or `#[tracing::instrument]`, or wrap synchronous work in `span.in_scope(|| ..)` / a `{ ... }` block before `.await`.
- **Sync locks:** limit the lock to a `{ ... }` block (or call `drop(guard)`) and extract/clone what you need before `.await`, or switch to an async lock (`tokio::sync::Mutex` / `RwLock`) if it must remain locked across `.await`.
- **`RefCell` borrows & custom guards:** scope the borrow or guard inside a synchronous block that ends before `.await`.

## Exemptions & limitations

- **Dropped before `.await`:** Guards dropped via `{ ... }`, `drop(guard)`, `let _ = expr;`, or temporary drops before `.await` are not saved in the coroutine state and are never reported.
- **Scope:** Production code only; tests, dev-only packages, and generated files are skipped.
- **Crate Models:** Extend with custom non-suspendable guard types via `[workspace.metadata.korsai.models.held_across_await] types = ["my_crate::ThreadGuard"]`.
- **Limitations:** Borrows (`&Guard`) are not flagged separately (the owning guard in the caller is flagged); type recursion stops at depth 8 and does not trace through `dyn Trait` or raw pointers.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[held-across-await]: <reason>` for the whole file):

```rust
// korsai-ignore[held-across-await]: <reason>
```
