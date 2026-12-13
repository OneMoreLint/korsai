# `test-only-api`

**Profile:** slop · **Severity:** error · **Category:** Tests

On by default.

## What it catches

Library items that exist only for tests, in two forms.

An item that is not private and that a feature gates, when only
`[dev-dependencies]` entries switch that feature on. No production build
compiles the item, so it is test support inside the production crate.

```toml
# crate `app`
[dependencies]
core-lib = { path = "../core" }

[dev-dependencies]
core-lib = { path = "../core", features = ["test-support"] }
```

```rust
// crate `core-lib`
impl Engine {
    #[cfg(feature = "test-support")]
    pub fn replace_state(&mut self, state: State) {
        self.state = state;
    }
}
```

A `#[cfg(test)]` item that the crate exports, when code outside its module
uses it. The item is a test fixture of other modules that lives beside
production code. An item that is not reachable from outside the crate (`pub`
in a private module, `pub(crate)`, a `pub(crate)` method or field of a type of
the crate) is white-box access for the unit tests of the crate and is not
reported.

```rust
// core/src/model.rs
#[cfg(test)]
pub fn sample() -> State {
    State { level: 7 }
}

// core/src/engine.rs
#[cfg(test)]
mod tests {
    #[test]
    fn keeps_the_level() {
        let state = crate::model::sample();
        assert_eq!(state.level, 7);
    }
}
```

A package that only `[dev-dependencies]` entries name is test support by
declaration, and its items are not reported. A feature that a production
dependency edge also switches on is not dev-only.

## Example

From a run on the rule's test fixture:

```text
error[test-only-api]: `core_lib::engine::Engine::replace_state` exists only for tests: its feature `test-support` is switched on only by dev-dependencies
  --> core/src/engine.rs:19:12
   |
19 |     pub fn replace_state(&mut self, state: State) {
   |            ^^^^^^^^^^^^^
   = evidence: `Engine::replace_state` compiles only with the feature `test-support` of `core_lib`
   = evidence: only `[dev-dependencies]` entries switch `test-support` on; no production build has it
   = fix: test through the production API of `core_lib` and delete `Engine::replace_state`, or move it into a crate that only `[dev-dependencies]` name
```

## Why it matters

Test support in a production crate widens its API for one caller: the tests.
A setter such as `replace_state` lets a test put the type into a state that
production code cannot reach, so the test checks a case that does not occur.
The feature also doubles the build configurations of the crate.

## How to fix

Test through the production API. When the tests need shared builders or
fixtures, put them in a crate that only `[dev-dependencies]` name, or in one
`#[cfg(test)]` module of the crate that the tests import.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[test-only-api]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[test-only-api]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(test-only-api) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.test-only-api] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- An item without a gate that only tests use is reported by `unwired-code`,
  not by this rule. `#[doc(hidden)]` changes neither rule.
- The feature graph is the union over the workspace: a feature that any
  production edge switches on is not dev-only for any build.
- A feature that only an optional dependency asks for counts as switched on.
