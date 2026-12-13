<p align="center">
  <img src="assets/banner.png" alt="korsai (釵) — Cut AI slop at the core." width="760" />
</p>

<p align="center">
  <strong>Deterministic Rust linter against AI slop — whole-workspace semantic analysis via <code>rustc_driver</code> for coding agents and teams.</strong>
</p>

<p align="center">
  <a href="#install--usage">Install &amp; Usage</a> &nbsp;·&nbsp;
  <a href="#why-korsai">Why korsai?</a> &nbsp;·&nbsp;
  <a href="#rules">Rules (12)</a> &nbsp;·&nbsp;
  <a href="#using-with-coding-agents">Coding Agents</a> &nbsp;·&nbsp;
  <a href="#benchmarks--corpus-validation">Benchmarks</a> &nbsp;·&nbsp;
  <a href="#development">Development</a>
</p>

---

Coding agents routinely write Rust that passes `cargo check`, Clippy, and unit tests while quietly accumulating structural slop: unwired subsystems kept alive only by tests or bare `#[allow(dead_code)]`, blocking filesystem/process calls buried inside `async fn` call chains, `Result<_, String>` leaking across crate boundaries, silently swallowed `Result` errors, single-implementation traits with no mocks, module cycles, leaked struct internals, and flaky test clocks.

`korsai` catches that whole-workspace slop **deterministically** using a two-phase **`rustc_driver`** architecture — exact compiler types, full macro/trait resolution, zero LLM-as-a-judge, byte-identical output on every run.

```text
error[blocking-in-async]: async `claw_rag_service::search::query_index` transitively calls blocking operations: `std::fs::create_dir_all`
  --> crates/claw-rag-service/src/search.rs:11:1
  = note: call chain: claw_rag_service::search::query_index -> claw_rag_service::db::open_db
  = note: crates/claw-rag-service/src/db.rs:34:1: `std::fs::create_dir_all`

error[single-impl-trait]: trait `runtime::plugin_lifecycle::PluginLifecycle` has no production implementations
  --> crates/runtime/src/plugin_lifecycle.rs:238:1
  = note: remove the unused trait or wire an implementation

error[unwired-code]: `runtime::session_settings::SettingApplicator::apply_global` is only referenced from tests (11 test references)
  --> crates/runtime/src/session_settings.rs:282:1

korsai: 3 errors
```

---

## Install & Usage

### 1. Standalone install (recommended — no nightly toolchain needed)

Prebuilt bundles include the pinned `rustc` runtime inside `korsai`'s private install prefix — you do **not** need nightly Rust or `rustup` configured:

```bash
# macOS (Apple Silicon & Intel) & Linux (x86_64 / arm64)
curl -LsSf https://github.com/OneMoreLint/korsai/releases/latest/download/install.sh | sh
```

Or with Homebrew:

```bash
brew install onemorelint/tap/korsai
```

Both put `korsai` and a `cargo-korsai` link on your `PATH`, so `cargo korsai` works too.

- **Platforms:** macOS 11+ on Apple Silicon and Intel (Intel bundles ship from the release after 0.1.0), and Linux x86_64 / arm64 with **glibc 2.28 or newer** (Debian 10+, Ubuntu 20.04+, RHEL/Alma/Rocky 8+, Amazon Linux 2023). Linux bundles are built on glibc 2.28, and CI fails the build if any binary needs a newer `GLIBC_*` symbol. musl (Alpine) is not supported.
- **Pin a version:** `KORSAI_VERSION=v0.1.0`. Without it, the installer follows the `releases/latest` redirect and does not call the GitHub API, so shared CI runners do not hit its rate limit.
- **Install location:** `KORSAI_HOME` (default `~/.local/share/korsai`) and `KORSAI_BIN_DIR` (default `~/.local/bin`). The installer only replaces a `KORSAI_HOME` that is empty or holds an earlier korsai install (it writes a `.korsai-install` marker). It refuses any other directory, so `KORSAI_HOME=$HOME/.local` aborts instead of wiping it.
- **Requirements:** `curl` or `wget`, `tar`, and `sha256sum` or `shasum`. The installer prints the installed `korsai --version` when it finishes.

<details>
<summary>Build from source with Cargo</summary>

`korsai-driver` links against `rustc_driver` (`#![feature(rustc_private)]`). [`rust-toolchain.toml`](rust-toolchain.toml) pins the exact nightly toolchain and `rustc-dev` component automatically via `rustup`:

```bash
git clone https://github.com/OneMoreLint/korsai.git
cd korsai
cargo install --path .
```

`cargo install` does not create the `cargo-korsai` link. To use `cargo korsai` with a source install, add it yourself: `ln -s "$(command -v korsai)" ~/.cargo/bin/cargo-korsai`.

If you move the binary or run on a machine without the build-time sysroot, run `korsai setup` once to install the matching pinned nightly toolchain via `rustup`.

</details>

> Your **target workspaces** never need nightly or any `Cargo.toml` changes — `korsai` analyzes any stable Rust workspace in its own isolated cache directory (`target/korsai`).

### 2. Common commands

