# Changelog

All notable changes to `korsai` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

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
