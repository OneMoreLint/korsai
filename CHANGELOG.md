# Changelog

All notable changes to `korsai` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `silent-error`: report `let _x = <Result>` when `_x` is never used, `drop(<Result>)`, `Err(_) => return Ok(..)` / `return Default::default()` (success on failure), and `if let Ok(..) = <Result>` without `else` when the error is an I/O, parse, network or database error (except `read_dir`, where a missing directory means nothing to walk), each under its own kind.
- `blocking-in-async`: report `Path::{exists,try_exists,is_file,is_dir,metadata,symlink_metadata,read_dir,read_link,canonicalize}`, `fs::{OpenOptions::open,read_link,hard_link,set_permissions,exists}`, `Child::{wait,wait_with_output}`, `mpsc::Receiver::{recv,recv_timeout}`, `JoinHandle::join`, `Barrier::wait`, `Condvar::wait*`, `ToSocketAddrs::to_socket_addrs`, `futures::executor::block_on`, `tokio::runtime::{Runtime,Handle}::block_on`, `reqwest::blocking`, `ureq` and `rusqlite` calls, and `std::io::{Read,Write,BufRead,Seek}` methods on a `std::fs::File`; treat `async || {}` closures as async, and start the transitive search from functions that return a future built from an `async` block (`-> impl Future`, `-> Pin<Box<dyn Future>>`, `#[async_trait]`).
- `unwired-code`: a bare crate-root `#![allow(dead_code)]` / `#![allow(unused)]` (no `reason`, not through `cfg_attr`) is reported once at the attribute when it hides production-unreferenced items, listing up to 10 of them; the hidden items are not reported one by one.
- Rule profiles: `slop` (`silent-error`, `stringly-error`, `blocking-in-async`, `unwired-code`, `single-impl-trait`, `time-in-test`) and `architecture` (`tangle`, `module-cycle`, `shallow-module`, `field-leak`, `wide-directory`, `long-file`), chosen with `--profile slop|architecture|all` (repeatable or comma-separated), plus `--only <rules>`.
- `korsai.toml` at the workspace root with `profile`, `only`, `ignore`, `exclude_paths` (globs) and per-rule `[rules.<name>] enabled`; command-line flags override it, and unknown keys, rules or profiles are errors.
- Inline suppressions with a required reason: `// korsai: allow(<rule>) — <reason>` on the reported line or the line above, and `//! korsai: allow(<rule>) — <reason>` in a file's header. Suppressions without a reason are ignored with a note; unused suppressions and unknown rule names are reported as notes. The summary counts suppressed findings (`korsai: ok (3 suppressed)`).
- Baselines: `--write-baseline <file>` records line-independent fingerprints of the current findings, and `--baseline <file>` reports only findings that are not in it.
- `--format text|json|sarif` (`--json` stays as an alias). SARIF 2.1.0 output works with GitHub code scanning.
- Per-rule documentation in `docs/rules/`, linked from every finding.

### Changed

- `unwired-code`: decide liveness by reachability from production roots (binary `main`s, entry/FFI items, exported API of publishable libraries, dev-only packages, trait impls of live types) instead of "has one production reference", so dead clusters that only call each other are reported and a used method no longer keeps its type's unused methods alive; each dead group is reported once with its members listed in the notes.
- `time-in-test`: report only real sleeps and timestamps whose elapsed-time measurement is asserted on; plain `now()` calls are no longer reported.
- `blocking-in-async`: name non-`async` subjects accurately ("`x` runs on the async executor", "async code in `x`") and mark blocking in `main` as startup code.
- The command line runs the `slop` profile by default; the architecture rules are opt-in because they fired 44 times on idiomatic designs across `bstr`, `serde_json`, `regex-automata`, `clap_builder` and `jiff`. The library API (`Configuration::default()`) still runs every rule.
- Text output groups findings by file and line and adds `= help:`, `= allow:` and `= docs:` lines; the summary says `1 error` instead of `1 errors`.
- JSON output adds a schema `version`, `suppressed`, `baselined` and `notes` at the top level, and `rule`, `severity`, `profile`, `fingerprint`, `location.column` (`null` for now), `help`, `suppress` and `docs` to each diagnostic. Existing fields are unchanged.
- An unknown first argument that is not an existing path (`korsai chekc`) is reported as an unknown command or path, and unknown rule names list the known rules.

### Fixed