Point `korsai` at any Cargo workspace (defaults to `.`):

```bash
# Lint the current workspace
korsai check

# Or run as a Cargo subcommand
cargo korsai

# Lint a specific workspace
korsai check path/to/workspace

# Skip specific rules
korsai check . --ignore silent-error,long-file

# Enable features or pick a target triple
korsai check . --all-features
korsai check . -F serde,tokio --target x86_64-unknown-linux-gnu

# Machine-readable JSON output
korsai check . --json
```

`korsai` exits with **`0`** when clean, **`1`** when findings are reported, and **`2`** on build or CLI errors — ready for CI and coding-agent verification loops out of the box.

---

## Why *korsai*?

**korsai** (*釵*) — **kor** (core) + **rs** (Rust) + **sai** (steel twin-pronged blade) + **ai** (cuts AI slop at the core). It is the Rust sibling of [`tsuka`](https://github.com/OneMoreLint/tsuka) (our TypeScript linter in the [`OneMoreLint`](https://github.com/OneMoreLint) family).

Good Rust workspaces have deep crates, tight encapsulation, explicit error handling, and clean async boundaries. Under fast iteration and coding agents, workspaces rot from the inside even when every crate compiles cleanly:

- dead subsystems tested in isolation and never wired into production,
- `std::fs::*` or synchronous I/O called directly or transitively from `async fn`,
- internal `pub fn -> Result<_, String>` erasing structured error types,
- traits invented for a single concrete struct with zero test doubles,
- errors silently discarded with `let _ = ...` or `.unwrap_or_default()`,
- circular module dependencies and leaked private fields.

### How it fits your stack

| Tool | What it owns |
|---|---|
| **`rustc`** | Soundness, borrow checking, local unused warnings |
| **Clippy** | Per-crate idioms, style, and local correctness lints |
| **`cargo-machete` / `cargo-shear`** | Unused `Cargo.toml` dependencies |
| **`korsai`** | Whole-workspace architecture, cross-crate dead/unwired code, transitive blocking in async, stringly/silent errors, single-impl traits, state leaks, and flaky test clocks |

### Architecture (two-phase `rustc_driver`)

1. **Phase 1 — Per-crate extraction (`korsai-driver`)**: Invoked via `RUSTC_WORKSPACE_WRAPPER` during `cargo check --workspace --all-targets --keep-going --target-dir target/korsai`. External crates.io dependencies compile normally and stay cached; workspace crates emit resolved semantic facts from `TyCtxt` / HIR to `target/korsai/facts/`.
2. **Phase 2 — Whole-workspace analysis (`korsai`)**: Merges all crate facts (including production vs `--test` diffs) into a unified workspace graph and runs all 12 rules across crate boundaries.

---

## Rules

All 12 rules were tuned and validated across **12 real-world Rust repositories** (7 hand-crafted reference codebases alongside 5 large AI-generated codebases).

| Category | Rule | What it catches |
|---|---|---|
| **Error discipline** | `silent-error` | Production code that silently discards `Result` values (`let _ = <Result>`, `.ok();`, `.unwrap_or[_default]()`, `.unwrap_or_else(\|_\| ...)`, `Err(_) => {}`). |
| | `stringly-error` | Public functions and `async fn`s (including through type aliases) returning `Result<_, String>`, `Result<_, &str>`, or `Result<_, Cow<str>>`. |
| **Async safety** | `blocking-in-async` | Blocking stdlib calls (`std::fs::*`, `std::thread::sleep`, `Command::output/status`, `TcpStream::connect`, etc.) called directly or **transitively** (cross-crate BFS up to depth 4) from `async fn` / `async {}` without `spawn_blocking` / `thread::spawn`. |
| **Dead & hollow layers** | `unwired-code` | Production functions, types, and constants with zero production callers (test-only code, bare `#[allow(dead_code)]`, or unwired `pub` items in binaries and `publish = false` crates). |
| | `single-impl-trait` | Internal or non-publishable traits with 0 production implementations, or 1 production implementation and 0 test doubles. |
| | `shallow-module` | Modules that re-expose a large fraction of their internals instead of hiding complexity behind a narrow interface. |
| **Architecture & state** | `module-cycle` | Circular dependencies between sibling modules within a package. |
| | `tangle` | Strongly connected cycles of tightly coupled types/functions spanning modules or exceeding complexity bounds. |
| | `field-leak` | Struct internals mutated or leaked outside their owning type (directly or through mutating accessors). |
| **Layout** | `wide-directory` | Directories with more than 15 source files/subdirectories (excluding pure test/bench files). |
| | `long-file` | Non-generated production files exceeding 2,000 non-doc, non-test lines. |
| **Tests** | `time-in-test` | Tests relying on real wall-clock sleeps or elapsed-time measurements without fake/paused clocks (`tokio::time::pause` / `start_paused = true`). |

<details>
<summary><strong>When rules stay silent (built-in noise guards)</strong></summary>

- **Publishable libraries:** Reachable public APIs (`effective_visibilities.is_reachable`) in publishable library crates are exempt from closed-world checks (`unwired-code`, `single-impl-trait`).
- **Generated & macro code:** Files marked `@generated` / `do not edit`, external bang-macro items (`peg::parser!`, `thread_local!`), `#[derive(...)]` impls, and `macro_rules!`-expanded items are handled safely — references from `#[derive(Parser)]`, `#[derive(Deserialize)]`, `peg::parser!`, and `thread_local!` still count as live production uses for `unwired-code`.
- **`unwired-code`:** Respects `#[allow(dead_code, reason = "...")]`, `#[cfg(...)]`-gated items, leading `_`-prefixed compile-time assertions, FFI/entry points (`main`, `extern "C"`, `#[no_mangle]`, `#[wasm_bindgen]`, proc macros), and trait impls.
- **`silent-error`:** Ignores `Drop` impls, tests, `saturating_*` methods, `Infallible`, `fmt::Error`, `TryFromIntError`, `StripPrefixError`, `VarError`, `AccessError` (`LocalKey::try_with`), `SendError`/`TrySendError`, `binary_search`/`compare_exchange` primitive `Err`, `available_parallelism()`, `canonicalize()`, `metadata()`, `flush()`/`stdout`/`stderr`, and `serde_json::to_string*(&Value)`.
- **`blocking-in-async`:** Respects offloading via `tokio::task::spawn_blocking`, `Handle::spawn_blocking`, `async_std::task::spawn_blocking`, `std::thread::spawn`, and `rayon::spawn` (including transitive calls inside offloaded closures).
- **`field-leak`:** Ignores `#[derive(clap::Parser/Args/Subcommand)]` CLI DTOs, consuming builders (`mut self -> Self`), scalar/fieldless enums, `Option<Scalar>`, derived impls, and standard `get_mut()`/`into_inner()` adapters.
- **`long-file`:** Excludes `///` / `//!` doc-comment lines, top-level inline `#[cfg(test)]` modules, pure test/bench files, and generated files.
- **`time-in-test`:** Ignores zero-duration yields (`Duration::ZERO`), paused Tokio clocks, and single deterministic `Instant::now()` anchors with no `sleep` and no `.elapsed()`.

</details>

---

## Using with coding agents

Drop this line into your `AGENTS.md` or `CLAUDE.md` so agents verify whole-workspace architecture right after `cargo test`:

```markdown
After Rust changes, run `korsai check` and fix all architectural and anti-slop findings.
```

---

## Benchmarks & Corpus Validation

> **To be re-measured.** The gold-vs-slop table published with 0.1.0 is withdrawn. It reported raw finding counts as if they were precision ("0 false positives" on libraries whose public APIs the closed-world rules exempt by construction). Its "47.4× separation" was a ratio of raw counts, not normalized per KLOC. Its `unwired-code` total (10) did not match its own per-repo breakdown (6). It recorded no commits. [docs/benchmarks.md](docs/benchmarks.md) explains each problem.

Numbers in this section will come from a reproducible harness:

- **Corpus** ([`scripts/corpus/manifest.csv`](scripts/corpus/manifest.csv)), pinned to exact commits.
  - **Gold** covers libraries (`anyhow`, `bytes`, `serde_json`, `bstr`, `jiff`) and applications with unpublished crates and async code (`fd`, `ripgrep`, `jrsonnet`, `uv`, `nushell`, `helix`, `atuin`, `lemmy`, `vector`), where the closed-world rules actually apply.
  - **Slop** is the five AI-generated repositories used for 0.1.0 (`StartripAI/claw_code`, `wulawulu/learn-claude-code-rs`, `srothgan/claude-code-rust`, `ultraworkers/claw-code`, `2AMLogic/vibesql`).
- **Measurement** (`scripts/corpus/corpus.py run`) records per-rule finding counts, Rust KLOC, findings per KLOC, wall time, and how many workspace packages are `publish = false`.
- **Precision** (`scripts/corpus/corpus.py precision`) comes from human labels (`TP` / `FP` / `unsure`, two annotators per sampled rule). It is reported per rule with a 95% Wilson interval and the share of findings labeled.
- **Nightly**: [`.github/workflows/corpus.yml`](.github/workflows/corpus.yml) re-runs a small subset and publishes the tables as a build artifact.

| Corpus | Repositories | KLOC | Findings / KLOC (anti-slop) | Findings / KLOC (architectural) | Labeled precision per rule |
|---|---:|---:|---:|---:|---|
| **Gold** | 14 | to be re-measured | to be re-measured | to be re-measured | to be re-measured |
| **Slop** | 5 | to be re-measured | to be re-measured | to be re-measured | to be re-measured |

Each published number will name the korsai version and manifest commit it was measured with. Timings will be re-measured the same way.

---

## Development

`korsai` dogfoods itself (`korsai check .` must output `korsai: ok`) with `unsafe_code = "forbid"` and pedantic Clippy:

```bash
cargo clippy --all-targets -- -D warnings -W clippy::pedantic
cargo test
cargo run --release --bin korsai -- check .

# Build a standalone relocatable release tarball locally
scripts/package-bundle.sh dist
```
