# `blocking-in-async`

**Profile:** slop · **Severity:** error · **Category:** Async safety

On by default.

## What it catches

Blocking standard library calls (`std::fs::*`, `std::thread::sleep`,
`Command::output`/`status`, `TcpStream::connect` and others) that run inside an
`async fn` or `async {}` block, directly or through up to 4 levels of
synchronous calls across crates.

```rust
pub async fn load(path: &Path) -> io::Result<String> {
    std::fs::read_to_string(path) // blocks the executor thread
}
```

## Example

From a run on the rule's test fixture:

```text
error[blocking-in-async]: `prec_async::boxed_direct` runs on the async executor and calls blocking operations directly: `std::fs::read_to_string`
  --> src/main.rs:14:27
   |
14 |     Box::pin(async move { std::fs::read_to_string(&p).map(|s| s.len()).unwrap_or(0) })
   |                           ^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = evidence: `std::fs::read_to_string` holds the executor thread until it returns, so other tasks on it wait
   = fix: in `prec_async::boxed_direct`, use the async versions (`std::fs::read_to_string` → `tokio::fs::read_to_string`) or move the blocking calls into `tokio::task::spawn_blocking`
   = legit if: the calls cannot block for long, such as reading a small local file, or this code runs on a thread set aside for blocking work; then add `// korsai-ignore[blocking-in-async]: <reason>`
```

## Why it matters

A blocking call inside async code stalls every task scheduled on that
executor thread. It passes tests that run one task at a time and shows up as
latency spikes under load. Agents copy synchronous helpers into async code
paths without noticing.

## How to fix

- Use the async equivalent: `tokio::fs`, `tokio::time::sleep`,
  `tokio::process::Command`, `tokio::net`.
- Or move the blocking work off the executor with
  `tokio::task::spawn_blocking` (or `std::thread::spawn` for long-lived work).

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[blocking-in-async]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[blocking-in-async]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(blocking-in-async) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.blocking-in-async] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Offloading through `spawn_blocking`, `Handle::spawn_blocking`,
  `async_std::task::spawn_blocking`, `std::thread::spawn` and `rayon::spawn` is
  recognized; other offloading helpers are not.
- A task spawned with `IoTaskPool::get().spawn(..)` of `bevy_tasks` may block: that pool exists
  for blocking I/O. The receiver must have the type `IoTaskPool`; `ComputeTaskPool` and
  `AsyncComputeTaskPool` are still checked. A blocking `async fn` that such a task awaits is
  still reported on its own.
- `tokio::task::block_in_place` is not recognized as offloading.
- Calls through trait objects, function pointers and closures stored for later
  are not followed, so blocking work behind them is missed.
