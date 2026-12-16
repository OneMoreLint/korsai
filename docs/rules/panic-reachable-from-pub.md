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
  (except with a value that is not zero), `step_by`, `insert`, `remove`,
  `split_off` and `drain` (except `drain(..)`) of `Vec`, `String` and
  `VecDeque`, `RefCell::borrow`, `Duration::from_secs_f64` and others. An
  overloaded `Index` of another crate counts too, even one that returns a
  default for a missing key: the rule does not read another crate's code.
  `serde_json::Value` is the exception it knows. Reading `value["key"]` or
  `value[0]` returns `Null` instead of panicking. Writing `body["key"] = x`
  is not a panic when `body` is a local that `let` binds to `json!({..})`,
  `Value::Object(..)` or `Value::Null` and that no code reassigns, borrows
  mutably or indexes with a position. A `Map`'s `Index` still counts: it
  panics on a missing key.

An index that a search over the same receiver returned is not a panic when
the search bounds it:

- `Ok` of `binary_search` and `Some` of `iter().position` or
  `iter().rposition` are below the length, so indexing, `remove`, `swap_remove`, `insert`, `split_at` and
  `split_off` with them do not panic;
- `partition_point`, `Err` of `binary_search`, `len - len % n`, the `count()` of
  `iter()` after `take_while`, `skip_while`, `take`, `skip`, `filter` or
  `step_by` (any of them, which can only drop items), and
  `iter().rposition(..).map_or(v.len(), |i| i + 1)` (the default is the length
  of the searched place, the closure returns its argument or the argument plus
  one) are up to the length, so only `insert`, `split_at` and `split_off` with
  them do not panic. `chain`, `map` and other adapters are not followed.

The index is an immutable local that `let`, `if let`, `let else` or a
`match` arm binds to the search, or the search itself. A `match` on a tuple
takes apart the element at the position of the pattern
(`match (add, found) { (true, Err(at)) => .. }`). A search can also sit in a
free function or an inherent method of the crate whose body is only that
search, over a parameter or a field of one (`fn slot(&self, key) ->
Result<usize, usize> { self.items.binary_search(&key) }`); the receiver is
then the argument that the call passes for that parameter. The rule follows
one such function, not a chain of them, and not a trait method. Between the search
and the call, no code can use the receiver other than through a shared
borrow, and the call is in the same loop or closure as the search. A call of
`get_mut`, `iter_mut`, `front_mut`, `back_mut` or `swap` on a `VecDeque` keeps
its length, as the methods of a slice do.

Reading the first element of a slice or a `Vec` (`v[0]`, `&v[1..]`, `&v[..1]`)
is not a panic after a check that the same receiver is not empty:

```rust
!text.is_empty() && matches(rest, &text[1..])
text.first() == Some(byte) && matches(rest, &text[1..])
if values.is_empty() { 0 } else { values[0] }
```

The read is on the right of `&&`, in the `then` branch of an `if` that checks
the receiver is not empty, or in the `else` branch of one that checks it is
empty. A check is `is_empty()`, `len()` compared with `0` or `1`, or a
`first()`, `last()` or `get(0)`, also through `map`, `and_then` or `filter`,
that is `Some` (`is_some`, `is_some_and`,
`is_none`, `== Some(..)`, `if let Some(..) =`), negated, joined with `&&`
(or `||` for an emptiness check), or held in an immutable local. The same
rules as for a search apply between the check and the read. A cut of a
`str` also has to fall between characters (see below).

A value is not zero for `chunks`, `chunks_exact`, `windows` and `step_by`
when it is a constant that is not zero, `NonZero::get()`, `a.max(b)` or
`max(a, b)` where one side is not zero, a widening of such a value (`as` to a
type at least as wide, `usize::from`), or an immutable local bound to one. A
signed value cast to an unsigned type at least as wide is not zero when it is
above zero: a literal or constant above zero, `a.max(b)` or `max(a, b)` where
one side is, or an immutable local bound to one (`width.max(1) as usize`). A
cast to a narrower type, `min`, `max(0)` and arithmetic on the value do not
count. A
value that `?` takes out of `Option::filter` (also through `ok_or` and
`ok_or_else`) is not zero when the predicate is a closure that compares its
unsigned item with a constant and passes only for a positive item: `|&n| n > 0`,
`|n| *n != 0`, `|&n| n >= 1`. A predicate that can pass zero (`n < 8`), that
tests another value, or that joins the test with `||` does not count, and
neither does `unwrap_or`.

