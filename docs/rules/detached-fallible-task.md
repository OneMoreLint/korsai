# `detached-fallible-task`

**Profile:** slop · **Severity:** error · **Category:** Async safety

On by default.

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
- discarded by `let _ = tokio::spawn(..);` or a `_` in a tuple pattern;
- passed to `drop(..)`;
- detached with `.detach()`;
- bound to a local, whatever its name, that no use keeps: `let handle = tokio::spawn(..);`
  never used, shadowed before use, later passed to `drop`, moved to another local that is
  dropped, or bound by a tuple pattern (`let (a, _) = (spawn(..), spawn(..));`);
- pushed into a local `Vec` (`tasks.push(tokio::spawn(..))`) or collected into one
  (`(0..n).map(|i| tokio::spawn(..)).collect()`) that no use keeps.

A use keeps the handle when it awaits, joins or aborts it, returns it, passes it to a function
or method other than `drop` (`join_all(tasks)`, `for task in tasks`, `tx.send(handle)`),
stores it in a struct, field or static, or borrows it (`&mut handle` in `select!`). Uses
that only look at it do not keep it: `handle.is_finished()` on a `JoinHandle`, and `push`,
`len`, `is_empty`, `capacity` and `reserve` on the `Vec`; the finding names them
(`pushed into `tasks`, which is only used by `.push()` and `.len()``).

An `Option` output counts as a failure only when the task body gives up with `?` on an
`Option`; the note points at that `?`.

## Example

From a run on the rule's test fixture:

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

Not reported: handles that are stored, returned, pushed into a collection that is not a
local `Vec` (or into a local `Vec` that is then passed on or iterated), passed to a function,
borrowed, awaited, joined or aborted; tasks whose output is `()`, `Result<_, Infallible>`,
`!` or an error that only means "the other side is gone" (a channel's `SendError`); tasks
spawned in tests, benches and examples; `tokio::task::JoinSet::spawn` (the set is joined).

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[detached-fallible-task]: the server task lives as long as the process
tokio::spawn(server.run());
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[detached-fallible-task]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(detached-fallible-task) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.detached-fallible-task] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Uses are not ordered: a handle that one path awaits and another drops counts as kept.
- A handle stored in a struct that is never read (`Holder { task: spawn(..) }` and the
  holder dropped) counts as kept, like any store; so does a handle passed to any function or
  method other than `drop`, even one that only inspects it, and a local `Vec` read through
  any method other than `push`, `len`, `is_empty`, `capacity` and `reserve`.
- Collections other than a local `Vec` (a `HashMap`, a `VecDeque`) count as kept.
- Scoped threads (`std::thread::scope`) and executors other than the ones listed are not
  checked.
- An `Option` output is judged only for an inline closure or `async` block; a task that
  runs a function returning `Option` is not reported.
- A `Result` the task always returns as `Ok` is still reported; suppress it with a reason
  or make the output `()`.
