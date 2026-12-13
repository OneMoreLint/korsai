# Changelog

All notable changes to `korsai` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `single-impl-trait` also reports a trait with several production implementations when every bound site that names it (`T: Trait`, an `impl Trait` argument, a coercion to `dyn Trait`) gets one `Self` type only in production code, or when calls and bound sites reach at most one of its implementations. A bound site counts only when the parameter reaches a call through the trait, directly or through the generics it is passed on to, or a coercion to `dyn Trait`. A fieldless type that fills only the bound sites of the trait (a dummy or an empty host) does not count beside the real type; the evidence names it. With `count_test_impls = true` (the default) the types that test code passes to a bound site count too. A bound that korsai does not follow (on an associated type, a return-position `impl Trait`, a type that is not a parameter, the parameter of a trait impl, an item that a publishable library exports, or a `dyn` value of an unknown type) leaves the trait alone, and so does a test double while `count_test_impls` is `true`. The facts format changed (`WIRE_VERSION` 18).

### Fixed

- `shim-reexport` skips a `pub type` alias that applies generic or const arguments (it names a new type shape, not a rename), and an item that is `#[doc(hidden)]` or has a name or an enclosing module name that starts with `__` (macro support). A bare path alias and a `pub use` are still reported. The facts format changed (`WIRE_VERSION` 19).
- `test-only-api` reports a `#[cfg(test)]` item only when the crate exports it. An item that is `pub` in a private module, or `pub(crate)` (a method or field of a type of the crate, or a free fixture), is white-box access for the unit tests of the crate and is no longer reported.

## [0.6.0] - 2026-12-13

### Changed

- `single-instantiation-generic` names the other types that test code fills the parameter with (`tests also use: ...` with the first place of each). The fix then says that those tests must use the production type or a fixture built from it, and `legit if` names the crate's one empty host for a kernel trait. The reported items do not change. The facts format changed (`WIRE_VERSION` 17).
- `tuple-return-indexed` follows the tuple through `?` and `.await`: `f()?.0`, `f().await.0`, `f().await?.0` and a local bound to `f()?` or `f().await?` that is later indexed. The declared return type decides: a tuple, `Result<(A, B), E>` or `Option<(A, B)>` for `?`, an `async fn` or `impl Future<Output = (A, B)>` for `.await`. A generic type filled with a tuple and a tuple struct are still not reported.
- korsai is licensed under MIT alone, like tsuka and kotachi, with the text in `LICENSE`; it was MIT OR Apache-2.0, with no license file.

### Added

