# `detached-fallible-task`

**Profile:** slop · **Severity:** error · **Category:** Async safety

Catches spawned tasks and threads whose `Result` (or `?`-returning `Option`) error is silently lost because nobody keeps the handle. The task stops, nothing logs or retries, and the program continues as if the work succeeded.

## What it catches

- Resolved spawners returning `JoinHandle<T>` (`spawn`, `spawn_local`, `spawn_blocking` from `std`, `tokio`, `async_std`, including `Handle::spawn`, `LocalSet::spawn_local`, `thread::Builder::spawn`) and `async_task::Task::detach` (`smol::spawn(..).detach()`), judged by the compiler's `JoinHandle<T>` output type rather than closure syntax.
- Lost handles: dropped at statement end (including through `?`, `.unwrap()`, `.expect(..)`, block tails, `if`/`match` arms), discarded with `let _ = ..` or tuple `_`, passed to `drop(..)`, `.detach()`ed, bound to an unused/shadowed/dropped local, or pushed/collected into a local `Vec` that is never kept.
- Read-only inspection does not count as keeping: `handle.is_finished()` on a `JoinHandle`, or only `push`, `len`, `is_empty`, `capacity`, and `reserve` on a local `Vec`.
- `Option` outputs count only when an inline closure or `async` block exits via `?` on an `Option` (the diagnostic points to that `?`).

```rust
pub async fn start(worker: Worker) {
    tokio::spawn(worker.run()); // `run` returns `anyhow::Result<()>`: its error is dropped
}
```

## Example

```text
error[detached-fallible-task]: `tokio::spawn` in `task_detached::statement_spawn` detaches a task returning `Result<(), SyncError>`: its handle is dropped at the end of its statement, so the error is never seen
  --> src/main.rs:43:5
   |
43 |     tokio::spawn(async move {
   |     ^^^^^^^^^^^^^^^^^^^^^^^^^
   = evidence: the task returns `Result<(), SyncError>`, and its handle is dropped at the end of its statement
   = fix: keep the handle from `tokio::spawn` and `.await` it (a `JoinSet` holds many), or handle the error inside the task so it returns `()`
   = legit if: the task never returns an `Err` in practice, for example a loop that runs until the process exits, so its `Result<(), SyncError>` holds nothing to see; then add `// korsai-ignore[detached-fallible-task]: <reason>`
```

## How to fix

- Keep the handle and `.await` it (or `.join()` a thread), and handle the `Result`; for many tasks, collect into a `tokio::task::JoinSet` and drain it.
- Handle the error inside the task so its output is `()`: `tokio::spawn(async move { if let Err(e) = worker.run().await { error!(?e, "worker failed") } })`.

## Exemptions & limitations

- **Kept handles:** Handles awaited, joined, aborted, returned, stored in a struct/field/static, borrowed (`&mut handle` in `select!`), passed to any function/method other than `drop`, or placed in a non-`Vec` collection (`HashMap`, `VecDeque`) or a local `Vec` that is iterated or passed on.
- **Benign outputs & targets:** Tasks returning `()`, `Result<_, Infallible>`, `!`, or a channel `SendError`; `tokio::task::JoinSet::spawn`; tasks in tests, benches, and examples.
- **Limitations:** Flow-insensitive (awaited on one path and dropped on another counts as kept); handles stored in a dropped struct or passed to any non-`drop` method (or a `Vec` read via unlisted methods) count as kept; `std::thread::scope` and unlisted executors are not checked; `Option` outputs from named functions are not reported; `Result` tasks that always return `Ok` are still reported (return `()` or suppress).

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[detached-fallible-task]: <reason>` for the whole file):

```rust
// korsai-ignore[detached-fallible-task]: <reason>
```