An index into a fixed-size array (`[T; N]`, behind any references) is not a
panic when its value is known to be below `N`, and a range into one is not a
panic when its end is at most `N` and its start is not after its end. The
rule knows the value of:

- a literal, a named constant (evaluated by the compiler), and `+`, `-`, `*`
  and `/` of them;
- `x as usize` and `usize::from(x)` of a fieldless enum (its largest
  discriminant), of `bool`, `u8` and `u16` (the largest value of the type), or
  of a narrower unsigned value that the rule knows;
- the item of `for i in a..b` or `a..=b` (below `b`, or up to it), and the
  index of `for (i, _) in array.iter().enumerate()` (`iter_mut` and
  `into_iter` too) over a fixed-size array;
- an immutable local bound by `let` to one of these.

The length of a fixed-size array also comes from a newtype around one whose
`Index` passes the index on to its field, as `derive_more::Index` writes it:
alloy's `FixedBytes<32>` and `B256` have 32 bytes and `Address` has 20, so
`address[19]` and `&keccak256(x)[..8]` are not panics. Each item of a `for`
loop over `windows(n)` or `chunks_exact(n)` with a constant `n` has `n`
elements, so `window[0]` and `&window[1..]` are not panics either; an item of
`chunks(n)` can be shorter and still counts.

```rust
values[axis as usize]          // values: [f64; 3], Axis has three variants
&block[..HEADER]               // block: &[u8; 36], HEADER = 16
table[usize::from(byte)]       // table: [u16; 256], byte: u8
for face in 0..6 { out[face] = from[face]; }   // out, from: [bool; 6]
array[..8].copy_from_slice(&lo.to_le_bytes()) // both have 8 elements
```

A constant range of a fixed-size array (`array[..8]`) has a fixed length too,
so `copy_from_slice` between it and an array of that length is not a panic.
So has the sub-slice that `x.get(range)` or `x.get_mut(range)` returns when
the ends of the range are constants (`get(4..16)`, `get(..8)`, `get(at..at + 4)`
has the length `4`), also behind `?`, `ok_or` or `ok_or_else` and through an
immutable local or an `if let Some(..)` binding: `get_mut(at..at + 4)?` against
`&value.to_be_bytes()` of a `u32`, and `split_at(4)` of `bytes.get(4..16)?`
(and of the halves of such a split, bound by `let (head, tail) = ..`) are not
panics. An unwrap that supplies a default, an inclusive range that adds one, a
bound that is not constant and a source of another length are still reported.

`copy_from_slice` is not a panic either when both sides have one length at
the call: one side is a place and the other is a sub-slice of length
`place.len()` (`bytes.get_mut(..source.len())?.copy_from_slice(source)`), or
both are sub-slices whose ranges have the same constant or the same immutable
local as their length (`values.get_mut(at..at + rows)?` with
`column.get(k * stride..k * stride + rows)?`). A sub-slice is `x.get(range)`
or `x.get_mut(range)` behind `?`, `ok_or` or `ok_or_else`, `&x[range]`, or a
local bound to one by `let`, `if let Some(..)` or `let Some(..) else`, also
as one element of a tuple pattern with no `..` that takes apart a tuple
expression of the same size (`if let (Some(to), Some(from)) = (a.get_mut(..n),
b.get(..n))`; each name takes the element at its own position). A range has a
length when it is `..n`, `start..start + n` or `start..end` with
`let end = start.checked_add(n)?`. Two lengths are one value when they are
the same constant, or the same immutable locals, fields and lengths joined by
the same operators and the same `as` casts (`rows as usize` on both sides). A
length that has a different cast, or a mutable local, is not one value.

