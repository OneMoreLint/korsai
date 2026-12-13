# `panic-reachable-from-pub`

**Profile:** architecture · **Severity:** warning · **Category:** Error discipline

On by default; `--profile slop` leaves it out.

## What it catches

A panic in production code that a public function of a library reaches
through calls inside the workspace:

```rust
pub fn parse(text: &str) -> u32 {
    digits(text)
}

fn digits(text: &str) -> u32 {
    text.parse().unwrap()
}
```

A panic is one of these:

- `unwrap`, `expect`, `unwrap_err` and `expect_err` of `Option` and `Result`;
- `panic!`, `unreachable!`, `todo!`, `unimplemented!`, `assert!`,
  `assert_eq!` and `assert_ne!`, also when another macro expands to them;
- indexing (`v[i]`, `map[&key]`, `&s[a..b]`), except `[..]` and a literal
  index below the length of an array;
- a standard API that panics on some arguments: `split_at`, `copy_from_slice`
  (except between two arrays of one length), `swap`, `chunks` and `windows`
  (except with a constant that is not zero), `step_by`, `insert`, `remove`,
  `split_off` and `drain` (except `drain(..)`) of `Vec`, `String` and
  `VecDeque`, `RefCell::borrow`, `Duration::from_secs_f64` and others.

An index that a search over the same receiver returned is not a panic when
the search bounds it:

- `Ok` of `binary_search` and `Some` of `iter().position` are below the
  length, so indexing, `remove`, `swap_remove`, `insert`, `split_at` and
  `split_off` with them do not panic;
- `partition_point`, `Err` of `binary_search` and `len - len % n` are up to
  the length, so only `insert`, `split_at` and `split_off` with them do not
  panic.

The index is an immutable local that `let`, `if let`, `let else` or a
`match` arm binds to the search, or the search itself. Between the search
and the call, no code can use the receiver other than through a shared
borrow, and the call is in the same loop or closure as the search.

The roots are the exported functions of library targets. Crates that only
`[dev-dependencies]` name are not roots. The calls run from a root to the
function with the panic. A trait method call counts when the type checker
knows the implementing type, and so does an `Index` implementation of the
workspace. Code in tests, under `#[cfg(debug_assertions)]`, in
`debug_assert!` and in `if cfg!(debug_assertions)` is out of scope, and so
is a panic in a `const` context, which stops the build instead.

There is one finding for each function with a panic and each file.

## Example

From a run on the rule's test fixture:

```text
warning[panic-reachable-from-pub]: `app::digits` can panic (`Result::unwrap`) and the public `app::parse` reaches it
  --> app/src/lib.rs:14:5
   |
14 |     text.parse().unwrap()
   |     ^^^^^^^^^^^^^^^^^^^^^
   = evidence: call path: app::parse -> app::digits
   = evidence: `Result::unwrap` panics on `None` or `Err`
   = fix: in `app::digits`, return the failure as an `Option` or a `Result` and pass it up to `app::parse` (`get`, `checked_*`, `?`), or take a type whose values cannot fail the check
```

## Why it matters

A library cannot know what its caller can tolerate. A panic in a public
function stops a server, a tool or a test for input the caller could have
handled. An error value tells the caller what failed and lets it decide.

## How to fix

Return the failure as an `Option` or a `Result` and pass it up with `?`.
Use `get` instead of indexing and `checked_*` instead of an API that
panics. When a type can make the failure impossible (a non-empty
collection, an index type that holds only valid values), take that type.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[panic-reachable-from-pub]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[panic-reachable-from-pub]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(panic-reachable-from-pub) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or set `[rules.panic-reachable-from-pub] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Known limitations

- The rule does not read the bodies of dependencies. A panic inside a
  function of another crate counts only when the function is in the list
  above. Code that a macro of another crate writes (`json!`, `select!`, the
  setters of `#[bitfield]`) is out of scope, like the body of a dependency.
  Code that the user passes to such a macro counts. The macros of `core`,
  `std` and `alloc` count.
- There is no monomorphization. A call through a generic bound (`T: Trait`),
  a `dyn` value or a function pointer has no known target, so a panic behind
  it is missed.
- Operators, `Deref` and `Drop` are not calls here. Arithmetic overflow and
  division by zero are not panics here.
- The rule proves a bound only for the searches above. An index from a
  function that wraps a search, from arithmetic on the result (`at + 1`) or
  from a check such as `if at < v.len()` is reported.
- Between the search and the call, a `&mut` use of the receiver that does
  not change its length (`get_mut`) still makes the index unproven. A change
  of the receiver through another path, such as a raw pointer, is not seen.
  Code in another arm of the same `match` or `if` does not count.
- A trait method that only code outside the workspace calls is not a root
  unless it is exported itself.
- A panic in the initializer closure of a `static` (`LazyLock::new(|| ..)`)
  has no function holder and is not reported.
- Only the build configuration of the run is seen: code behind a `#[cfg]`
  that is off does not exist for the rule.
- `#[expect(clippy::..)]` and `#[allow(clippy::..)]` do not silence the rule.
