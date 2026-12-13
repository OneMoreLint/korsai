# `time-in-test`

Profile: `slop` (on by default) · Severity: error.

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

## How to suppress

Put a comment with a reason on the reported line or on the line above it (the
reason is required; without one the suppression is ignored and the finding
says so):

```rust
// korsai: allow(time-in-test) — <why this is fine here>
```

`--` or `:` also work as the separator. For a whole file, put an inner doc
comment in the file's header:

```rust
//! korsai: allow(time-in-test) — <why this is fine in this file>
```

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or
set `[rules.time-in-test] enabled = false`. To adopt korsai on existing code, record
current findings with `korsai check --write-baseline korsai-baseline.json` and
run with `--baseline korsai-baseline.json`.

## Known limitations

- Zero-duration yields, paused Tokio clocks, single `Instant::now()` anchors
  without sleeps or `.elapsed()`, and one-off `SystemTime::now()` nonces are
  allowed.
- A test that needs real time (for example, a timeout against a real server)
  gets reported; suppress it with the reason.