- `field-leak`: respect Rust's module-scoped privacy for strictly private fields accessed by sibling peers inside the declaring module, treat read-only `&self -> &T` accessors without interior mutability as benign inspection, and classify pure scalar observer methods (`len`, `is_empty`, `capacity`, `contains`, `contains_key`, `is_some`, `is_none`, `is_ok`, `is_err`, `count`) as read-only.
- `module-cycle` and `tangle`: build cycle graphs on behavioral/value dependencies rather than pure type-name signature annotations, ignore split inherent `impl` files (`error.rs` ↔ `fmt.rs`), skip single-module mutually recursive parser/visitor functions and constant tables, and skip static `const` lookup tables paired with a single type.
- `shallow-module`: deduplicate parent modules whose shallow surface comes almost entirely from an already-reported child submodule.
- `long-file`: recognize `// Generated by ...` and `// Code generated ...` headers and exclude block doc comments (`/** ... */`, `/*! ... */`) from line counts.
- `wide-directory`: exclude a directory's own module root file (`mod.rs`, `lib.rs`, `main.rs`) from its sibling member count.
- `time-in-test`: allow single `SystemTime::now().duration_since(UNIX_EPOCH)` unique-ID / temp-dir nonces when no sleep or elapsed-time assertion is present.
- `unwired-code`: skip test-only warnings on transitive `[dev-dependencies]`-only test-support / fixture workspace crates unless suppressed with bare `#[allow(dead_code)]`.
- Automatically override unstable `codegen-backend` (e.g. Cranelift in Bevy workspaces) with `CARGO_PROFILE_DEV_CODEGEN_BACKEND=llvm` during `cargo check` so workspaces using custom dev codegen backends analyze out of the box.
- `unwired-code`: never report items generated outside the workspace (`include!(concat!(env!("OUT_DIR"), ...))`), which had no location, and credit uses made inside an `impl` nested in a function body to the enclosing function.
- `blocking-in-async`: treat `tokio::task::block_in_place`, `actix_web::web::block`, and `blocking::unblock` / `smol::unblock` as offloading.
- `silent-error`: judge `Err` arms on the source (a logging macro compiled out by a feature, or an explaining comment, is not silence); skip discards explained by a comment on the same or previous line that states the intent (`ignore`, `best effort`, `swallow`, `ok if`, `broken pipe`, ...; narrating comments do not count, and `korsai: allow(..)` comments are left to the inline suppressions, which require a reason), cleanup errors dropped before `return Err(..)` or inside error-handler closures, `#[cold]` and error-returning functions, `try_*` control-flow errors (`TryLockError`, `TryReserveError`, `TryRecvError`), and borrowed rest-of-input errors (`&OsStr`); match the ignored error types, channel senders and `flush()` against their real std/Tokio/crossbeam/futures definitions instead of any type with the same name.
- `time-in-test`: a `tokio::time::pause()` outside any item no longer silences every clock in the crate, a pause inside a helper the test calls is recognized, pausing no longer hides `std::thread::sleep`, and `start_paused = true` is read from the attribute's tokens.
- `wide-directory`: skip `src/bin/` and directories whose members are different workspace packages (`crates/` in a monorepo).
- Add `preserve_rpath` to the generated Homebrew formula so macOS installs do not fail Mach-O dylib ID relocation on bundled `rustc` libraries.
- Item identity across targets: a binary, example, test, bench or build script that declares a module with the same path as the library's (`src/bin/tool/util.rs` vs `src/util.rs`) no longer merges with it, which produced false `module-cycle`s and merged dead items. Such a target's items are keyed under a target segment and shown as `app::bin:tool::util::helper` (`bin:`, `example:`, `test:`, `bench:`, `build-script:`); targets that only share files with the library (`#[path]`, `include!`, `mod` compiled twice) or define nothing conflicting keep plain names.
- Impl identity: impl keys include the generic arguments of the trait and of the self type, so `impl Handler<u8> for Svc` and `impl Handler<u16> for Svc` (or `impl Wrap<u8>` and `impl Wrap<u16>`) stay distinct. `single-impl-trait` counts each of them as an implementation and no longer reports a generic trait implemented by one type at several instantiations.
- `unwired-code`: references written inside another workspace package's `macro_rules!` (`common::log_event!` expanding to `$crate::telemetry::emit(..)`) now keep their target alive; they are positioned at the call site and ignored by `module-cycle`, `tangle`, `field-leak` and `shallow-module`.
- `unwired-code`: `dead_code` suppression follows the compiler's effective lint level. Module-level `#![allow(dead_code)]`, `#[cfg_attr(.., allow(dead_code))]`, `allow`/`expect` with a `reason`, and command-line allows count as justified; a bare item-level (or enclosing `impl`) `#[allow(dead_code)]` or `#[expect(dead_code)]` is still reported as suppressed.
- Facts are byte-identical across runs (`derive_used` and test clock grouping were emitted in hash order), and diagnostics are sorted by lint, key, location and message.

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

[unreleased]: https://github.com/OneMoreLint/korsai/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/OneMoreLint/korsai/releases/tag/v0.1.0
