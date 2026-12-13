# `bool-literal-argument`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

On by default; `--profile slop` leaves it out.

## What it catches

A `bool` parameter of a workspace function that production calls fill with a
value written in the code: `true` or `false`, an immutable local bound to one,
or a constant of the calling crate set to one.

```rust
pub fn render(scene: &Scene, fast: bool) -> u8 {
    ..
}

pub fn frame(scene: &Scene) -> u8 {
    render(scene, true)
}
```

The calls can come from any crate of the workspace. Method calls
(`scene.draw(false)`) and path calls (`Scene::draw(scene, true)`) both count.
A binding does not hide the value: `let fast = true; render(scene, fast)` and
`const FAST: bool = true; render(scene, FAST)` are reported too.

These are not reported:

- a function whose name contains the parameter name, such as
  `set_visible(visible: bool)`;
- a value that comes from data: a parameter, a field, a `let mut` local, a
  comparison or `cfg!(..)`;
- a parameter of a generic type that a call fills with a `bool`;
- calls in test code, and calls written by another package's macro.

One finding covers one parameter. It points at the function and lists the
calls as evidence.

## Example

From a run on the rule's test fixture:

```text
warning[bool-literal-argument]: calls of `fx::scene::Scene::draw` pass `false`, `true` for the `bool` parameter `wireframe`, which the call does not name
  --> src/scene.rs:4:12
   |
 4 |     pub fn draw(&self, wireframe: bool) -> u8 {
   |            ^^^^
   = evidence: src/scene.rs:14:27: passes `false`
   = evidence: src/scene.rs:14:47: passes `true`
   = fix: replace `wireframe: bool` of `fx::scene::Scene::draw` with an enum whose variants name both cases, or split `fx::scene::Scene::draw` into two functions named after them
   = legit if: the code around every call already says what `wireframe` means; then add `// korsai-ignore[bool-literal-argument]: <reason>`
```

## Why it matters

`render(scene, true)` does not say what `true` means. A reader must open the
signature to learn it, and two `bool` parameters can be swapped without an
error. An enum names the case at every call, and the compiler checks it.

## How to fix

Replace the parameter with an enum whose variants name both cases, such as
`enum Quality { Fast, Exact }`. When the two cases do different work, split
the function into two functions named after them.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[bool-literal-argument]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[bool-literal-argument]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(bool-literal-argument) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.bool-literal-argument] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- A constant of another crate is not followed: korsai reads only the bodies
  of the crate that makes the call. `render(scene, other_crate::FAST)` is
  not reported.
- A constant whose value is not a literal (`const FAST: bool = !SLOW;`) is
  data here and is not reported.
- A call through a closure or a function pointer is not seen.
- A trait method is reported at its declaration in the trait, whatever
  implementation the call reaches.
- A literal inside a local macro's expansion is reported only when the call
  is written in the same macro.
