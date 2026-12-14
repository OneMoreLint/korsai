# `single-instantiation-generic`

**Profile:** architecture · **Severity:** warning · **Category:** Dead & hollow layers

On by default; `--profile slop` leaves it out.

## What it catches

A type parameter of a workspace function or type that production code fills
with one concrete type only.

```rust
struct Node {
    id: u32,
}

struct ListShape<N> {
    item: Box<N>,
}

fn run() -> u32 {
    let shape: ListShape<Node> = ListShape {
        item: Box::new(Node { id: 1 }),
    };
    shape.item.id
}
```

korsai reads the type arguments that the compiler infers or that the code
writes, in production code of every workspace crate:

- calls and method calls, with the arguments the compiler infers;
- the types of expressions, struct literals and `let` annotations;
- the signatures of functions, the fields of types, constants, statics and
  type aliases;
- the self type and the trait arguments of `impl` headers.

A generic item that passes its own parameter on (`fn wrap<T>(x: T) {
relay(x) }`) gives that parameter the types its own parameter takes. So a
parameter is reported when the chain of generics above it ends in one type.

These arguments do not count beside the one type: `PhantomData`, a
workspace type without fields or variants that fills no other parameter (a
marker), and `()` and `!` for a parameter of a type. For a parameter of a
function, `()` counts: it is most often a real result, such as
`Result<(), E>` from a closure. A parameter that only such arguments fill is reported
when one of them fills it. A type that test code, `#[cfg(test)]` code or a
package that only `[dev-dependencies]` name gives the parameter directly
counts as a second type (`usize` in a test beside `f64` in production), so
the parameter is not reported. A fieldless type there does not count, as a
fake that exists only to fill the parameter; the finding names it.

These parameters are not reported:

- a parameter that a closure, an `impl Trait` value or another type that code
  cannot name fills, at least once;
- a parameter of an item that a library which can be published exports, and
  a parameter that such an item passes on: crates outside the workspace can
  fill it;
- a parameter of a trait, a trait method, a trait impl or one of its
  methods: a call through a trait fills the trait's parameters, not the
  impl's;
- an argument written as `impl Trait` (`fn f(x: impl Read)`), a parameter of
  an `impl` block (its type's parameter is reported instead), a lifetime and a
  const parameter.

## Example finding

From `tests/fixtures/single_instantiation_pos`:

```text
warning[single-instantiation-generic]: type parameter `N` of `fx::ListShape` takes one type only, `Node`
  --> src/main.rs:5:18
   |
 5 | struct ListShape<N> {
   |                  ^
   = evidence: production code gives `N` of `fx::ListShape` only `Node`: at src/main.rs:26:34
   = evidence: production code gives the parameter an argument directly in 1 place
   = fix: replace `N` with `Node` in `fx::ListShape` and delete the parameter
   = legit if: the parameter is an extension point that a second type fills soon, or that crates outside this workspace fill; then add `// korsai-ignore[single-instantiation-generic]: <reason>`
```

## Why it matters

A type parameter with one argument makes each reader learn a bound, a name
and a set of trait requirements that no second type uses. It also makes
errors and signatures longer. The parameter costs code now and keeps a
promise that no code holds.

## How to fix

Replace the parameter with the one type, and delete the parameter and its
bounds. When the evidence line `tests also use` names other types, the tests
that fill the parameter with them must then use the production type, or a
fixture built from it. When the other type is the crate's one empty host for a
kernel trait, the parameter can stay. When the second type is real, add it, and the finding goes away.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[single-instantiation-generic]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[single-instantiation-generic]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(single-instantiation-generic) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.single-instantiation-generic] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## What the rule skips

- A parameter that only names the return type of an `Fn*` bound of the function
  (`fn corners<B>(f: impl FnMut(u8) -> B) -> [B; 8]`).
- A parameter that a workspace trait with two or more production implementations
  bounds: the generic is the dispatch point of the trait.
- A parameter with no bound beyond `Sized` and `Copy` that only fills a type
  argument of a type of another crate, and that the body never names.

## Known limitations

- An argument that contains a parameter of the generic item around it
  (`&T`, `Vec<T>`) is not followed. The parameter it fills is not reported.
  Only a parameter passed on as it is (`relay::<T>`) is followed.
- Instantiation inside a dependency is not seen. A workspace generic that a
  dependency fills, such as through a callback, can be reported.
- Items declared inside a function body are not checked.
- The split `impl` blocks of one type share their parameters.
- Only the build configuration that korsai compiles is checked. A type that
  only another feature set or another target uses does not count.
- Examples and binaries count as production code.
