# `forwarding-wrapper`

**Profile:** architecture · **Severity:** warning · **Category:** Dead & hollow layers

On by default; `--profile slop` leaves it out.

## What it catches

A tuple struct with one field whose methods forward to that field, and that
holds no invariant: every way to build it that korsai sees takes any value.

```rust
pub struct Ids(Vec<u32>);

impl Ids {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn push(&mut self, id: u32) {
        self.0.push(id);
    }
}

impl From<Vec<u32>> for Ids {
    fn from(ids: Vec<u32>) -> Self {
        Ids(ids)
    }
}
```

A type is reported when all of these hold:

- At least one visible method (`pub`, `pub(crate)`, `pub(super)`) forwards to
  the field: its body is one call on `self.0`, or on a field of it, that passes
  the method's parameters on unchanged. The call can go to any function,
  `Vec::len` included. `.clone()`, an `as` cast to the same type and `+ 0` do
  not hide a forwarder.
- Every other visible method, constructors left out, is trivial: its body has
  at most 8 expressions (`self.0.len() == 0` has 6). One method of its own
  such as `is_empty` does not make the type more than a wrapper; how many
  trivial methods it has does not count either.
- At least one way to build it takes any value: a visible field, a visible
  constructor without a check, or an `impl From<_>` without a check, in any
  crate of the workspace.
- No function of it checks its input. A check is a branch (`if`, `match`,
  `assert!`), a `None` or an `Err` that the body builds, or a constructor that
  returns `Option<Self>` or `Result<Self, _>`. An `impl TryFrom<_>` or
  `impl FromStr`, in any crate of the workspace, counts as a check, and so
  does a check in `From::from`. `?`, `.await` and `for` loops do not.

One finding covers one type. It points at the type and lists the forwarders
and the ways to build it as evidence.

## Example

From a run on the rule's test fixture:

```text
warning[forwarding-wrapper]: `fx::ids::Ids` only forwards to its field and holds no invariant
  --> src/ids.rs:1:12
   |
 1 | pub struct Ids(Vec<u32>);
   |            ^^^
   = evidence: forwards `Ids::len` → `alloc::vec::Vec::len`, `Ids::push` → `alloc::vec::Vec::push`
   = evidence: built without a check by `From`
   = evidence: no function of it branches on or rejects its input
   = fix: delete `fx::ids::Ids` and use the type of its field directly, or make `fx::ids::Ids` hold an invariant: a private field and a constructor that rejects bad input
   = legit if: `fx::ids::Ids` keeps apart values that mean different things, such as a unit or an id, or exists to implement a trait of another crate for its field; then add `// korsai-ignore[forwarding-wrapper]: <reason>`
```

## Why it matters

A wrapper that takes any value and hands each call on to its field adds a
name and a layer of methods, but no rule. Each method of the field that a
caller needs becomes one more forwarder to write. A newtype earns its place
when it holds an invariant that its constructor checks, or when it gives a
value a meaning that its type alone does not have.

## How to fix

Use the type of the field directly and delete the wrapper. Or make the
wrapper hold an invariant: keep the field private and give it a constructor
that rejects bad input, such as `Port::try_new` that rejects `0`.

## Relation to `pass-through-layer`

[`pass-through-layer`](pass-through-layer.md) reports types and modules whose
public functions mostly forward to one other workspace layer. A newtype that
this rule reports is left out of `pass-through-layer`, so one type gets one
finding. Any other newtype stays with `pass-through-layer` and its rules:
for example, a newtype with a check whose methods forward the whole API of a
workspace type is still a pass-through layer, and one that forwards a subset
of that API is still exempt.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[forwarding-wrapper]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[forwarding-wrapper]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(forwarding-wrapper) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or set `[rules.forwarding-wrapper] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- Only tuple structs with one field are candidates. A struct with one named
  field (`struct Ids { ids: Vec<u32> }`) is not.
- A unit or an id type (`struct Meters(f64)`, `struct UserId(u64)`) that
  forwards to its field is reported when it has no check; korsai cannot see
  the meaning a name gives. Such types are what `legit if` is for.
- A trait impl does not count as work of its own, so a newtype that exists to
  implement a trait for its field is reported when it also forwards.
- A check inside a function that a method calls, rather than in the method's
  own body, is not seen.
- A constructor written as a free function, or a struct literal inside the
  defining module, is not seen as a way to build the type.
