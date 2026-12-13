# `fake-implementation`

**Profile:** slop · **Severity:** error · **Category:** Dead & hollow layers

On by default.

## What it catches

A function production code can reach whose whole body is a constant "success" value while
it ignores its parameters, and whose comment says it is a placeholder: an implementation
that only looks done.

```rust
pub fn charge(&self, amount_cents: u64, card: &Card) -> Result<Receipt, PayError> {
    // In a real implementation, this would call the payment provider.
    Ok(Receipt::default())
}
```

The body, after ignoring comments, `let _ = param;`, `_ = param;` and printing or logging
statements (`println!`, `eprintln!`, `dbg!`, any `log` or `tracing` macro, spans included), must be one of
`Ok(())`, or one of these, bare or in `Ok(..)`: `Default::default()` (also `T::default()`),
`Vec::new()`, `vec![]`, `String::new()`, `HashMap::new()`, `BTreeMap::new()`,
`HashSet::new()`, `BTreeSet::new()`, `Some(T::default())`, `None`, `true`, `false`, `0`,
`0.0`, `json!({})` or `serde_json::Value::Null`; or a bare `""`. Printing and logging
statements are recognized by the macro that expanded them, however the call names it
(`info!`, `tracing::info!`, `log::warn!`, `info_span!`), and everything they expand to is ignored.

The function must take at least one parameter besides `self`, and a comment in the function
or right above it (doc comments included) must call it a placeholder in whole words (case
ignored): "in a real ...", "would normally", "not (yet) implemented", "placeholder(s)",
"simulated", "simulate the/a/an", "for now", "stub(s)", "stubbed", "mock(ed)", "dummy",
"fake(d)"; "in production" together with "would", "should", "will" or "needs" ("in
production this would call the API"); or `TODO` / `FIXME` in capitals, or in any case
followed by `:` (`todo: batch lookup`). The finding lists the ignored parameters and the
constant, and quotes the comment.

Words match whole: "simulation", "mockup", "stubborn" or the lowercase word "todo" in
"the executor's todo list" do not count, and "in production" alone describes how the
deployed system behaves ("in production the proxy always answers"), not a stand-in body.

Why the comment is required: a constant body that ignores its parameters is often the
right answer in idiomatic code (a vtable slot such as `bytes`' `static_is_unique`, a
protocol method such as `impl FromArgMatches for ()`, a platform fallback). On the gold
crates and 21 more crates.io libraries every such finding without a placeholder comment
was a false positive; the comment is what separates an unfinished body from a deliberate
one.

Reachability is the one `unwired-code` uses: functions production cannot reach are left to
that rule.

## Example

From a run on the rule's test fixture:

```text
error[fake-implementation]: `stub_fake::send_email` ignores `to`, `subject`, `body` and always returns `Ok(())`
  --> src/main.rs:55:8
   |
55 | pub fn send_email(to: &str, subject: &str, body: &str) -> Result<(), AppError> {
   |        ^^^^^^^^^^
   = evidence: its comment calls it a placeholder: "In a real implementation, this would talk to the SMTP relay."
   = fix: implement `stub_fake::send_email` so that it uses `to`, `subject` and `body`; until then, make the placeholder fail loudly with `todo!()` or an error
   = legit if: returning `Ok(())` is the intended behavior, such as a deliberate no-op; then reword the comment to say so instead of calling it a placeholder
```

## Why it matters

Coding agents asked to implement a feature they cannot finish often write the signature,
a comment about what "a real implementation" would do, and return `Ok(())`. The code
compiles, the callers' happy path works, and every test that mocks around it passes, but
the feature does not exist. Unlike `todo!()` (which clippy reports and which fails loudly
at run time), the placeholder is silent.

## How to fix

- Implement the function.
- If it cannot be implemented yet, make it fail loudly: `todo!()`, `unimplemented!()`, or
  an error the caller handles.
- If doing nothing is right, drop the placeholder wording from the comment and say why
  (`// no-op: writes are unbuffered`), or name the type for what it is (`NoopNotifier`).

## What it does not report

- `todo!()` / `unimplemented!()` bodies (clippy's `todo` and `unimplemented` lints).
- Trait default methods, and trait impl methods whose trait method has a default body (the
  trait designer made doing nothing an option).
- Trait impls for `()`, `!`, primitives and other types that are not a struct, enum or
  union (`impl FromArgMatches for ()`).
- Constant bodies without a placeholder comment.
- Deliberate no-ops and test doubles: the function, its `impl` self type or the trait it
  implements is named with `noop`/`no_op`, `nop`, `null`, `dummy`, `mock`, `fake`, `stub`,
  `disabled` or `void` as a word (`NoopSink`, `MockStore`, `null_writer`); there "mock" or
  "stub" in a comment describes the type, not an unfinished body.
- Platform variants and switched-off fallbacks: the function, its `impl` or a module above it
  is compiled under a `cfg` that names a target (`unix`, `windows`, `target_os`,
  `target_arch`, `target_family`, `target_env`, in any position:
  `#[cfg(not(unix))] fn set_mode(_mode: u32) -> io::Result<()> { Ok(()) }`) or under a
  `not(..)` other than `not(test)` (`#[cfg(not(feature = "metrics"))]`), whose counterpart
  under the opposite `cfg` does the work. A plain feature gate (`#[cfg(feature = "live")]`)
  compiles the one implementation there is, so a placeholder under it is reported.
- `#[cfg(test)]` code, test, bench and example targets, and functions generated by macros.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[fake-implementation]: the sandbox backend accepts everything by design
fn authorize(&self, _request: &Request) -> bool {
    // Simulated approval: the sandbox has no policy engine.
    true
}
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[fake-implementation]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(fake-implementation) — <reason>` still works, with a note naming the new form.

A comment that no longer calls the body a placeholder also keeps the rule quiet, which is the better fix for a deliberate no-op.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.fake-implementation] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Only constant bodies are judged: a placeholder that builds a fake value
  (`Ok(User { id, name: "test".into() })`) or sleeps to "simulate" work is not reported.
- A body that does nothing (`fn send(&self, msg: &str) {}`) is not reported.
- A placeholder without a comment saying so (`Ok(String::new())` and nothing else) is not
  reported; agents almost always leave the comment, but not always.
- `#[async_trait]` methods are not judged: the macro rewrites the body into
  `Box::pin(async move { .. })`.
- A comment that uses a marker word for another reason ("for now" in a deliberate design
  note) still counts; suppress such a finding with a reason.
- A placeholder under a positive target `cfg` (`#[cfg(unix)] fn set_mode(..) { // TODO`) is
  not reported: the counterpart under the opposite `cfg` is compiled out before the rule sees
  it, so a lone `unix` variant cannot be told from one half of a `unix`/`windows` pair.
- Parameters that are only logged (`tracing::info!("would send {msg}")`) count as ignored.
