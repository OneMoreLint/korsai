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
# macOS (Apple Silicon) & Linux (x86_64 / arm64)
curl -LsSf https://github.com/OneMoreLint/korsai/releases/latest/download/install.sh | sh
```

Or with Homebrew:

```bash
brew install onemorelint/tap/korsai
```

<details>
<summary>Build from source with Cargo</summary>

`korsai-driver` links against `rustc_driver` (`#![feature(rustc_private)]`). [`rust-toolchain.toml`](rust-toolchain.toml) pins the exact nightly toolchain and `rustc-dev` component automatically via `rustup`:

```bash
git clone https://github.com/OneMoreLint/korsai.git
cd korsai
cargo install --path .
```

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
| **Error discipline** | `silent-error` | Production code that silently discards `Result` values (`let _ = <Result>`, `let _x = <Result>` never used, `drop(<Result>)`, `.ok();`, `.unwrap_or[_default]()`, `.unwrap_or_else(\|_\| ...)`, `Err(_) => {}`, `Err(_) => return Ok(..)` / `return Default::default()`, and `if let Ok(..) = <io/parse/network call>` without `else`). |
| | `stringly-error` | Public functions and `async fn`s (including through type aliases) returning `Result<_, String>`, `Result<_, &str>`, or `Result<_, Cow<str>>`. |
| **Async safety** | `blocking-in-async` | Blocking calls (`std::fs::*`, `Path::exists`/`is_file`/`metadata`, `std::io::Read`/`Write` on a `File`, `std::thread::sleep`, `JoinHandle::join`, `mpsc::Receiver::recv`, `Condvar::wait`, `Command::output/status`, `Child::wait`, `TcpStream::connect`, `to_socket_addrs`, `block_on`, `reqwest::blocking`, `ureq`, `rusqlite`, etc.) called directly or **transitively** (cross-crate BFS up to depth 4) from `async fn`, `async {}` / `async \|\| {}`, or functions returning a future built from an `async` block (`-> impl Future`, `-> Pin<Box<dyn Future>>`, `#[async_trait]`), without `spawn_blocking` / `block_in_place` / `thread::spawn`. |
| **Dead & hollow layers** | `unwired-code` | Production functions, types, and constants that production cannot reach from its roots (binary `main`s, FFI/entry points, the exported API of publishable libraries): test-only code, dead clusters that only call each other, bare `#[allow(dead_code)]`, or unwired `pub` items in binaries and `publish = false` crates. Each dead group is reported once, with its members listed. |
| | `single-impl-trait` | Internal or non-publishable traits with 0 production implementations, or 1 production implementation and 0 test doubles. |
| | `shallow-module` | Modules that re-expose a large fraction of their internals instead of hiding complexity behind a narrow interface. |
| **Architecture & state** | `module-cycle` | Circular dependencies between sibling modules within a package. |
| | `tangle` | Strongly connected cycles of tightly coupled types/functions spanning modules or exceeding complexity bounds. |
| | `field-leak` | Struct internals mutated or leaked outside their owning type (directly or through mutating accessors). |
| **Layout** | `wide-directory` | Directories with more than 15 source files/subdirectories (excluding pure test/bench files, `src/bin/`, and directories like `crates/` whose members are different workspace packages). |
| | `long-file` | Non-generated production files exceeding 2,000 non-doc, non-test lines. |
| **Tests** | `time-in-test` | Tests that sleep on the real clock, or assert on an elapsed-time measurement (`assert!(start.elapsed() < ..)`), without a fake/paused clock (`tokio::time::pause` / `start_paused = true`). |

<details>
<summary><strong>When rules stay silent (built-in noise guards)</strong></summary>

