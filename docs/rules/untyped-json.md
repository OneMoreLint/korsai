# `untyped-json`

**Profile:** architecture · **Severity:** warning · **Category:** Architecture & state

Flags production code that manually traverses `serde_json::Value` by literal string keys instead of deserializing into typed `#[derive(Deserialize)]` structs. Hand-indexing a statically known JSON schema hides field types, silently turns missing keys into `Value::Null` or `None`, and spreads fragile key strings across business logic.

## What it catches

- **Chained nested literal-key lookups (depth >= 2)** on type-resolved `serde_json::Value`:
  - Nested indexing (`v["data"]["user"]["name"]`, `v["items"][0]["name"]`)
  - Chained `.get("a")?.get("b")`, `.get("a").and_then(|x| x.get("b"))`, `.get_mut("a")?.get_mut("b")`, or intermediate immutable bindings (`let data = v.get("data")?; data.get("user")`)
  - Multi-segment JSON pointers (`v.pointer("/data/user")`, `v.pointer_mut("/data/user")`)
- **Multi-field schema extraction (>= 3 distinct literal string keys)** from `serde_json::Value` in one production function, even at depth 1 (e.g., `v["id"]`, `v["name"]`, `v["email"]` or `v.get("id")`, `v.get("name")`, `v.get("email")`).
- Emits one finding per `(function, file)`, listing the offending accesses as evidence.

```rust
use serde_json::Value;

pub fn user_name(payload: &Value) -> Option<&str> {
    payload["data"]["user"]["name"].as_str() // flagged
}
```

## Example

```text
warning[untyped-json]: `app::user_name` traverses `serde_json::Value` by nested string keys (depth 3, 3 distinct keys): `"data"`, `"name"`, `"user"`
  --> src/lib.rs:4:5
   |
 4 |     payload["data"]["user"]["name"].as_str()
   |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = evidence: `payload["data"]["user"]["name"]` traverses nested keys `"data" -> "user" -> "name"` on `serde_json::Value`
   = fix: in `app::user_name`, define a `#[derive(Deserialize)]` struct for the expected JSON shape and deserialize with `serde_json::from_value` or `serde_json::from_str` instead of indexing `serde_json::Value` (for a dynamic or deferred sub-payload inside a typed envelope, hold `Box<serde_json::value::RawValue>`)
   = legit if: the JSON payload has a dynamic or arbitrary schema that cannot be modeled statically as a struct; then add `// korsai-ignore[untyped-json]: <reason>`
```

## How to fix

- Define `#[derive(Deserialize)]` structs matching the expected payload shape and call `serde_json::from_value` (or deserialize directly from the input with `serde_json::from_str` / `from_slice`).
- For payloads with a known envelope and dynamic body, deserialize the envelope struct with a `serde_json::Value` (or `Box<serde_json::value::RawValue>`) payload field.

## Exemptions & limitations

- **Shallow dispatch & quick probes:** Functions reading only 1–2 distinct literal keys at depth 1 (such as `v["type"]` to pick which struct to deserialize into) are skipped.
- **Dynamic keys & generic JSON helpers:** Non-literal keys (`v[key]`, `v.get(field_name)`, `v.pointer(path)`) do not count toward literal-key depth or distinct key counts, so generic JSON walkers and patchers are skipped.
- **Mutable indexing / construction:** `IndexMut` expressions (`v["a"] = ...`, `v["a"]["b"] = ...`) used to build or mutate JSON objects are excluded.
- **Non-`serde_json::Value` types:** Types other than `serde_json::Value` (such as `HashMap`, `BTreeMap`, or custom indexable types) are never matched.
- **Tests, debug-only, generated code & external macros:** Tests, `#[cfg(test)]`, dev-only packages, `#[cfg(debug_assertions)]`, generated files, and expansions from external-package macros are skipped.

## When the finding is wrong

If the finding's `legit if:` holds, suppress inline with a reason (or `// korsai-ignore-file[untyped-json]: <reason>` for the whole file):

```rust
// korsai-ignore[untyped-json]: <reason>
```
