# Changelog

All notable changes to `korsai` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `--exclude <package>` (repeatable or comma-separated) leaves workspace packages out of `cargo check` and the analysis; excluded packages need not compile and are treated like external crates.
- `korsai setup --target <triple>` installs the pinned nightly's standard library for another target: via `rustup target add` for rustup installs, or by downloading and checksumming `rust-std` from static.rust-lang.org into a standalone bundle.
- A progress line (`korsai: checking <crate> (<n> units)`) on stderr while Cargo runs, only when stderr is a terminal.
- Rule profiles: `slop` (`silent-error`, `stringly-error`, `blocking-in-async`, `unwired-code`, `single-impl-trait`, `time-in-test`) and `architecture` (`tangle`, `module-cycle`, `shallow-module`, `field-leak`, `wide-directory`, `long-file`), chosen with `--profile slop|architecture|all` (repeatable or comma-separated), plus `--only <rules>`.
- `korsai.toml` at the workspace root with `profile`, `only`, `ignore`, `exclude_paths` (globs) and per-rule `[rules.<name>] enabled`; command-line flags override it, and unknown keys, rules or profiles are errors.
- Inline suppressions with a required reason: `// korsai: allow(<rule>) — <reason>` on the reported line or the line above, and `//! korsai: allow(<rule>) — <reason>` in a file's header. Suppressions without a reason are ignored with a note; unused suppressions and unknown rule names are reported as notes. The summary counts suppressed findings (`korsai: ok (3 suppressed)`).
- Baselines: `--write-baseline <file>` records line-independent fingerprints of the current findings, and `--baseline <file>` reports only findings that are not in it.
- `--format text|json|sarif` (`--json` stays as an alias). SARIF 2.1.0 output works with GitHub code scanning.
- Per-rule documentation in `docs/rules/`, linked from every finding.

### Changed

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
- Automatically override unstable `codegen-backend` (e.g. Cranelift in Bevy workspaces) with LLVM for the `dev` and `test` profiles, their build overrides and dependency overrides during `cargo check`, wherever it is configured (`.cargo/config.toml` in any parent directory or `$CARGO_HOME`, or `Cargo.toml` with `cargo-features`), so workspaces using custom dev codegen backends analyze out of the box.
- Add `preserve_rpath` to the generated Homebrew formula so macOS installs do not fail Mach-O dylib ID relocation on bundled `rustc` libraries.
- A crate compiled twice (for the host and for `--target`, or as a build-dependency with other features) no longer has one build's facts overwrite the other's; `korsai` deterministically uses the build for the requested target, then the one with more features.
- A failure to write facts now fails the crate's compilation, so Cargo re-runs the driver next time instead of keeping the crate fresh without facts.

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
