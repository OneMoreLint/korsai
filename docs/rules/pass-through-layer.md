# `pass-through-layer`

**Profile:** architecture · **Severity:** warning · **Category:** Dead & hollow layers

Catches types or modules where at least 70% of public functions are single-call forwarders to one other workspace type, trait, or module. Cuts out hollow "handler → service → repository → DAO" layers that add files and signatures without behavior.

## What it catches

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
}
```

- **Threshold & grouping:** Layers with at least 3 non-constructor public (`pub`, `pub(crate)`, `pub(super)`) functions where ≥70% forward to a single workspace target. Methods are grouped by inherent `impl` type, free functions by module, and targets by type, trait (`dyn Trait` / generic bound), or module. Constructors (no `self`, returning `Self`, `Result<Self, _>`, or `Option<Self>`) are excluded.
- **Forwarder shape:** A single workspace call passing parameters/`self` (or their fields) unchanged apart from `&`, `*`, `.clone()`, `.into()`, `.as_ref()`, `.as_str()`, `.as_deref()`, and `.to_owned()`. Receiver locks (`.lock()`/`.read()`/`.write()` on std, tokio, `parking_lot`/`lock_api`, `futures`, or `async-lock` `Mutex`/`RwLock` with `.await`/`?`/`.unwrap()`/`.expect(..)`) and result adapters (`?`, `.await`, `Ok(..)`, `Some(..)`, `.into()`, `.map_err(path)`, or `let x = call?; Ok(x)`) still count as forwarding.

## Example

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

## How to fix

- Have callers use the underlying layer directly and delete the pass-through.
- Or give the layer real work: validation, authorization, caching, transactions, error mapping, or combining calls.

## Exemptions & limitations

- **Exempt constructs:** Trait impls, `Deref`/`DerefMut` types, API-restricting one-field tuple structs (whose target exposes more public functions than forwarded), newtypes reported by [`forwarding-wrapper`](forwarding-wrapper.md), layers with <3 non-constructor public functions, private forwarders, `extern`/FFI/macro-generated/generated-file functions, and `pub use` re-export modules.
- **External targets & extra work:** Calls to external/std functions are not forwarders here, so wrappers of std or third-party types are never reported; logging or adding a constant argument counts as work. Deliberate facades (e.g., stable API over an internal module) are reported and should be suppressed.
- **Replaces `shallow-module`:** Config naming `shallow-module` fails with an error pointing here; legacy `// korsai-ignore[shallow-module]` comments are ignored with a note rather than auto-mapped—review and delete or rewrite them.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[pass-through-layer]: <reason>` for the whole file):

```rust
// korsai-ignore[pass-through-layer]: <reason>
```