`String::truncate` is not a panic when its length ends on a character
boundary of the same string: the length of a prefix that `trim_end`,
`trim_end_matches` or `trim_ascii_end` returned
(`text.truncate(text.trim_end_matches('0').len())`, also through an
immutable local), or the length of the string itself. The string must not
change between that read and the call. A length read before an append
(`let old = text.len(); text.push_str(..); text.truncate(old)`) is still
reported, and so is the length of a `trim_start*` result.

`Duration::from_secs_f32` and `from_secs_f64` are not a panic when the
number of seconds is a float literal or a named float constant that is
finite, not negative and below `1.8e19`, or such a value divided by
`f64::from(n)` or `n as f64` of an unsigned `n` that is not zero
(`1.0 / f64::from(rate.get())` with a `NonZeroU32`). A value that a
function computes, such as `seconds.max(0.05)`, is still reported.

`unwrap` and `expect` of an `Option` or a `Result` are not a panic when a
condition that holds at the call checks the same place with `is_some`,
`is_some_and`, `is_ok` or `is_ok_and` (also through `as_ref()` or
`as_mut()`): the left side of `&&`, or the condition of an `if` around the
call. The unwrapped value can be the place, or its `as_ref()`, `as_mut()`
or `take()`. The place must not change between the check and the call.

The same bounds apply to the length that a slice, an array or a `Vec` has at
the index, `remove`, `swap_remove`, `insert`, `split_at`, `split_off` or
`drain`. The rule knows that a value is below the length, or up to it, when:

- it is `v.len()` (up to the length), or a value plus or minus a constant.
  `x - k` also needs `x` to be at least `k`, because below that it wraps to
  a huge index in a release build: a constant, a length that a check shows
  is long enough (`v[v.len() - 1]` after `!v.is_empty()`), the item of
  `for i in 1..n`, or a guard (`i > 0`, `i != 0`, `i == 0 || v[i - 1]`);
- it is `0` (up to the length), so `v.insert(0, x)` and `v.split_at(0)` do
  not panic;
- it is `a.min(b)` or `min(a, b)` where one side is within the bound, or
  `a.clamp(low, high)` where `high` is (`v.split_at(n.min(v.len()))`);
- it is the item of `for i in 0..v.len()`, of `(0..v.len()).filter(|&i| ..)`
  (and `map`, `any`, `all`, `find`, `position`, `for_each` and the like), or
  the index that `enumerate()` gives over `v.iter()`, `v.iter_mut()` or
  `v.into_iter()`;
- a condition that guards the use compares it with such a value: `i <
  v.len() && v[i]`, `if i < n { v.remove(i) }` with `let n = v.len()`, or the
  `else` branch of `if i >= v.len()`.

A range does not start after its end when its start is `0`, its end is its
start plus a value, or a guard compares the two (`if from > base && from <=
items.len() { items.drain(base..from); }`). Between the point where the rule
reads a length or a guard and the use, no code changes the collection or the
compared value, by the rules for a search. A loop or a closure around the use
that does not hold the read is checked as a whole, because it can run the
use again after a change later in its body. A cut of a `str` also has to
fall between characters (see below).

```rust
for at in 0..values.len() { values[at] += 1; }
(0..climate.len()).filter(|&slot| climate[slot] < 0.15)
for (at, slot) in decoded.iter_mut().enumerate() { .. decoded[..at] .. }
```

More checks prove an index, a range or an argument in bounds:

```rust
if out.len() != 2 { return None; }
Some(out[1])
match out.len() { 1 => out[0], 2 | 3 => out[0] + out[1], _ => 0 }
if id >= params.len() { return None; }   // params: a wrapper that derefs to a Vec
placed[id] = Some(arg);                  // placed = vec![None; params.0.len()]
match specs.get(0) { None => 0, Some(_) => specs[1..].len() }
```

- `len()` compared with a constant by `==`, `!=`, `<`, `<=`, `>` or `>=`, a
  `match` arm on `len()`, and an index plus a constant compared with
  `len()`, also `len() - k` and `len().saturating_sub(k)`;
- an earlier `if` or `match` in an enclosing block whose other branches leave
  (`return`, `break`, `continue`, a panic): `if i >= v.len() { return; }`;
