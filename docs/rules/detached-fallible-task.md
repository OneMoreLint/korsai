# `detached-fallible-task`

Profile: `slop` (on by default) · Severity: error.

## What it catches

A spawned task or thread that returns a `Result` while nobody keeps its handle, so the
error it returns has nowhere to go:

```rust
pub async fn start(worker: Worker) {
    tokio::spawn(worker.run()); // `run` returns `anyhow::Result<()>`: its error is dropped
}
```

The spawner is identified by its resolved definition, not by its name: `spawn`,
`spawn_local` and `spawn_blocking` from `std`, `tokio` and `async_std` that return a
`JoinHandle` (`tokio::spawn`, `tokio::task::spawn_blocking`, `tokio::runtime::Handle::spawn`,
`tokio::task::LocalSet::spawn_local`, `std::thread::spawn`, `std::thread::Builder::spawn`,
`async_std::task::spawn`, ...), and `async_task::Task::detach` (`smol::spawn(..).detach()`).
The task's output type comes from the compiler (`JoinHandle<T>`), not from the closure's
source, so `tokio::spawn(worker.run())` is judged by what `run` returns.

The handle is lost when it is:

- dropped at the end of a statement: `tokio::spawn(..);`, also through `?`, `.unwrap()`,
  `.expect(..)` (`thread::Builder::new().spawn(..)?;`), block tails, `if` and `match` arms;
- discarded by `let _ = tokio::spawn(..);`;
- bound to `_handle` that is never used;
- passed to `drop(..)`;
- detached with `.detach()`.

An `Option` output counts as a failure only when the task body gives up with `?` on an
`Option`; the note points at that `?`.

## Why it matters

A detached task's error is silently thrown away: the task stops, nothing is logged,
nothing retries, and the program carries on as if the work had been done. Coding agents
write `tokio::spawn(async move { ...?; Ok::<_, anyhow::Error>(()) })` because `?` needs a
`Result` to return into, and then drop the handle because the compiler does not object.

## How to fix

- Keep the handle and `.await` it (or `.join()` a thread), and handle the `Result` it
  yields. Many tasks: put them in a `tokio::task::JoinSet` and drain it.
- Or handle the error inside the task so its output is `()`:
  `tokio::spawn(async move { if let Err(e) = worker.run().await { error!(?e, "worker failed") } })`.
  A `()` task is not reported.

Not reported: handles that are stored, returned, pushed into a collection, passed to a
function, awaited, joined or aborted; tasks whose output is `()`, `Result<_, Infallible>`,
`!` or an error that only means "the other side is gone" (a channel's `SendError`); tasks
spawned in tests, benches and examples; `tokio::task::JoinSet::spawn` (the set is joined).

## How to suppress

Put a comment with a reason on the reported line or on the line above it:

```rust
// korsai: allow(detached-fallible-task) — the server task lives as long as the process
tokio::spawn(server.run());
```

For a whole file, put `//! korsai: allow(detached-fallible-task) — <reason>` in the file's
header. To turn the rule off, add it to `ignore` in `korsai.toml` or set
`[rules.detached-fallible-task] enabled = false`.

## Known limitations

- A handle kept in a variable and dropped later without being awaited (`let h = spawn(..);`
  and `h` never awaited, but used for something else) is not reported.
- Scoped threads (`std::thread::scope`) and executors other than the ones listed are not
  checked.
- An `Option` output is judged only for an inline closure or `async` block; a task that
  runs a function returning `Option` is not reported.
- A `Result` the task always returns as `Ok` is still reported; suppress it with a reason
  or make the output `()`.
