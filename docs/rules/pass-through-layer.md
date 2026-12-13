# `pass-through-layer`

**Profile:** architecture · **Severity:** warning · **Category:** Dead & hollow layers

On by default; `--profile slop` leaves it out.

Replaces `shallow-module` (see [Replaced rule](#replaced-rule)).

## What it catches

A type or module whose public functions are, for at least 70%, one-call
forwarders to one other type, trait or module. The finding names the layer
underneath and lists every forwarder.

```rust
pub struct UserService {
    repo: UserRepository,
}

impl UserService {
    pub fn get_user(&self, id: UserId) -> Option<User> {
        self.repo.get_user(id)
    }

    pub async fn delete_user(&self, id: UserId) -> Result<(), DbError> {
        self.repo.delete_user(id).await
    }
    // ...
}
```

A forwarder's body is one call to a workspace function. That call gets the
function's own parameters (or `self`), or fields of them, unchanged, apart from
`&`, `*`, `.clone()`, `.into()`, `.as_ref()`, `.as_str()`, `.as_deref()` and
`.to_owned()`: `self.repo.get(req.id)` forwards. The call may go through a lock
on its receiver: `.lock()`, `.read()` or `.write()` of a `Mutex` or `RwLock`
(std, tokio, `parking_lot`/`lock_api`, `futures`, `async-lock`) followed by
`.await`, `?`, `.unwrap()` or `.expect(..)`, as in
`self.repo.lock().await.get(id).await`. Its result is returned as is, apart
from `?`, `.await`, `Ok(..)`, `Some(..)`, `.into()` and `.map_err(path)`;
`let x = call?; Ok(x)` counts too. Public means visible outside the defining
module (`pub`, `pub(crate)`, `pub(super)`). Constructors (associated functions
without `self` that return `Self`, `Result<Self, _>` or `Option<Self>`) build
the layer and are left out of the count. Methods are grouped by their inherent
impl's type, and free functions by their module. The forwarding targets are grouped by their type, by
their trait (for calls through `dyn Trait` or a generic bound) or by their
module.

## Example

From a run on the rule's test fixture:

```text
warning[pass-through-layer]: `shop::api` is a pass-through layer over `shop::service::UserService`
  --> src/api.rs:1:1
   |
 1 | use crate::repo::User;
   | ^^^
   = evidence: 3 of its 3 public functions only forward to `shop::service::UserService`, passing their arguments unchanged
   = evidence: forwards `handle_delete` → `UserService::delete_user`, `handle_get` → `UserService::get_user`, `handle_list` → `UserService::list_users`
   = fix: have callers use `shop::service::UserService` directly and delete the forwarding functions of `shop::api`, or give `shop::api` real work such as validation, caching or error mapping
   = legit if: `shop::api` is a boundary callers must go through, such as the stable API over an internal `shop::service::UserService`; then add `// korsai-ignore[pass-through-layer]: <reason>`
```

## Why it matters

The "handler → service → repository → DAO" stack that coding agents like to
generate often adds no behaviour: every method of the upper layer calls the
same method one layer down. Each layer is another file to read and another
signature to change when the API moves, and it hides nothing.

## How to fix

Let callers use the layer underneath directly and delete the pass-through.
Or give the layer real work: validation, authorization, caching, transactions,
error mapping or combining several calls.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[pass-through-layer]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[pass-through-layer]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(pass-through-layer) — <reason>` still works, with a note naming the new form.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.pass-through-layer] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Not reported

- Trait impls: delegation is what the trait asks for.
- Types that implement `Deref` or `DerefMut`.
- Newtypes that restrict an API: a tuple struct with one field
  (`struct ReadOnly(Repo)`) whose target type has more public functions than
  the newtype forwards to.
- Newtypes that [`forwarding-wrapper`](forwarding-wrapper.md) reports: a
  one-field tuple struct that forwards to its field and holds no invariant
  gets that finding instead of this one.
- Layers with fewer than 3 public functions besides their constructors,
  private forwarders, `extern`/FFI functions, macro-generated functions and
  generated files.
- Re-export modules (`pub use`): they define no functions.

## Known limitations

- Deliberate facades, such as a stable public API over an internal module, are
  reported as well; suppress them with a reason.
- Forwarders to functions outside the workspace (`self.inner.len()` on a
  `Vec`) are not forwarders here, so wrappers of std or third-party types are
  never reported.
- A forwarder that also logs, or adds a constant argument, counts as work.

## Replaced rule

`shallow-module` was removed. It reported modules that exposed a large share
of their functions, and it fired mostly on well-designed crates. Configuration
that still names it fails with an error that points to `pass-through-layer`
(`--only`, `--ignore`, the settings' `only`, `ignore` and `rules`). A
`// korsai-ignore[shallow-module]` or `// korsai: allow(shallow-module)` comment
is ignored with a note that it names an unknown rule. The new rule judges something else, so korsai does not map old
suppressions to it: review them, then delete them or rewrite them.