- a `Some` arm of a `match` on `first()`, `last()` or `get(i)`;
- a read of `bytes[i]` that finds an ASCII byte (`bytes[i] == b')'`,
  `matches!(bytes[i], b'-' | b'+')`, a `match` on the byte whose other arms
  leave), which shows that `i` is below the length;
- a counter that starts at a literal and only grows (`i += 1`) is at least
  that literal, so `&v[1..i]` does not start after its end.

A check of a sequence covers its views of the same length: `s.as_bytes()`,
`v.as_slice()`, an immutable local bound to one, and the field of a one-field
wrapper that `Deref` reaches, directly or behind an `Rc`, an `Arc` or a `Box`
(`params.len()` checks `params.0`). A `Vec` that `vec![x; n]` or `collect()`
of `v.iter()` (through `map`, `copied`, `cloned`, `enumerate` or `rev`) made
has the length of `n` or of `v`, while no code changes it other than through
its elements.

A cut of a `str` (`&s[a..b]`) has to be in bounds and fall between
characters: at the start or the end, next to a byte that a check found to be
ASCII (above, and `starts_with` or `ends_with` with an ASCII literal), or
where `find` or `rfind` over the same `str` matched, also through
`unwrap_or(s.len())` and up to the length of an ASCII pattern past the match:

```rust
let end = version.find(['-', '+']).unwrap_or(version.len());
&version[..end]
if arg.starts_with("--") { &arg[2..] } else { arg }
```

An array index is below the length when its shape keeps it there: a cast
from a narrower unsigned type (`TABLE[byte as usize]` with 256 entries),
`x & MASK`, `x % N` or `x >> k`. A literal index into the areas that
ratatui's `Layout::split` returns is below the number of constraints, when
they are an array.

`unwrap` and `expect` are not a panic either after an early exit on
`is_none()` or `is_err()` of the same place, or on `first()`, `last()`,
`get(i)`, `v.iter().max()`, `min()`, `next()` and the like when a check
shows the sequence is long enough, or on `write!` into a `String`, which
never fails. `unwrap` on the `Result` of `Mutex::lock` or `RwLock::read` is a
panic: it fails when an earlier holder of the lock panicked.

A check outside a closure counts inside it when the receiver and the index
are bound without `mut` and are not `&mut` references, so nothing can change
them. An assignment of a value that contains the read (`v = &v[1..]`) is not
a change before the read.

The roots are the exported functions of library targets. Crates that only
`[dev-dependencies]` name are not roots. The calls run from a root to the
function with the panic. A trait method call counts when the type checker
knows the implementing type, and so does an `Index` implementation of the
workspace. Code in tests, under `#[cfg(debug_assertions)]`, in
`debug_assert!` and in `if cfg!(debug_assertions)` is out of scope, and so
is a panic in a `const` context, which stops the build instead.

There is one finding for each function with a panic and each file. A panic
that the body of a workspace `macro_rules!` writes is the exception: it gets
one finding at the macro body, keyed by the crate and the name of the macro
(`dep::must!`), when the public API reaches any function that calls the
macro. The finding counts these functions, and the generated files among
them count too. The finding names a caller outside the generated files as the
root when there is one. A `korsai-ignore` comment above the line in the macro body
silences it. A panic in code that the caller passes to the macro
(`must!(value.unwrap())`) stays with the caller.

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
   = fix: in `app::digits`, let a type carry what the code knows: `match` or `let else` on the value instead of unwrapping it, an enum whose variants hold only what each state has instead of an `Option` that one state always fills, a type with only the reachable cases instead of an `unreachable!` arm; where real input can fail it, return the failure as an `Option` or a `Result` and pass it up to `app::parse` (`get`, `checked_*`, `?`)