- **Publishable libraries:** Reachable public APIs (`effective_visibilities.is_reachable`) in publishable library crates are exempt from closed-world checks (`unwired-code`, `single-impl-trait`).
- **Generated & macro code:** Files marked `@generated` / `do not edit`, external bang-macro items (`peg::parser!`, `thread_local!`), `#[derive(...)]` impls, and `macro_rules!`-expanded items are handled safely — references from `#[derive(Parser)]`, `#[derive(Deserialize)]`, `peg::parser!`, and `thread_local!` still count as live production uses for `unwired-code`.
- **`unwired-code`:** Respects `#[allow(dead_code, reason = "...")]`, `#[cfg(...)]`-gated items, leading `_`-prefixed compile-time assertions, FFI/entry points (`main`, `extern "C"`, `#[no_mangle]`, `#[wasm_bindgen]`, proc macros), and trait impls of reachable types (a live type keeps its fields, variants and trait impls, but not its unused inherent methods). Items generated outside the workspace (`include!(concat!(env!("OUT_DIR"), ...))`) are never reported.
- **`silent-error`:** Ignores `Drop` impls, tests, `saturating_*` methods, `#[cold]` functions and functions returning an error value (error construction), `Infallible`, `fmt::Error`, `TryFromIntError`, `StripPrefixError`, `VarError`, `AccessError` (`LocalKey::try_with`), `try_*` control flow (`TryLockError`, `TryReserveError`, `TryRecvError`), channel `SendError`/`TrySendError` (std, Tokio, crossbeam, futures, async-channel, flume), `binary_search`/`compare_exchange` primitive `Err`, a borrowed rest-of-input `Err` (`&OsStr`, `&[u8]`, `&Path`), `available_parallelism()`, `canonicalize()`, `metadata()`, std/Tokio/futures `flush()`, `stdout`/`stderr` writes, and `serde_json::to_string*(&Value)`. `Err` arms are judged on the source, so a logging macro compiled out by a feature still counts as handling. **Escape hatch:** a comment stating the intent on the same line or the line above (`let _ = self.print(); // Swallow broken pipe errors`), or inside the `Err` arm, marks the discard as deliberate. It must say so: words like `ignore`, `intentional`, `deliberate`, `on purpose`, `best effort`, `swallow`, `don't care`, `ok if`/`fine if`, `can fail`/`may fail`, `harmless`, `nothing to do`, `no-op`, `broken pipe`, `already logged/reported/handled`, or `korsai: allow`; a comment that narrates the code (`// Try to read config`) does not count; so does dropping a cleanup error right before `return Err(..)` or inside `.inspect_err`/`.map_err`/`.or_else`/`.unwrap_or_else`.
- **`blocking-in-async`:** Respects offloading via `tokio::task::spawn_blocking`, `tokio::task::block_in_place`, `Handle::spawn_blocking`, `async_std::task::spawn_blocking`, `actix_web::web::block`, `blocking::unblock` / `smol::unblock`, `std::thread::spawn`, and `rayon::spawn` (including transitive calls inside offloaded closures). `std::sync::Mutex::lock` is not reported. Blocking in `#[tokio::main] async fn main` is still reported, with a "startup code in `main`" note.
- **`field-leak`:** Ignores `#[derive(clap::Parser/Args/Subcommand)]` CLI DTOs, consuming builders (`mut self -> Self`), scalar/fieldless enums, `Option<Scalar>`, derived impls, and standard `get_mut()`/`into_inner()` adapters.
- **`long-file`:** Excludes `///` / `//!` doc-comment lines, top-level inline `#[cfg(test)]` modules, pure test/bench files, and generated files.
- **`time-in-test`:** Ignores zero-duration yields (`Duration::ZERO`), Tokio sleeps on a paused clock (`start_paused = true`, or `tokio::time::pause()` in the test or in a helper it calls; `std::thread::sleep` still counts), and timestamps (`Instant::now()`, `SystemTime::now()`) unless the test asserts on a measurement taken from them.

</details>

---

## Using with coding agents

Drop this line into your `AGENTS.md` or `CLAUDE.md` so agents verify whole-workspace architecture right after `cargo test`:

```markdown
After Rust changes, run `korsai check` and fix all architectural and anti-slop findings.
```

---

## Benchmarks & Corpus Validation

Validated across **12 real-world Rust repositories** — 7 hand-written reference projects (~180 KLOC: `anyhow`, `bytes`, `serde_json`, `fd`, `ripgrep`, `jiff`, `jrsonnet`) vs 5 AI-generated codebases (`StartripAI_claw_code`, `wulawulu_learn-claude-code-rs`, `srothgan_claude-code-rust`, `ultraworkers_claw-code`, `2AMLogic_vibesql`):

| Corpus | Repositories | Architectural (7 rules) | Anti-slop (5 rules) | `blocking-in-async` | `single-impl-trait` | `stringly-error` | `unwired-code` | `silent-error` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| **Reference (GOLD)** | 7 (~180 KLOC) | 66 | **24** | **0** | **0** | **1** | **10** | **13** |
| **AI-generated (SLOP)** | 5 | 510 | **1,138** | **71** | **4** | **130** | **513** | **420** |

- **47.4× signal separation** on the 5 anti-slop rules (**24** findings across 7 gold-standard libraries vs **1,138** across 5 AI-generated repos).
- **0 false positives** across all 7 reference repos for `blocking-in-async`, `single-impl-trait`, and `unwired-code` (`anyhow`: 0, `bytes`: 0, `fd`: 0, `jiff` 70 KLOC: 1 true dead helper, `jrsonnet`: 5/5 true dead `#[allow(dead_code)]` items).
- **Incremental speed:** `fd` 0.6s, `anyhow` 0.9s, `serde_json` 1.4s, `ripgrep` 2.4s, `jrsonnet` 4.9s, `jiff` 8.3s.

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