- `single-instantiation-generic` (`architecture`): a type parameter of a workspace function or type that production code fills with one concrete type only, at calls, method calls, type annotations, struct literals, signatures, fields and impl headers, directly or through the parameters of other workspace generics that pass it on. `PhantomData`, a fieldless workspace type that fills no other parameter, and `()` and `!` for a parameter of a type do not count beside that type; test code and dev-only packages do not count at all. An `impl Trait` argument, a parameter that a closure, an `impl Trait` value or a trait call fills, an item that a publishable library exports, and a parameter that such an item passes on are not reported. The facts format changed (`WIRE_VERSION` 16).
- `forwarding-wrapper` (`architecture`): a one-field tuple struct with at least one visible method that only forwards to the field, whose other visible methods do no work of their own (one expression over `self.0`, with no control flow, closure, call that is not on `self.0` or a constructor of `Self`, and no parameter, `self`, local or static beside the field), that a visible field, a visible constructor or a `From` impl in any workspace crate builds without a check, and that no function of its own, `TryFrom` or `FromStr` checks. A branch, a `None` or `Err` that the body builds, and a constructor that returns `Option<Self>` or `Result<Self, _>` count as a check. `pass-through-layer` leaves out a type that this rule reports. The facts format changed (`WIRE_VERSION` 15).
- `synonym-function` also reports two or more free functions or inherent methods, in any workspace crate, that only forward to the same function with the same generic arguments, pass their parameters in the same positions, go through the same fields of `self`, take the same parameter types and are methods of the same type (or all free functions). `.clone()`, an `as` cast to the same type and `+ 0` do not hide a copy. The facts format changed (`WIRE_VERSION` 12).
- `panic-reachable-from-pub` (`architecture`): a panic in production code (`unwrap`, `expect`, a panicking macro, indexing, or a standard API that panics on some arguments) that an exported function of a library reaches through calls inside the workspace. The evidence gives the call path. Code under `debug_assertions`, `const` contexts, code that a macro of a dependency writes, and an index that a search over the same receiver bounds are out of scope. The facts format changed (`WIRE_VERSION` 14).
- `tuple-return-indexed` (`architecture`): a workspace function that declares a tuple of two or more values as its return type, where production calls from any workspace crate read a field of the result by position, on the call (`f().0`) or on an immutable local bound to it (`let x = f(); x.1`). Calls that destructure the tuple, a generic return filled with a tuple and the fields of a tuple struct are not reported. One finding covers one function and lists the reads. The facts format changed (`WIRE_VERSION` 11).
- `duplicate-body` (`slop`): functions of different packages whose signature and body are the same after locals are numbered by binding order and paths are resolved to their definitions, with at least 8 expressions in the body. With at least 16 expressions, copies that also differ in literal values or in the order of the operands of `+`, `*`, `&`, `|`, `^`, `==` and `!=` on primitive types are reported too. When one copy sits in a package that another copy's package depends on, the fix names it as the one to call. Impls of standard library traits and functions written by macros are not compared. The facts format changed (`WIRE_VERSION` 10).
- `bool-literal-argument` (`architecture`): a `bool` parameter of a workspace function that production calls, from any workspace crate, fill with `true` or `false`, with an immutable local bound to one, or with a constant of the calling crate set to one. A function whose name contains the parameter name (`set_visible(visible)`), a generic parameter and a value from data are not reported. One finding covers one parameter and lists its calls. The facts format changed (`WIRE_VERSION` 8).
- `stringly-matched-error` (`slop`): production code that tells the errors of a workspace function apart by their text: `contains`, `starts_with` or `ends_with` on the `Err` value or its `to_string()`, `==` / `!=` against a string literal, or a `match` with string literal arms. The error is followed from an `Err(e)` pattern, a `map_err` / `or_else` / `unwrap_or_else` / `inspect_err` closure, `unwrap_err` and `let` bindings. One finding per function, at its first such caller. The facts format changed (`WIRE_VERSION` 9).
- `single-impl-trait` option `self_scope`: `"trait-crate"` (the default, the behaviour so far) exempts a trait implemented for a type of another crate as an extension trait; `"workspace"` counts an implementation for a type of any workspace crate, so only a type outside the workspace exempts the trait.
- `dependency-for-one-item` (`architecture`): a normal dependency on another workspace crate of which production code uses one item. A `use` through the dependency and a re-export of its items count as uses; a glob re-export exempts the dependency.
- `test-only-api` (`slop`): a library item gated by a feature that only `[dev-dependencies]` entries switch on, or a `#[cfg(test)]` item that is not private and that tests of another module use. `unwired-code` no longer reports an item that is not private and that such a feature gates.
- `pub-without-workspace-user` (`architecture`): a `pub` function, type or constant of a library with `publish = false` that no other workspace crate and no binary, test or example target of its package uses. The fix is `pub(crate)`.
- `shim-reexport` (`architecture`): a `pub use` or `pub type` alias of an item of another workspace crate that no called public function of the re-exporting crate names in its signature, or that code outside the crate imports beside another path to the same item. The `facades` option exempts packages that gather the API of their dependencies on purpose.
- `generated` in `korsai.toml`: globs of generated files, read like `exclude_paths`. Every rule drops findings located in them, and `impl-away-from-type` also drops an `impl` written by hand for a type declared in one. Dropped findings are out of scope and are not counted as suppressed.

### Fixed

