# `time-in-test`

**Profile:** slop · **Severity:** error · **Category:** Tests

On by default.

## What it catches

Tests that sleep on the real clock or measure elapsed wall-clock time without
a paused or fake clock.

```rust
#[tokio::test]
async fn retries() {
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(start.elapsed() < Duration::from_secs(2));
}
```

## Example

From a run on the rule's test fixture:

```text
error[time-in-test]: `clock::waits` uses the real clock: `std::thread::sleep`, `std::time::Instant::now`
  --> tests/waits.rs:6:17
   |
 6 |     let start = Instant::now();
   |                 ^^^^^^^^^^^^^^
   = evidence: `std::time::Instant::now` reads the system clock, so what the test sees depends on how fast it runs
   = evidence: tests/waits.rs:7:5: `std::thread::sleep`
   = evidence: tests/waits.rs:8:5: `std::thread::sleep`
   = fix: in `clock::waits`, wait for the event the test needs (a channel, `tokio::sync::Notify`) instead of sleeping, or pause Tokio's clock with `#[tokio::test(start_paused = true)]`; give the code under test a clock the test controls instead of reading the system clock
   = legit if: the test measures real time on purpose, such as a timeout guard, and its margin is wide enough that a slow machine cannot fail it; then add `// korsai-ignore[time-in-test]: <reason>`
```

## Why it matters

Real-time sleeps make test suites slow and flaky on loaded CI machines.
Generated tests often "wait a bit" instead of synchronizing on the event they
expect.

## How to fix

- Use `#[tokio::test(start_paused = true)]` or `tokio::time::pause()` so
  timers advance instantly.
- Inject a clock into the code under test.
- Wait on the event itself (a channel, a `Notify`, a barrier) instead of
  sleeping.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[time-in-test]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[time-in-test]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(time-in-test) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.time-in-test] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Zero-duration yields, paused Tokio clocks (including test helpers whose only
  callers run on a paused Tokio clock), `#[ignore]` tests and tests gated on an
  early return when a `std::env::var` / `var_os` (or a workspace helper reading
  one) is missing, bounded polling loops (conditional early exit with a deadline
  check, `tokio::time::timeout`, or `for` bound), single `Instant::now()`
  anchors without sleeps or `.elapsed()`, and one-off `SystemTime::now()` nonces
  are allowed.
- When a test with a bare sleep or elapsed-time assertion reaches real I/O
  (sockets, HTTP/DB clients, subprocesses, `tokio::fs`, OS threads) or
  production code that reads a system wall clock (`std::time::Instant::now`,
  `SystemTime::now`, `chrono::*::now`), the finding stays reported because it
  can still flake, and its fix points to event synchronization, a bounded
  polling loop, `tokio::time::timeout`, or an injectable clock instead of
  `start_paused = true`.
- A test that needs real time outside a bounded polling loop (for example, a
  timeout guard or latency check) gets reported; suppress it with the reason.
