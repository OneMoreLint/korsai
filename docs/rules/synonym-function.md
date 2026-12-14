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

It also catches two or more functions that only forward to the same function
with the same arguments, in any workspace crate:

```rust
// crate `app`
pub fn direct_bits(q: &Q) -> u8 {
    q.bits()
}

// crate `tool`
pub fn raw_bits(q: &model::Q) -> u8 {
    model::Q::bits(q)
}
```

A forwarder is a free function or an inherent method whose body is one call.
Each argument of the call, the receiver too, is one of the function's own
parameters, or for the receiver a field path of `self` (`self.items.len()`).
Two forwarders match when they call the same function with the same generic
arguments, pass their parameters in the same positions, go through the same
fields, take the same parameter types, and are methods of the same type or
both free functions. So `len()` on two types, each
forwarding to its own `Vec::len`, is not a match, and neither is
`into::<A>()` beside `into::<B>()`. `.clone()`, an `as` cast to the same type
and `+ 0`, on the call or on an argument, do not change the call. A forwarder
that is also a getter is compared as a getter only.

## Example

From a run on the rule's test fixture:

```text
warning[synonym-function]: `Q::bits`, `Q::direct_bits` all read the field `bits` the same way
  --> src/q.rs:11:12
   |
11 |     pub fn bits(&self) -> u8 {
   |            ^^^^
   = evidence: here: `Q::bits` reads `bits`
   = evidence: src/q.rs:15:12: `Q::direct_bits` reads `bits`
   = fix: keep one of `Q::bits`, `Q::direct_bits` on `fx::q::Q` and have callers use it; delete the others
```

From a run on the forwarder fixture:

```text
warning[synonym-function]: `direct_bits`, `raw_bits` all call `model::Q::bits` the same way
  --> app/src/lib.rs:3:8
   |
 3 | pub fn direct_bits(q: &Q) -> u8 {
   |        ^^^^^^^^^^^
   = evidence: here: `direct_bits` calls `model::Q::bits`
   = evidence: tool/src/lib.rs:1:8: `raw_bits` calls `model::Q::bits`
   = fix: keep one of `direct_bits`, `raw_bits`, or call `model::Q::bits` directly; change the callers of the others and delete them
```

## Why it matters

One value under several names is one way to do one thing, done twice. Callers
split between the names, and a reader must check that the names mean the same
thing.

## How to fix

Keep one name. Delete the other getters or forwarders and change their
callers to the one that stays, or to the function that they forward to.

For getters, `korsai fix` makes this change itself: it keeps an exported getter over one that is not, then the one named after the field, then the most called, renames the calls of the others to it, and deletes them. It puts the change back when the workspace no longer builds. Forwarders need a person.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[synonym-function]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[synonym-function]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(synonym-function) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.synonym-function] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Methods of trait impls are not compared: the trait fixes their names.
- A forwarder that passes a literal or a computed value (`self.get(0)`) is
  not compared.
- A forwarder is compared with other forwarders only, not with the function it
  calls: `direct_bits` that only calls `self.bits()` beside the getter `bits`
  is not reported.
- Forwarders are grouped by the type they are methods of, so a free function
  and a method that make the same call are not reported together.
- A getter that computes, even trivially (`self.bits + 0`, `self.bits as u8`),
  is not a getter here, so such a copy escapes the rule.
- A getter's return type is not compared. A getter that passes the field through an
  adapter that does not compute (`self.limit` and `self.limit.unwrap()`,
  `&self.hint` and `self.hint.as_deref()`) reads the field the same way here,
  so such a pair is reported though the two return different values.
- Getters of the same field on different types are not compared: each type
  owns its names.
- `get`, `get_mut` and `into_inner` read one field in different ways and are
  not reported together.