- `bool-literal-argument` strips a leading `_` and an `is_` or `has_` prefix from the parameter name before it looks for that name in the function name (`precipitation(has_precipitation)` is not reported), and the message shows the parameter without its leading `_`.
- `single-impl-trait` no longer reports a trait whose implementation is for a type of another crate (an extension trait, where the orphan rule forbids an inherent `impl`), or whose implementation is generic over a type parameter (`impl<V: Bound> Trait for Wrapper<V>`). The facts format changed (`WIRE_VERSION` 5). An implementation behind a `#[cfg]` that is off is still not seen; the rule page says so.
- `blocking-in-async` no longer reports blocking calls in a task spawned with `IoTaskPool::get().spawn(..)` of `bevy_tasks`: that pool exists for blocking I/O. `ComputeTaskPool` is still checked.
- `error-source-erasure` takes a variant that holds an error as evidence only when the erased error converts into what that variant holds, or the erased error is a workspace type that holds an error itself. Leaf errors (syntax errors, `Utf8Error`) turned into text for a target whose only error-holding variant takes an unrelated error type (`Pack(PackError)` beside `Syntax { message }`) are no longer reported.
- `silent-error` no longer reports `.unwrap_or(Err(..))` and `.unwrap_or_else(|_| Err(..))`: the failure of an outer wrapper (a join, a spawn, a budget) becomes a typed error.
- `field-leak` no longer reports a drain: a `&mut self` method that moves a field out with `take` or `mem::take` and returns the owned value hands out no access to the field. It no longer reports a read of a field through provably shared access (`&T`, or a smart pointer with `Deref` and no `DerefMut`, such as Bevy's `Res<T>`) when the field has no interior mutability. A read through `&mut T` or `ResMut<T>` still counts. A getter that returns a slice of function pointers is a read-only getter again: the `&mut` in a pointer's signature is no lent borrow. Raises `WIRE_VERSION` to 6.
- `accessor-beside-pub-field` reports only pure getters: a method that takes `&self`, writes nothing and hands out exactly one field. Builders, setters and methods that read several fields are no longer reported.

## [0.5.0] - 2026-12-13

### Added

- `synonym-function` (`architecture`): two or more inherent getters of one type that read the same field of `self` the same way (as a copy, or as a borrow) under different names, through `return`, a `let` binding, `.clone()` or `.as_str()` too.
- `accessor-beside-pub-field` (`architecture`): an inherent getter or setter that only hands out a field of `self` (returned, copied with `.clone()`, borrowed, or stored into) while the field is visible at least as far as the method: both are in a library's public API, or the method is not and the field has any `pub(..)` visibility. A `pub(crate)` field with a public getter of a library is not reported.
- `impl-away-from-type` (`architecture`): an inherent `impl` block written in a module other than the module of its type, and an `impl` of a workspace trait for a workspace type in a module of neither the type nor the trait. Aliases and re-exported paths resolve to the type. Impls from macros, in tests, of traits from outside the workspace and for types of another package are not judged.
- Rule options in `korsai.toml` under `[rules.<name>]`, checked like every other key. `enabled` is now optional there, so a table can set options without changing the selection. The first option is `single-impl-trait`'s `count_test_impls` (default `true`); `false` counts only production implementations, so a trait with one production implementation and a test double is reported too.
- `--color auto|always|never` colors text output with tsuka's palette. `auto`, the default, colors only when standard output is a terminal and `NO_COLOR` is unset or empty; plain output is unchanged.
- Windows x86_64 (MSVC) support and a release bundle, `korsai-<version>-x86_64-pc-windows-msvc.zip`. korsai used to refuse to run on Windows; it now strips the `\\?\` prefix Windows puts on canonical paths, so the driver's paths match the plan's, and puts the sysroot's `bin` on `PATH` for `korsai-driver.exe`, which finds `rustc_driver`'s DLL there. CI runs the tests and a bundle smoke test on Windows.

### Changed

- `silent-error` quotes the discard as written (`let _pending = fallible()`, `fetch().ok()`, `Err(_) => return Ok(0)`) instead of a template (`let _x = <Result>`), and its evidence names the error type it drops.
- Carets underline the whole construct a finding is about: the discard, the call with its arguments, the `match` arm, the `match` or `if let` head, the spawn call or the conversion, to the end of its first line. They used to stop after the first word. JSON `end_line`/`end_column` and SARIF `endLine`/`endColumn` follow; findings about a name still underline the name.
- Evidence no longer repeats the location in `-->`: the site there gets a sentence of its own (`` `std::fs::read` holds the executor thread until it returns ``), and only other sites keep their locations.
- Fingerprints and the JSON shape are unchanged. The facts format is at version 4, so the first run after updating rebuilds the facts cache.
- Release bundles carry only the linker tools rustc ships (`rust-lld`, `gcc-ld`, `rust-objcopy`, `wasm-component-ld`), not the LLVM tools installed next to them, which rustc never runs.

### Fixed

- A bench or test target with `harness = false` no longer fails with "korsai-driver wrote no valid facts": Cargo builds it in test mode, but rustc gets no `--test`, so its facts never matched the unit.

## [0.4.0] - 2026-12-13

### Added

- Suppression comments in the syntax tsuka and kotachi use: `// korsai-ignore[<rule>, ...]: <reason>` covers the next line of code (past blank lines, comments and attribute lines, down to the item), or its own line when it follows code, and `// korsai-ignore-file[<rule>]: <reason>` covers the whole file. The `suppress` hint in JSON and every `legit_if` name the new form.

### Changed

- The command line runs every rule by default (`all`); it ran only `slop`. `--profile slop` or `profile = "slop"` in `korsai.toml` keeps the old choice. Findings of `architecture` rules are warnings.
- Every finding says what to do about it: `evidence` (the facts behind it, formerly `notes`), a `fix` that names the items involved, and `legit_if`, when the code is fine as it is and how to say so. They replace the rule-wide `help` line, which only SARIF rule metadata keeps. Findings, keys and fingerprints do not change.
- Severity follows the profile: findings of `slop` rules are errors, the others warnings, in text, JSON and SARIF. Any finding still exits with 1.
- Text output matches tsuka and kotachi: each finding shows its source line with carets under what it is about (tabs expanded, long lines windowed), then `= evidence:`, `= fix:` and `= legit if:`. Notes print their location on a `-->` line. The summary reads `2 findings in 1 file (1 suppressed, 3 baselined)`, or `korsai: no findings` (it was `korsai: ok`).
- JSON output has schema version 2, the shape tsuka and kotachi use: `schema_version`, `tool` (`name`, `version`), `count`, `suppressed`, `baselined`, `findings` (formerly `diagnostics`) and `notes`. A finding has `rule`, `severity`, `profile`, `category`, `fingerprint`, `message`, `location` (with `end_line` and `end_column`; `null` without one), `evidence`, `fix`, `legit_if`, `suppress` and `docs_url` (formerly `docs`); the duplicate `lint`, the bare `key` (still in the baseline file), `notes` and `help` are gone. A note is an object with `message` and `location`.
- SARIF regions have `endLine` and `endColumn`, results and rules carry the level of their profile, rules are tagged with their category and profile, and a result's message includes its evidence, fix and legit-if. `columnKind` is `unicodeCodePoints`.
- A suppression comment without a rule, with an unknown rule or without a reason is ignored with a note at the comment (it was noted on the finding), and an unused one is noted as `unused korsai-ignore[<rule>]: nothing here is reported any more; remove it`. A comment naming an unknown rule is ignored as a whole.
- Each rule page under `docs/rules/` names the rule's profile, severity and category, shows an example finding from a run on its fixture, and explains how to keep code the finding is wrong about.
- `// korsai: allow(<rule>) — <reason>` and `//! korsai: allow(<rule>) — <reason>` in a file's header still work, and each use adds a note naming the new form. An old comment now also covers its item across blank lines.

## [0.3.0] - 2026-12-13

### Added

- `error-source-erasure` (slop): code that only uses an error as text (`e.to_string()`, `format!`/`anyhow!`/`eyre!`/`bail!` arguments, `anyhow::Error::msg`) to build an error type that could have kept it as its source (`anyhow::Error`, `eyre::Report`, `std::io::Error`, `Box<dyn Error>`, a workspace error type with a field holding an error, or a type with an associated function that takes the error itself, such as alloy's `TransportErrorKind::custom` beside `custom_str`). Covers `.map_err(|e| ..)` closures, `Err(e) => Err(..)` / `return Err(..)` / `bail!(..)` arms and `if let Err(e)` branches, and errors a method gives back (`e.into_inner()`). Sources that are no `std::error::Error` or not `Send + Sync + 'static`, text-only targets, `map_err(|_| ..)`, `{e:#}` of an `anyhow::Error` and text passed through a function before it becomes the error (`redact(&e.to_string())`) are not reported.
- `log-and-swallow` (architecture): errors handled only by `warn!`/`error!` (`log`, `tracing`) or std's print macros, after which the code falls through, returns `Ok(..)` or continues with a constant, in a function or closure returning `Result`; covers `Err` arms, `if let Err`, `else` of `if let Ok`/`let Ok(..) else`, `unwrap_or_else`/`or_else` closures, `.inspect_err(log).ok()` and `.map_err(log).unwrap_or*()`. Unless the branch returns `Ok(..)` itself, the swallowed call must be the function's main effect: it runs on every path (not in an `if` branch or `match` arm) and no other fallible call or `?` follows it. `Option` functions, loops, fallbacks after an early success return, `debug!`/`info!` levels, non-`Error` reasons, any comment in the branch or on the line above, and a doc comment saying what a failure does stay silent, and no site is reported by both this rule and `silent-error`.
- `detached-fallible-task` (slop): a task or thread spawned with `tokio::spawn`, `tokio::task::{spawn_local,spawn_blocking}`, `tokio::runtime::Handle::spawn*`, `std::thread::spawn`, `std::thread::Builder::spawn`, `async_std::task::spawn*` or `async_task::Task::detach` (`smol`) whose output is a `Result` (or an `Option` the task body bails out of with `?`) while its handle is dropped at the end of a statement (also through `?`, `.unwrap()`, `.expect()`, `if` / `match` arms), discarded by `let _ =` or a `_` pattern, passed to `drop`, or bound to a local (any name, also in a tuple pattern, after a move to another local, pushed into a local `Vec` or `.map(..).collect()`ed into one) that no use awaits, joins, aborts, returns, passes to a function or stores; a local only read by `.is_finished()`, `.len()` and the like counts as lost. The output type comes from the `JoinHandle<T>` the compiler infers, so `tokio::spawn(worker.run())` is judged by what `run` returns; `()` tasks, `Infallible` and channel `SendError` outputs, `JoinSet` and kept handles are not reported.
- `fake-implementation` (slop): a function production reaches whose body is a constant success value (`Ok(())`, and bare or in `Ok(..)`: `Default::default()`, `Vec::new()`, `vec![]`, `String::new()`, empty `HashMap` / `BTreeMap` / `HashSet` / `BTreeSet`, `Some(T::default())`, `None`, `true`, `false`, `0`, `0.0`, `json!({})`, `serde_json::Value::Null`; bare `""`) apart from `let _ = param;` and printing or logging (`println!`, `log` and `tracing` macros however they are named), while it ignores at least one parameter besides `self` and a comment in or above it calls it a placeholder in whole words ("in a real implementation", "for now", "simulated", "placeholder", "stub", `TODO` / `FIXME` in capitals or followed by `:`, "in production" only next to "would" / "should" / "will" / "needs", ...). The finding lists the ignored parameters and quotes the comment. Trait default methods, impls of trait methods with a default body, trait impls for non-ADT types, functions of types or traits named as no-ops or test doubles (`Noop*`, `Mock*`, `Null*`, ...) and platform variants (a target `cfg` such as `unix`, `windows` or `target_os`, or a `not(..)` fallback such as `not(feature = "x")`) are not reported; a plain feature gate is.
- `inert-config-field` (`slop`): fields of a struct or enum with a derived `serde::Deserialize` or clap parser (`Parser`, `Args`, `Subcommand`) that production code loads as configuration (clap parsers; `Deserialize` types loaded through `toml`, `serde_yaml`, `config`, `figment`, `envy` and other configuration crates, or named like configuration, such as `*Config`, `*Settings`, `*Options`, `*Args`, including those taken by an `axum::Json`/`Query`/`Form` or rmcp `Parameters` handler parameter; and the config types nested in them), but that nothing outside derived impls reads. Protocol messages read through `serde_json` or an HTTP client, and request bodies not named like configuration, are not judged. Reads are field projections and struct patterns resolved by typeck; assignments, derive-generated code and tests do not count, and a test-only read is named in a note. Silent for types exported by a library that can be published (`publish` names a registry, or the package has the `description` and `license` crates.io requires), `#[serde(skip)]`/`#[arg(skip)]` and `flatten` fields, `#[allow(dead_code, reason = "...")]`, and types that production code serializes but never deserializes, with the config types nested in them; settings loaded from a store and saved back are judged.
- `pass-through-layer` (`architecture`): types and modules with at least 3 public functions of which at least 70% only forward, with their arguments unchanged, to one other type, trait or module, including `async fn` bodies with `.await`, `?`, `Ok(..)` and `let x = call?; Ok(x)`, calls through a `Mutex`/`RwLock` guard (`self.repo.lock().await.get(id)`) and fields of parameters as arguments (`self.repo.get(req.id)`). Constructors are left out of the count. Silent for trait impls, `Deref` adapters, one-field tuple newtypes that expose a subset of a larger API, and a publishable library's public facade over internal functions.

### Changed

- Every location has its real 1-based character column: text output prints `file:line:column` (it printed `:1`), JSON `location.column` is a number (it was `null`), and SARIF results set `region.startColumn`. Definitions are located at their name, not at the visibility keyword; enum variants and trait members at their own name instead of their enum's or trait's line; items a local macro defines at the name in the macro call. `silent-error` points at the arm that drops the error or at the `.ok()` / `unwrap_or*` call, so a suppression comment for it goes above that line. Baseline fingerprints do not change.
- `silent-error` leaves discards that log the error first (`.map_err(|e| warn!(..)).unwrap_or_default()`, `.unwrap_or_else(|_| { warn!(..); x })`, `.inspect_err(|e| warn!(..)).ok();`, at any log level) to `log-and-swallow`: they do not discard silently.
- Diagnostics are sorted by rule, key, file, line, column and message (text output by file, line, column, rule, key and message), so findings at one line have a fixed order.
- Facts files, the facts directory and the plan hash Cargo records are named with a stable FNV-1a hash instead of Rust's `DefaultHasher`, whose algorithm may change between Rust releases. The first run after upgrading extracts facts again.

### Removed

- `shallow-module`, replaced by `pass-through-layer` in the `architecture` profile. Naming `shallow-module` in `--only`, `--ignore` or `korsai.toml` (`only`, `ignore`, `[rules.shallow-module]`) is now an error that points to `pass-through-layer`; korsai does not map it to the new rule because the two judge different things. A `// korsai: allow(shallow-module)` comment is reported as a note naming an unknown rule; delete or rewrite it.

### Fixed

- `silent-error`: a function nested in a `drop` or a `saturating_*` function no longer inherits its exemption; its discarded errors are reported under the enclosing function.
- `korsai-driver` reads an anonymous constant's body (in a generic argument, array length or const parameter default) with type information only when the compiler has it, instead of risking an internal compiler error.

## [0.2.0] - 2026-12-13

### Added

- `silent-error`: report `let _x = <Result>` when `_x` is never used, `drop(<Result>)`, `Err(_) => return Ok(..)` / `return Default::default()` (success on failure), and `if let Ok(..) = <Result>` without `else` when the error is an I/O, parse, network or database error (except `read_dir`, where a missing directory means nothing to walk), each under its own kind.
- `blocking-in-async`: report `Path::{exists,try_exists,is_file,is_dir,metadata,symlink_metadata,read_dir,read_link,canonicalize}`, `fs::{OpenOptions::open,read_link,hard_link,set_permissions,exists}`, `Child::{wait,wait_with_output}`, `mpsc::Receiver::{recv,recv_timeout}`, `JoinHandle::join`, `Barrier::wait`, `Condvar::wait*`, `ToSocketAddrs::to_socket_addrs`, `futures::executor::block_on`, `tokio::runtime::{Runtime,Handle}::block_on`, `reqwest::blocking`, `ureq` and `rusqlite` calls, and `std::io::{Read,Write,BufRead,Seek}` methods on a `std::fs::File`; treat `async || {}` closures as async, and start the transitive search from functions that return a future built from an `async` block (`-> impl Future`, `-> Pin<Box<dyn Future>>`, `#[async_trait]`).
- `unwired-code`: a bare crate-root `#![allow(dead_code)]` / `#![allow(unused)]` (no `reason`, not through `cfg_attr`) is reported once at the attribute when it hides production-unreferenced items, listing up to 10 of them; the hidden items are not reported one by one.
- `--exclude <package>` (repeatable or comma-separated) leaves workspace packages out of `cargo check` and the analysis; excluded packages need not compile and are treated like external crates.
- `korsai setup --target <triple>` installs the pinned nightly's standard library for another target: via `rustup target add` for rustup installs, or by downloading and checksumming `rust-std` from static.rust-lang.org into a standalone bundle.
- A progress line (`korsai: checking <crate> (<n> units)`) on stderr while Cargo runs, only when stderr is a terminal.
- Rule profiles: `slop` (`silent-error`, `stringly-error`, `blocking-in-async`, `unwired-code`, `single-impl-trait`, `time-in-test`) and `architecture` (`tangle`, `module-cycle`, `shallow-module`, `field-leak`, `wide-directory`, `long-file`), chosen with `--profile slop|architecture|all` (repeatable or comma-separated), plus `--only <rules>`.
- `korsai.toml` at the workspace root with `profile`, `only`, `ignore`, `exclude_paths` (globs) and per-rule `[rules.<name>] enabled`; command-line flags override it, and unknown keys, rules or profiles are errors.
- Inline suppressions with a required reason: `// korsai: allow(<rule>) — <reason>` on the reported line or the line above, and `//! korsai: allow(<rule>) — <reason>` in a file's header. Suppressions without a reason are ignored with a note; unused suppressions and unknown rule names are reported as notes. The summary counts suppressed findings (`korsai: ok (3 suppressed)`).
- Baselines: `--write-baseline <file>` records line-independent fingerprints of the current findings, and `--baseline <file>` reports only findings that are not in it.
- `--format text|json|sarif` (`--json` stays as an alias). SARIF 2.1.0 output works with GitHub code scanning.
- Per-rule documentation in `docs/rules/`, linked from every finding.
- Intel macOS (`x86_64-apple-darwin`) release bundles, built on `macos-15-intel`, and the matching `on_intel` block in the Homebrew formula.
- A `cargo-korsai` binary for `cargo install` users, and a `cargo-korsai` link in release bundles (`bin/cargo-korsai`), in `install.sh` (next to `korsai` in `KORSAI_BIN_DIR`) and in the Homebrew formula, so `cargo korsai` works after a standalone install.
- `install.sh` falls back to `wget` when `curl` is missing, prints the installed `korsai --version`, and accepts `KORSAI_RELEASES_URL` to install from a mirror.
- Reproducible corpus harness (`scripts/corpus/`): commit-pinned gold and slop manifest, per-rule counts with KLOC normalization, a labeling sheet, per-rule precision with 95% Wilson intervals, and a nightly `corpus` workflow. Method in `docs/benchmarks.md`.

### Changed

- `unwired-code`: decide liveness by reachability from production roots (binary `main`s, entry/FFI items, exported API of publishable libraries, dev-only packages, trait impls of live types) instead of "has one production reference", so dead clusters that only call each other are reported and a used method no longer keeps its type's unused methods alive; each dead group is reported once with its members listed in the notes.
- `time-in-test`: report only real sleeps and timestamps whose elapsed-time measurement is asserted on; plain `now()` calls are no longer reported.
- `blocking-in-async`: name non-`async` subjects accurately ("`x` runs on the async executor", "async code in `x`") and mark blocking in `main` as startup code.
- A workspace that does not compile is now always an error (exit code `2`) that prints only rustc's errors of the failed units, instead of silently analyzing leftover facts from an earlier run. A `korsai-driver` crash names the crate it was analyzing and asks for a bug report; crash reports go to `target/korsai` instead of the workspace root.
- `korsai` reads exactly the facts of the units the current `cargo check` reported. Fresh units whose facts are missing, unreadable or from another facts format version (new `wire_version`) are recompiled automatically; a new or rebuilt `korsai-driver` re-runs only workspace crates, through Cargo's own dep-info tracking instead of `cargo clean`.
- `korsai-driver` caps lints at `warn` for workspace crates, so `#![deny(warnings)]`, `-D warnings` or lints new in korsai's nightly no longer stop the analysis.
- `korsai` uses a private copy of `Cargo.lock` under `target/korsai`, so its nightly Cargo never creates or rewrites the workspace's lockfile, and keeps its units in `target/korsai` even when `build.build-dir` is configured.
- `--target` triples, or `build.target` in `.cargo/config.toml`, without an installed standard library now fail with a pointer to `korsai setup --target <triple>`.
- Windows now fails fast with an "unsupported platform" error instead of producing empty results.
- The command line runs the `slop` profile by default; the architecture rules are opt-in because they fired 44 times on idiomatic designs across `bstr`, `serde_json`, `regex-automata`, `clap_builder` and `jiff`. The library API (`Configuration::default()`) still runs every rule.
- Text output groups findings by file and line and adds `= help:`, `= allow:` and `= docs:` lines; the summary says `1 error` instead of `1 errors`.
- JSON output adds a schema `version`, `suppressed`, `baselined` and `notes` at the top level, and `rule`, `severity`, `profile`, `fingerprint`, `location.column` (`null` for now), `help`, `suppress` and `docs` to each diagnostic. Existing fields are unchanged.
- An unknown first argument that is not an existing path (`korsai chekc`) is reported as an unknown command or path, and unknown rule names list the known rules.
- Linux release bundles are built in `manylinux_2_28` and require glibc 2.28 or newer (Debian 10+, Ubuntu 20.04+, RHEL 8+). Release CI fails if any bundled binary needs a newer `GLIBC_*` symbol and smoke-tests the bundles on AlmaLinux 8, Debian 11/12 and Ubuntu 20.04/22.04.
- `install.sh` resolves the latest release from the `releases/latest` redirect instead of the rate-limited GitHub API, and only replaces a `KORSAI_HOME` that is empty or holds an earlier korsai install (marked with `.korsai-install`); any other directory is left untouched and the install aborts.
- README benchmark numbers from 0.1.0 are withdrawn pending re-measurement with the new harness: they reported finding counts as precision and were not normalized per KLOC.

### Removed

- `korsai` no longer exports `DYLD_LIBRARY_PATH` / `LD_LIBRARY_PATH` to the whole `cargo check` process tree (build scripts, proc-macros, bindgen); the driver finds its libraries through its rpaths.

### Fixed

- `field-leak`: respect Rust's module-scoped privacy for strictly private fields accessed by sibling peers inside the declaring module, treat read-only `&self -> &T` accessors without interior mutability as benign inspection, and classify pure scalar observer methods (`len`, `is_empty`, `capacity`, `contains`, `contains_key`, `is_some`, `is_none`, `is_ok`, `is_err`, `count`) as read-only.
- `module-cycle` and `tangle`: build cycle graphs on behavioral/value dependencies rather than pure type-name signature annotations, ignore split inherent `impl` files (`error.rs` ↔ `fmt.rs`), skip single-module mutually recursive parser/visitor functions and constant tables, and skip static `const` lookup tables paired with a single type.
- `shallow-module`: deduplicate parent modules whose shallow surface comes almost entirely from an already-reported child submodule.
- `long-file`: recognize `// Generated by ...` and `// Code generated ...` headers and exclude block doc comments (`/** ... */`, `/*! ... */`) from line counts.
- `wide-directory`: exclude a directory's own module root file (`mod.rs`, `lib.rs`, `main.rs`) from its sibling member count.
- `time-in-test`: allow single `SystemTime::now().duration_since(UNIX_EPOCH)` unique-ID / temp-dir nonces when no sleep or elapsed-time assertion is present.
- `unwired-code`: skip test-only warnings on transitive `[dev-dependencies]`-only test-support / fixture workspace crates unless suppressed with bare `#[allow(dead_code)]`.
- `unwired-code`: never report items generated outside the workspace (`include!(concat!(env!("OUT_DIR"), ...))`), which had no location, and credit uses made inside an `impl` nested in a function body to the enclosing function.
- `blocking-in-async`: treat `tokio::task::block_in_place`, `actix_web::web::block`, and `blocking::unblock` / `smol::unblock` as offloading.
- `silent-error`: judge `Err` arms on the source (a logging macro compiled out by a feature, or an explaining comment, is not silence); skip discards explained by a comment on the same or previous line that states the intent (`ignore`, `best effort`, `swallow`, `ok if`, `broken pipe`, ...; narrating comments do not count, and `korsai: allow(..)` comments are left to the inline suppressions, which require a reason), cleanup errors dropped before `return Err(..)` or inside error-handler closures, `#[cold]` and error-returning functions, `try_*` control-flow errors (`TryLockError`, `TryReserveError`, `TryRecvError`), and borrowed rest-of-input errors (`&OsStr`); match the ignored error types, channel senders and `flush()` against their real std/Tokio/crossbeam/futures definitions instead of any type with the same name.
- `time-in-test`: a `tokio::time::pause()` outside any item no longer silences every clock in the crate, a pause inside a helper the test calls is recognized, pausing no longer hides `std::thread::sleep`, and `start_paused = true` is read from the attribute's tokens.
- `wide-directory`: skip `src/bin/` and directories whose members are different workspace packages (`crates/` in a monorepo).
- Item identity across targets: a binary, example, test, bench or build script that declares a module with the same path as the library's (`src/bin/tool/util.rs` vs `src/util.rs`) no longer merges with it, which produced false `module-cycle`s and merged dead items. Such a target's items are keyed under a target segment and shown as `app::bin:tool::util::helper` (`bin:`, `example:`, `test:`, `bench:`, `build-script:`); targets that only share files with the library (`#[path]`, `include!`, `mod` compiled twice) or define nothing conflicting keep plain names.
- Impl identity: impl keys include the generic arguments of the trait and of the self type, so `impl Handler<u8> for Svc` and `impl Handler<u16> for Svc` (or `impl Wrap<u8>` and `impl Wrap<u16>`) stay distinct. `single-impl-trait` counts each of them as an implementation and no longer reports a generic trait implemented by one type at several instantiations.
- `unwired-code`: references written inside another workspace package's `macro_rules!` (`common::log_event!` expanding to `$crate::telemetry::emit(..)`) now keep their target alive; they are positioned at the call site and ignored by `module-cycle`, `tangle`, `field-leak` and `shallow-module`.
- `unwired-code`: `dead_code` suppression follows the compiler's effective lint level. Module-level `#![allow(dead_code)]`, `#[cfg_attr(.., allow(dead_code))]`, `allow`/`expect` with a `reason`, and command-line allows count as justified; a bare item-level (or enclosing `impl`) `#[allow(dead_code)]` or `#[expect(dead_code)]` is still reported as suppressed.
- Facts are byte-identical across runs (`derive_used` and test clock grouping were emitted in hash order), and diagnostics are sorted by lint, key, location and message.
- Automatically override unstable `codegen-backend` (e.g. Cranelift in Bevy workspaces) with LLVM for the `dev` and `test` profiles, their build overrides and dependency overrides during `cargo check`, wherever it is configured (`.cargo/config.toml` in any parent directory or `$CARGO_HOME`, or `Cargo.toml` with `cargo-features`), so workspaces using custom dev codegen backends analyze out of the box.
- Add `preserve_rpath` to the generated Homebrew formula so macOS installs do not fail Mach-O dylib ID relocation on bundled `rustc` libraries.
- A crate compiled twice (for the host and for `--target`, or as a build-dependency with other features) no longer has one build's facts overwrite the other's; `korsai` deterministically uses the build for the requested target, then the one with more features.
- A failure to write facts now fails the crate's compilation, so Cargo re-runs the driver next time instead of keeping the crate fresh without facts.
- Linux bundles built on the CI runner's glibc 2.39 could fail to start on older distributions such as Debian 11/12, Ubuntu 20.04/22.04 and RHEL 8 (`version GLIBC_2.3x not found`).
- `install.sh` on Intel Macs now fails with an explicit message when a release has no Intel bundle instead of a bare 404.
- `korsai-driver` in release bundles no longer embeds the build machine's sysroot path; `scripts/package-bundle.sh` now fails on any embedded sysroot path or absolute rpath and prints the bundle size.

## [0.1.0] - 2026-12-13

### Added

- Whole-workspace deterministic Rust linter built on a two-phase `rustc_driver` architecture (`korsai` + `korsai-driver`), producing exact compiler-resolved semantic analysis with byte-identical output and zero LLM calls.
- 12 corpus-validated rules (tuned across 12 real-world Rust repositories) covering architectural hygiene and AI-generated slop:
  - Error discipline: `silent-error`, `stringly-error`.
  - Async & runtime safety: `blocking-in-async`.
  - Dead & over-engineered structure: `unwired-code`, `single-impl-trait`, `shallow-module`.
  - Encapsulation & coupling: `field-leak`, `module-cycle`, `tangle`.
  - Codebase hygiene & tests: `long-file`, `wide-directory`, `time-in-test`.
- CLI and Cargo subcommand (`korsai check`, `cargo korsai`, `korsai setup`) with `--json`, `--ignore`, `--all-features`, `-F`/`--features`, `--no-default-features`, and `--target`, isolating build artifacts under `target/korsai`.
- Relocatable standalone release bundles (embedding the pinned `rustc` runtime with no nightly toolchain required on user machines), POSIX one-line installer (`install.sh`), and Homebrew formula automation (`OneMoreLint/homebrew-tap`).

[unreleased]: https://github.com/OneMoreLint/korsai/compare/v0.6.0...HEAD
[0.6.0]: https://github.com/OneMoreLint/korsai/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/OneMoreLint/korsai/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/OneMoreLint/korsai/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/OneMoreLint/korsai/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/OneMoreLint/korsai/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/OneMoreLint/korsai/releases/tag/v0.1.0
