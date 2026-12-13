# `synonym-function`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

On by default; `--profile slop` leaves it out.

## What it catches

Two or more inherent getters of one type that read the same field of `self`
the same way under different names:

```rust
impl Q {
    pub fn bits(&self) -> u8 {
        self.bits
    }

    pub fn direct_bits(&self) -> u8 {
        self.bits
    }
}
```

A getter takes `&self` and only returns one field, as a copy (`self.bits`,
`self.name.clone()`) or as a borrow (`&self.name`, `self.name.as_str()`). A
copy and a borrow of one field are different readings. `return`, a `let`
binding and `.clone()` do not change the reading.

## Example

From a run on the rule's test fixture:

```text
warning[synonym-function]: `Q::bits`, `Q::direct_bits` all read the field `bits` the same way
  --> src/q.rs:11:12
   |
11 |     pub fn bits(&self) -> u8 {
   |            ^^^^
   = evidence: src/q.rs:11:12: `Q::bits` reads `bits`
   = evidence: src/q.rs:15:12: `Q::direct_bits` reads `bits`
   = fix: keep one of `Q::bits`, `Q::direct_bits` on `fx::q::Q` and have callers use it; delete the others
```

## Why it matters

One value under several names is one way to do one thing, done twice. Callers
split between the names, and a reader must check that the names mean the same
thing.

## How to fix

Keep one name. Delete the other getters and change their callers to the one
that stays.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[synonym-function]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[synonym-function]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(synonym-function) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or set `[rules.synonym-function] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Only getters are compared. Functions that forward to the same function with
  the same arguments are not compared yet.
- A getter that computes, even trivially (`self.bits + 0`, `self.bits as u8`),
  is not a getter here, so such a copy escapes the rule.
- The return type is not compared. A getter that passes the field through an
  adapter that does not compute (`self.limit` and `self.limit.unwrap()`,
  `&self.hint` and `self.hint.as_deref()`) reads the field the same way here,
  so such a pair is reported though the two return different values.
- Getters of the same field on different types are not compared: each type
  owns its names.
- `get`, `get_mut` and `into_inner` read one field in different ways and are
  not reported together.
