# `inert-config-field`

Profile: `slop` (on by default) · Severity: error.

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
- `Deserialize` types loaded any other way (`serde_json::from_str`, a generic
  helper bounded by `DeserializeOwned`) whose name ends in `Config`,
  `Configuration`, `Settings`, `Options`, `Opts`, `Args`, `Arguments`, `Cli`,
  `Conf`, `Params`, `Parameters`, `Preferences` or `Prefs`;
- config types nested in the fields of those (`#[serde(flatten)]` and
  `#[command(subcommand)]` included).

Loading is a production call whose callee is bounded by `Deserialize`,
`DeserializeOwned` or a clap trait for that type. A `Deserialize` message read
from an HTTP API or a JSON protocol (`reqwest::Response::json`,
`serde_json::from_slice`) is not configuration. Its unread fields document the
format, so the rule leaves them alone.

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

## How to suppress

Give the field `#[allow(dead_code, reason = "...")]` (or `#[expect(dead_code,
reason = "...")]`). Or put a comment with a reason on the reported line or on
the line above it (the reason is required; without one the suppression is
ignored and the finding says so):

```rust
// korsai: allow(inert-config-field) — <why this is fine here>
```

`--` or `:` also work as the separator. For a whole file, put an inner doc
comment in the file's header:

```rust
//! korsai: allow(inert-config-field) — <why this is fine in this file>
```

To turn the rule off for the workspace, add it to `ignore` in `korsai.toml`, or
set `[rules.inert-config-field] enabled = false`. To adopt korsai on existing
code, record current findings with `korsai check --write-baseline
korsai-baseline.json` and run with `--baseline korsai-baseline.json`.

## Not reported

- Types exported by a publishable library: its users may read the field.
- `#[serde(skip)]`, `#[serde(skip_deserializing)]` and `#[arg(skip)]` fields
  (not read from input), and `#[serde(flatten)]`/`#[command(flatten)]` fields
  (the nested type's own fields are judged).
- Types that production code also serializes, such as a `config show` command
  that prints the effective configuration: every field reaches the output.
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
- Serialization makes the whole type (and the config types nested in it)
  count as read, even if the serialized output is never shown to anyone.
- Reads through macros that build their own field access from strings (for
  example a reflection-style `get("field")`) are not seen.
- Tuple fields (`Serve(ServeArgs)`) are not judged; the nested type's named
  fields are.
