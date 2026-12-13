# `inert-config-field`

**Profile:** slop · **Severity:** error · **Category:** Dead & hollow layers

On by default.

## What it catches

A field of a configuration type that is filled in from user input and then
never read. A configuration type is a struct or enum with a derived
`serde::Deserialize` or clap parser (`Parser`, `Args`, `Subcommand`). Libraries
that load through `serde` (such as `config`, `figment`, `envy` or `toml`) are
covered too.

```rust
#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub port: u16,
    pub retry_backoff_ms: u64, // reported: nothing reads it
}
```

Only reads written in your code count: a field projection (`config.port`), a
struct pattern (`let Config { port, .. } = config`) or a match on an enum
variant's fields. Derive-generated code (the `Deserialize`, `Serialize`,
`Debug`, `Clone` and `PartialEq` impls) is ignored, and so is assigning to the
field. A read that only tests make does not count either. The finding says
where that read is.

The rule judges only configuration that production code loads:

- clap parsers (`Cli::parse()`, and the `Args`/`Subcommand` types nested in
  them);
- `Deserialize` types loaded through a configuration crate (`toml`,
  `serde_yaml`, `config`, `figment`, `envy`, `confy`, `ron`, `json5`, ...);
- `Deserialize` types loaded any other way (`serde_json::from_str`,
  `serde_json::from_value`, a generic helper bounded by `DeserializeOwned`, a
  web or MCP handler parameter `axum::Json<T>`, `axum::extract::Query<T>`,
  `axum::Form<T>` or rmcp's `Parameters<T>`) whose name ends in `Config`,
  `Configuration`, `Settings`, `Options`, `Opts`, `Args`, `Arguments`, `Cli`,
  `Conf`, `Params`, `Parameters`, `Preferences` or `Prefs`;
- config types nested in the fields of those (`#[serde(flatten)]` and
  `#[command(subcommand)]` included).

Loading is a production call whose callee is bounded by `Deserialize`,
`DeserializeOwned` or a clap trait for that type, or a production function or
closure that takes one of the handler parameters above (the macro-generated
signature of an rmcp `#[tool]` included). Settings that a UI edits, stored as
JSON and loaded with `serde_json::from_value`, are judged like a config file. A
`Deserialize` message read
from an HTTP API or a JSON protocol (`reqwest::Response::json`,
`serde_json::from_slice`), or a request body such as `Json<CreateOrder>`, is
not configuration. Its unread fields document the format, so the rule leaves
them alone.

## Example

From a run on the rule's test fixture:

```text
error[inert-config-field]: config field `Cli::dry_run` is accepted through clap but read only by derived impls
  --> src/cli.rs:11:9
   |
11 |     pub dry_run: bool,
   |         ^^^^^^^
   = evidence: production code parses `Cli`, but nothing outside derived impls (`Parser`, `Debug`, `Clone`, ...) reads `Cli::dry_run`
   = fix: read `Cli::dry_run` where the setting should take effect, or delete the field and its documentation
   = legit if: `Cli::dry_run` is accepted only so that older command lines keep working; then add `// korsai-ignore[inert-config-field]: <reason>`
```

## Why it matters

The knob is accepted, documented and validated, and then does nothing. Users
set it and get no effect and no error. Coding agents often leave these behind:
"added `retry_backoff_ms` to `Config`" with no code that uses it. Because the
derived `Deserialize` writes the field and `Debug` reads it, rustc's
`dead_code` lint can stay quiet, for example when the struct lives in a
workspace library with `pub` fields.

## How to fix

Use the setting where it should take effect, or delete the field and its
documentation. Deleting a field that old config files still set needs
`#[serde(default)]` on its replacement, or `#[serde(deny_unknown_fields)]` off.

## When the finding is wrong

Every finding ends with a `legit if:` line. If it applies, keep the code and say why next to it:

```rust
// korsai-ignore[inert-config-field]: <why the code stays>
```

The comment covers the next line of code (past blank lines, comments and attributes), or its own line when it follows code. `// korsai-ignore-file[inert-config-field]: <why>` covers the whole file. korsai ignores a comment without a reason and notes one that no longer silences anything. The older `// korsai: allow(inert-config-field) — <reason>` still works, with a note naming the new form.

`#[allow(dead_code, reason = "...")]` (or `#[expect(dead_code, reason = "...")]`) on the field also keeps it out of the rule.

To turn the rule off for the workspace, add it to `ignore` under `[workspace.metadata.korsai]` in the root `Cargo.toml`, or set `[workspace.metadata.korsai.rules.inert-config-field] enabled = false`. To adopt korsai on existing code, record the current findings with `korsai check --write-baseline korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Not reported

- Types exported by a library that can be published: its users may read the
  field. A library counts when its `publish` names a registry, or when it does
  not say `publish = false` and has the `description` and `license` (or
  `license-file`) that crates.io requires. Agent workspaces often leave
  `publish` out of internal crates, so a library without that metadata is
  judged like an application. (`unwired-code` and `single-impl-trait` still
  exempt every library without `publish = false`.)
- `#[serde(skip)]`, `#[serde(skip_deserializing)]` and `#[arg(skip)]` fields
  (not read from input), and `#[serde(flatten)]`/`#[command(flatten)]` fields
  (the nested type's own fields are judged).
- Types that production code serializes but never deserializes, such as a
  status report, and the config types nested in them: every field reaches the
  output. A type that production code both deserializes and serializes makes a
  round trip (settings loaded from a database and saved back, a loaded config
  printed by a `config show` command) and is judged: writing a field out again
  does not make it take effect.
- Types that derive `Deserialize` but are never loaded in production
  (`unwired-code` covers those).
- Hand-written `Deserialize` impls.

## Known limitations

- Configuration loaded through `serde_json` (or another general format) into
  a type not named like configuration is not judged. Neither is configuration
  loaded through a helper of your own that does not take the type as a generic
  parameter.
- Loading is found through trait bounds of the called function. A load hidden
  behind a non-generic helper of another crate, or through `dyn` erasure, is
  missed, and the type is then not judged.
- A field that only another program reads after a round trip, such as a UI
  preference that the backend stores and serves back but never uses itself,
  or options serialized for a child process, is reported. Suppress it with a
  reason.
- Serialization of a type that is never deserialized makes the config types
  nested in it count as read, even if the output is never shown to anyone.
- Handler parameters are recognized for axum and rmcp only. Other frameworks
  (`actix_web::web::Json`, `axum_extra`) load through their own extractors,
  which the rule does not see.
- Reads through macros that build their own field access from strings (for
  example a reflection-style `get("field")`) are not seen.
- Tuple fields (`Serve(ServeArgs)`) are not judged; the nested type's named
  fields are.
