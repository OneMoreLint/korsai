# `blocking-in-async`

Profile: `slop` (on by default) · Severity: error.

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

## How to suppress

Put a comment with a reason on the reported line or on the line above it (the
reason is required; without one the suppression is ignored and the finding
says so):

```rust
// korsai: allow(blocking-in-async) — <why this is fine here>
```

`--` or `:` also work as the separator. For a whole file, put an inner doc
comment in the file's header:

```rust
//! korsai: allow(blocking-in-async) — <why this is fine in this file>
```

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or
set `[rules.blocking-in-async] enabled = false`. To adopt korsai on existing code, record
current findings with `korsai check --write-baseline korsai-baseline.json` and
run with `--baseline korsai-baseline.json`.

## Known limitations

- Offloading through `spawn_blocking`, `Handle::spawn_blocking`,
  `async_std::task::spawn_blocking`, `std::thread::spawn` and `rayon::spawn` is
  recognized; other offloading helpers are not.
- `tokio::task::block_in_place` is not recognized as offloading.
- Calls through trait objects, function pointers and closures stored for later
  are not followed, so blocking work behind them is missed.
