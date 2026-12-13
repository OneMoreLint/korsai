# `module-cycle`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

On by default; `--profile slop` leaves it out.

## What it catches

Sibling modules of one package that depend on each other in a circle
through behavior or values (calls, constants, constructors). Pure type
mentions in signatures do not count.

## Example

From a run on the rule's test fixture:

```text
warning[module-cycle]: 2 modules in `net` use each other in a circle
  --> src/kinds.rs:10:21
   |
10 |         (backlog <= BACKLOG_MOST).then_some(Stream {
   |                     ^^^^^^^^^^^^
   = evidence: members: kinds, socket
   = evidence: `kinds` uses `socket` by 1 item: BACKLOG_MOST
   = evidence: src/socket.rs:6:5: `socket` uses `kinds` by 1 item: Stream::new
   = evidence: circle: kinds -> socket, socket -> kinds
   = fix: cut the circle where it is thinnest: `kinds` uses `socket` only through `BACKLOG_MOST`, so move that into a module both can use, or merge the modules
   = legit if: the modules are one unit split into files for size, and neither is used on its own; then add `// korsai-ignore[module-cycle]: <reason>`
```

## Why it matters

A cycle means neither module can be understood, tested or moved on its own.
When agents add features by reaching into whatever module has the needed item,
cycles accumulate silently.

## How to fix

Move the items both modules need into a lower module, merge the modules, or
invert one dependency (pass a value or callback in instead of reaching out).

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[module-cycle]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[module-cycle]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(module-cycle) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.module-cycle] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Its findings are warnings: well-designed crates have intentional
  cycles, for example `serde_json`'s `Value` with `Map` and its `de`/`ser`
  modules, or `jiff`'s civil date and time types.
- Cycles caused only by items compiled under a disabled `cfg` are not seen.
- A call from the module of a type into a method of that type written in a
  sibling module does not count. `impl-away-from-type` reports that `impl`
  instead, and when moving it beside its type would close a circle of modules,
  its fix names that circle.