```

## Why it matters

A library cannot know what its caller can tolerate. A panic in a public
function stops a server, a tool or a test for input the caller could have
handled. An error value tells the caller what failed and lets it decide.

## How to fix

Most of these panics guard a fact that the code already knows: two lists
have one length, a search found the item, a slice is not empty. When the
code states that fact in its shape, the compiler checks it and the panic
has nowhere to happen. Reshape the code first:

| The code knows | The shape the compiler checks |
|---|---|
| two lists have one length (`for i in 0..n { a[i] .. b[i] }`) | `for (x, y) in a.iter().zip(&b)` |
| a position found earlier still points at the item | carry the item (`&T`, `&mut T`) instead of its position, and return it from the function that finds it |
| the slice is not empty (`v[0]`, `&v[1..]` after a check) | `let Some((first, rest)) = v.split_first() else { .. }`, `first()`, or `if let [first, rest @ ..] = v` |
| counts add up to the length (`&v[at..at + n]` in a loop) | take runs off the front with `split_at_checked(n)`, and fail once if the counts do not add up |
| neighbours with one key form a group | `chunk_by` |
| the item to take out is the one that matched (`v.remove(i)`) | `v.extract_if(.., \|x\| ..)` |
| `names[i]` and `prices[i]` describe one thing | one `Vec` of a struct |
| an index into a list the code owns and only grows | an index type that only the `push` adding the item constructs |
| an `Option` is always `Some` in one state | an enum whose variant for that state holds the value |
| a `match` arm is `unreachable!` | a type with only the reachable cases |

Where input from outside can fail the check, return the failure as an
`Option` or a `Result` and pass it up with `?`. Use `get` instead of
indexing and `checked_*` instead of an API that panics.

Do not replace an index that cannot miss with a `get` that skips or takes
a default. The bug the panic would have shown still happens, and now
nothing reports it.

Suppress only where the reason cannot live in a type: a contract of another
crate that the rule does not read, or a constant that the code parses at run
time. A check elsewhere in the code is a reason to reshape it.

`unwrap` or `expect` on `Mutex::lock`, `RwLock::read` or `RwLock::write`
fails only when an earlier holder of the lock panicked and left it
poisoned. Here the finding suggests `parking_lot::Mutex` and `RwLock`
instead: they have no poisoning, so `lock()` returns the guard and cannot
fail. A `Condvar` that waits on the lock moves to `parking_lot::Condvar`
with it. Where a new dependency does not fit, take the data from a poisoned
lock with `.lock().unwrap_or_else(PoisonError::into_inner)`. Keep the
`unwrap` when the lock guards data that a panic halfway through an update
leaves broken, such as two fields that change together: then stopping is
safer than reading it.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[panic-reachable-from-pub]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[panic-reachable-from-pub]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(panic-reachable-from-pub) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.panic-reachable-from-pub] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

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
- A fixed length comes only from an array type, a newtype that passes its
  index on to one, and a window. An index into another type that implements
  `Index` (a `Vec3`, an `Rgba` pixel) is reported even when the type has as
  many fields as the index can reach, because the rule does not read the
  `Index` implementation.
- The rule proves a bound only for the searches, checks and guards above.
  An index from a function that wraps a search with other statements (a
  search over a sub-slice at an offset) or through a second function is
  reported, and so is a length that another function ties to its argument
  (`offset_to_location(src, &[a, b])[1]`). A loop item counts only for a
  range or an `enumerate()` directly in the loop head or as the receiver of
  the closure's method; a `rev()`, `zip()` or `find_map` in between is not
  followed. A loop invariant is not followed either: a scanner that stops at
  `if i == bytes.len() { return }` after `i += 1` is not traced back to its
  first iteration, and a `str` cut after a run of bytes that `to_digit` or
  `is_ascii_digit` accepted is not known to fall between characters.
- Between the search and the call, a `&mut` use of the receiver counts as a
  change unless it is indexing or a method of a slice or an array, which do
  not change the length, and a value passed to a function by `&mut` counts
  as a change of that value. A change
  of the receiver through another path, such as a raw pointer, is not seen.
  Code in another arm of the same `match` or `if` does not count.
- A trait method that only code outside the workspace calls is not a root
  unless it is exported itself.
- A panic in the initializer closure of a `static` (`LazyLock::new(|| ..)`)
  has no function holder and is not reported.
- Only the build configuration of the run is seen: code behind a `#[cfg]`
  that is off does not exist for the rule.
- `#[expect(clippy::..)]` and `#[allow(clippy::..)]` do not silence the rule.
