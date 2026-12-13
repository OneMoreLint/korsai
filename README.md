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
  --> crates/claw-rag-service/src/search.rs:11:14
  = note: call chain: claw_rag_service::search::query_index -> claw_rag_service::db::open_db
  = note: crates/claw-rag-service/src/db.rs:34:5: `std::fs::create_dir_all`

error[single-impl-trait]: trait `runtime::plugin_lifecycle::PluginLifecycle` has no production implementations
  --> crates/runtime/src/plugin_lifecycle.rs:238:11
  = note: remove the unused trait or wire an implementation

error[unwired-code]: `runtime::session_settings::SettingApplicator::apply_global` is only referenced from tests (11 test references)
  --> crates/runtime/src/session_settings.rs:282:12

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

This installs `korsai`, `korsai-driver` and `cargo-korsai`, so `cargo korsai` works too.

If you move the binary or run on a machine without the build-time sysroot, run `korsai setup` once to install the matching pinned nightly toolchain via `rustup`. To analyze for a target other than the host, install its standard library once with `korsai setup --target <triple>`.

</details>

> Your **target workspaces** never need nightly or any `Cargo.toml` changes — `korsai` analyzes any stable Rust workspace in its own isolated cache directory (`target/korsai`).

### 2. Common commands

Point `korsai` at any Cargo workspace (defaults to `.`):

```bash
# Lint the current workspace with the default `slop` profile
korsai check

# Or run as a Cargo subcommand
cargo korsai

# Lint a specific workspace
korsai check path/to/workspace

# Add the opt-in architecture rules, or run everything
korsai check --profile architecture
korsai check --profile all

# Run exactly some rules, or skip some
korsai check --only silent-error,unwired-code
korsai check --ignore silent-error

# Enable features or pick a target triple
korsai check . --all-features
korsai check . -F serde,tokio --target x86_64-unknown-linux-gnu

# Leave workspace packages out of the analysis
korsai check . --exclude fuzz,xtask

# Machine-readable output (`--json` is an alias for `--format json`)
korsai check --format json
korsai check --format sarif > korsai.sarif

# Adopt on existing code: record today's findings, then fail only on new ones
korsai check --write-baseline korsai-baseline.json
korsai check --baseline korsai-baseline.json
```

`korsai` exits with **`0`** when clean, **`1`** when findings are reported, and **`2`** on build or CLI errors — ready for CI and coding-agent verification loops out of the box. The workspace must compile: when it does not, `korsai` prints rustc's errors and exits with `2`. It never modifies the workspace: its build cache and its copy of `Cargo.lock` live in `target/korsai`.

### 3. Configure with `korsai.toml`

Put `korsai.toml` next to the workspace's root `Cargo.toml`. Every key is optional; unknown keys, rules and profiles are errors.

```toml
# Profiles to run: "slop" (the default), "architecture" or "all".
profile = ["slop", "architecture"]

# Or run exactly these rules instead of a profile (not together with `profile`).
# only = ["silent-error", "unwired-code"]

# Rules to skip.
ignore = ["long-file"]

# Drop findings located under these paths (globs relative to the workspace
# root; `*` and `?` match within a path segment, `**` across segments).
exclude_paths = ["crates/legacy", "src/generated/**"]

# Turn single rules on or off on top of the profile.
[rules.tangle]
enabled = false
```

Command-line flags win: `--only` replaces every other selection, `--profile` replaces the file's `profile`/`only`, and `--ignore` adds to `ignore`. The file's `ignore` and `[rules.*]` settings apply on top of a `--profile`.

### 4. Suppress a finding, with a reason

Every finding shows how to silence it. Put the comment on the reported line or on the line above it (attributes and other comments in between are fine):

```rust
// korsai: allow(silent-error) — best-effort cleanup; the temp dir may be gone already
let _ = fs::remove_dir_all(&scratch);
```

`--` or `:` also work as the separator. The reason is required: a suppression without one is ignored, and the finding says why. `//! korsai: allow(<rule>) — <reason>` in a file's header covers the whole file. Suppressed findings are counted in the summary (`korsai: ok (3 suppressed)`), and suppressions that no longer match a finding are listed as notes.

### 5. Adopt gradually with a baseline

`--write-baseline <file>` records the current findings and exits `0`; commit the file. `--baseline <file>` then hides those findings and fails only on new ones (`korsai: 1 error (12 baselined)`). Fingerprints hash the rule and the names involved, not line numbers, so moving code does not invalidate the baseline; fixing a finding simply removes it. Rewrite the baseline when you pay debt down.

### Output formats

- **text** (default): findings grouped by file and sorted by line and column (`file:line:column`, 1-based, at the item's name, the call or the match arm), each with `= note:` evidence, `= help:` fix guidance, the `= allow:` comment to suppress it, and a `= docs:` link.
- **json**: `{"version": 1, "count", "suppressed", "baselined", "notes", "diagnostics": [...]}`. Each diagnostic has `rule` (and the older alias `lint`), `severity`, `profile`, `key`, `fingerprint`, `message`, `location` (`file`, `line`, `column`; 1-based, `column` counts characters), `notes`, `help`, `suppress` and `docs`. Diagnostics are ordered by rule, key, file, line, column and message. Output is byte-identical across runs.
- **sarif**: SARIF 2.1.0 for GitHub code scanning (`github/codeql-action/upload-sarif`), with rule metadata, `helpUri` links, `partialFingerprints`, and `startLine`/`startColumn` regions.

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
2. **Phase 2 — Whole-workspace analysis (`korsai`)**: Merges all crate facts (including production vs `--test` diffs) into a unified workspace graph and runs all 16 rules across crate boundaries.

---

## Rules

All 12 rules were tuned and validated across **12 real-world Rust repositories** (7 hand-crafted reference codebases alongside 5 large AI-generated codebases). Each rule has a page under [`docs/rules/`](docs/rules/) with what it catches, how to fix it, how to suppress it, and its known limitations.

Rules come in two profiles:

- **`slop`** (default): `silent-error`, `stringly-error`, `blocking-in-async`, `unwired-code`, `single-impl-trait`, `time-in-test`, `error-source-erasure`, `detached-fallible-task`, `fake-implementation`, `inert-config-field`. Precise checks for the mistakes coding agents make.
- **`architecture`** (opt-in with `--profile architecture` or `--profile all`): `tangle`, `module-cycle`, `pass-through-layer`, `field-leak`, `wide-directory`, `long-file`, `log-and-swallow`. Design opinions that also fire on idiomatic code: on five gold-standard crates (`bstr`, `serde_json`, `regex-automata`, `clap_builder`, `jiff`; test targets left out, `jiff` with `-F serde`) they report 38 findings, almost all on deliberate designs such as `regex-automata`'s module cycles and `jiff`'s tangle. The `slop` profile reports 5 findings on the same crates: two stale `#[allow(dead_code)]` helpers in `clap_builder` ("Will be used later"), one debatable `let _ = it.try_advance(..).transpose()?` in `regex-automata` that turns a search error into the end of iteration, and two false positives on `regex-automata`'s `let _ = patset.try_insert(..)`, whose capacity error is ignored on purpose.

| Category | Rule (profile) | What it catches |
|---|---|---|
| **Error discipline** | [`silent-error`](docs/rules/silent-error.md) (slop) | Production code that silently discards `Result` values (`let _ = <Result>`, `let _x = <Result>` never used, `drop(<Result>)`, `.ok();`, `.unwrap_or[_default]()`, `.unwrap_or_else(\|_\| ...)`, `Err(_) => {}`, `Err(_) => return Ok(..)` / `return Default::default()`, and `if let Ok(..) = <io/parse/network call>` without `else`). |
| | [`stringly-error`](docs/rules/stringly-error.md) (slop) | Public functions and `async fn`s (including through type aliases) returning `Result<_, String>`, `Result<_, &str>`, or `Result<_, Cow<str>>`. |
| | [`error-source-erasure`](docs/rules/error-source-erasure.md) (slop) | `.map_err(\|e\| ..)` closures, `Err(e)` arms and `if let Err(e)` branches that only use the error as text (`e.to_string()`, `format!("{e}")`, `anyhow!("{e}")`, `bail!("{e}")`, `anyhow::Error::msg`) to build an error type that could have kept it as its source (`anyhow::Error`, `std::io::Error`, `Box<dyn Error>`, a workspace error type with a field holding an error, or a type with a constructor taking the error itself). |
| | [`log-and-swallow`](docs/rules/log-and-swallow.md) (architecture) | Errors handled only by `warn!`/`error!`/`eprintln!` (`log`, `tracing`, std) after which a function returning `Result` goes on as if its main effect had succeeded (returns `Ok(..)`, or falls through or continues with a constant when no other fallible work follows). |
| **Async safety** | [`blocking-in-async`](docs/rules/blocking-in-async.md) (slop) | Blocking calls (`std::fs::*`, `Path::exists`/`is_file`/`metadata`, `std::io::Read`/`Write` on a `File`, `std::thread::sleep`, `JoinHandle::join`, `mpsc::Receiver::recv`, `Condvar::wait`, `Command::output/status`, `Child::wait`, `TcpStream::connect`, `to_socket_addrs`, `block_on`, `reqwest::blocking`, `ureq`, `rusqlite`, etc.) called directly or **transitively** (cross-crate BFS up to depth 4) from `async fn`, `async {}` / `async \|\| {}`, or functions returning a future built from an `async` block (`-> impl Future`, `-> Pin<Box<dyn Future>>`, `#[async_trait]`), without `spawn_blocking` / `block_in_place` / `thread::spawn`. |
| **Dead & hollow layers** | [`unwired-code`](docs/rules/unwired-code.md) (slop) | Production functions, types, and constants that production cannot reach from its roots (binary `main`s, FFI/entry points, the exported API of publishable libraries): test-only code, dead clusters that only call each other, bare `#[allow(dead_code)]`, or unwired `pub` items in binaries and `publish = false` crates. Each dead group is reported once, with its members listed. |
| | [`single-impl-trait`](docs/rules/single-impl-trait.md) (slop) | Internal or non-publishable traits with 0 production implementations, or 1 production implementation and 0 test doubles. |
| | [`inert-config-field`](docs/rules/inert-config-field.md) (slop) | Fields of a clap parser or a `Deserialize` configuration type (loaded through `toml`/`config`/`figment`/`envy`/..., or named `*Config`/`*Settings`/`*Options`/`*Args`/... and loaded any other way, axum and rmcp handler parameters included) that production code loads, but that nothing outside derived impls reads: a knob users can set that does nothing. |
| | [`pass-through-layer`](docs/rules/pass-through-layer.md) (architecture) | Types and modules whose public functions are at least 70% one-call forwarders to one other type, trait or module (`fn get_user(&self, id) { self.repo.get_user(id) }`, `async`/`?`/`.await` and lock guards included; constructors left out). Replaces `shallow-module`. |
| **Architecture & state** | [`module-cycle`](docs/rules/module-cycle.md) (architecture) | Circular dependencies between sibling modules within a package. |
| | [`tangle`](docs/rules/tangle.md) (architecture) | Strongly connected cycles of tightly coupled types/functions spanning modules or exceeding complexity bounds. |
| | [`field-leak`](docs/rules/field-leak.md) (architecture) | Struct internals mutated or leaked outside their owning type (directly or through mutating accessors). |
| **Layout** | [`wide-directory`](docs/rules/wide-directory.md) (architecture) | Directories with more than 15 source files/subdirectories (excluding pure test/bench files, `src/bin/`, and directories like `crates/` whose members are different workspace packages). |
| | [`long-file`](docs/rules/long-file.md) (architecture) | Non-generated production files exceeding 2,000 non-doc, non-test lines. |
| **Tests** | [`time-in-test`](docs/rules/time-in-test.md) (slop) | Tests that sleep on the real clock, or assert on an elapsed-time measurement (`assert!(start.elapsed() < ..)`), without a fake/paused clock (`tokio::time::pause` / `start_paused = true`). |
| **Async safety** | [`detached-fallible-task`](docs/rules/detached-fallible-task.md) (slop) | Tasks and threads spawned with `tokio::spawn`, `spawn_blocking`, `spawn_local`, `std::thread::spawn`, `thread::Builder::spawn`, `async_std::task::spawn` or `.detach()` whose output is a `Result` (judged from the `JoinHandle<T>` type) while the handle is dropped by `;`, `let _ =` or `drop(..)`, or kept in a local (also a local `Vec` or a `collect()`ed one) that nothing awaits, joins, aborts, returns, passes on or stores, so the task's error is never seen. |
| **Dead & hollow layers** | [`fake-implementation`](docs/rules/fake-implementation.md) (slop) | Functions production reaches whose whole body is a constant success value (`Ok(())`, `Ok(vec![])`, `Ok(Default::default())`, `Ok(None)`, `Default::default()`, `true`, `0`, ...) while they ignore their parameters, under a comment that calls it a placeholder ("in a real implementation", "for now", "simulated", `TODO`, ...), which the finding quotes. Types and traits named as no-ops or test doubles (`Noop*`, `Mock*`, `Fake*`, ...), trait defaults and platform `cfg` variants are exempt. |

<details>
<summary><strong>When rules stay silent (built-in noise guards)</strong></summary>

- **Publishable libraries:** Reachable public APIs (`effective_visibilities.is_reachable`) in publishable library crates are exempt from closed-world checks (`unwired-code`, `single-impl-trait`).
- **Generated & macro code:** Files marked `@generated` / `do not edit`, external bang-macro items (`peg::parser!`, `thread_local!`), `#[derive(...)]` impls, and `macro_rules!`-expanded items are handled safely — references from `#[derive(Parser)]`, `#[derive(Deserialize)]`, `peg::parser!`, and `thread_local!` still count as live production uses for `unwired-code`.
- **`unwired-code`:** Respects `#[allow(dead_code, reason = "...")]`, `#[cfg(...)]`-gated items, leading `_`-prefixed compile-time assertions, FFI/entry points (`main`, `extern "C"`, `#[no_mangle]`, `#[wasm_bindgen]`, proc macros), and trait impls of reachable types (a live type keeps its fields, variants and trait impls, but not its unused inherent methods). Items generated outside the workspace (`include!(concat!(env!("OUT_DIR"), ...))`) are never reported.
- **`silent-error`:** Ignores `Drop` impls, tests, `saturating_*` methods, `#[cold]` functions and functions returning an error value (error construction), `Infallible`, `fmt::Error`, `TryFromIntError`, `StripPrefixError`, `VarError`, `AccessError` (`LocalKey::try_with`), `try_*` control flow (`TryLockError`, `TryReserveError`, `TryRecvError`), channel `SendError`/`TrySendError` (std, Tokio, crossbeam, futures, async-channel, flume), `binary_search`/`compare_exchange` primitive `Err`, a borrowed rest-of-input `Err` (`&OsStr`, `&[u8]`, `&Path`), `available_parallelism()`, `canonicalize()`, `metadata()`, std/Tokio/futures `flush()`, `stdout`/`stderr` writes, and `serde_json::to_string*(&Value)`. `Err` arms are judged on the source, so a logging macro compiled out by a feature still counts as handling. **Escape hatch:** a comment stating the intent on the same line or the line above (`let _ = self.print(); // Swallow broken pipe errors`), or inside the `Err` arm, marks the discard as deliberate. It must say so: words like `ignore`, `intentional`, `deliberate`, `on purpose`, `best effort`, `swallow`, `don't care`, `ok if`/`fine if`, `can fail`/`may fail`, `harmless`, `nothing to do`, `no-op`, `broken pipe`, or `already logged/reported/handled`; a comment that narrates the code (`// Try to read config`) does not count, and a `korsai: allow(..)` comment is handled as an inline suppression; so does dropping a cleanup error right before `return Err(..)` or inside `.inspect_err`/`.map_err`/`.or_else`/`.unwrap_or_else`. A discard that logs the error first (`.map_err(|e| warn!(..)).unwrap_or_default()`, `.inspect_err(log).ok();`, `.unwrap_or_else(|_| { warn!(..); x })`) is `log-and-swallow`'s, not this rule's.
- **`blocking-in-async`:** Respects offloading via `tokio::task::spawn_blocking`, `tokio::task::block_in_place`, `Handle::spawn_blocking`, `async_std::task::spawn_blocking`, `actix_web::web::block`, `blocking::unblock` / `smol::unblock`, `std::thread::spawn`, and `rayon::spawn` (including transitive calls inside offloaded closures). `std::sync::Mutex::lock` is not reported. Blocking in `#[tokio::main] async fn main` is still reported, with a "startup code in `main`" note.
- **`field-leak`:** Ignores `#[derive(clap::Parser/Args/Subcommand)]` CLI DTOs, consuming builders (`mut self -> Self`), scalar/fieldless enums, `Option<Scalar>`, derived impls, and standard `get_mut()`/`into_inner()` adapters.
- **`inert-config-field`:** Ignores types exported by libraries that can be published (`publish` names a registry, or crates.io's required `description` and `license` are set), `#[serde(skip)]`/`#[arg(skip)]` and `flatten` fields, fields with `#[allow(dead_code, reason = "...")]`, types that production code serializes but never deserializes (a round trip is judged), and types never loaded in production. Reads only from tests do not count; the finding points to them.
- **`pass-through-layer`:** Ignores trait impls, `Deref`/`DerefMut` adapters, one-field tuple newtypes exposing a subset of a larger API, a publishable library's public facade over internal functions, layers with fewer than 3 public functions besides constructors, private forwarders, FFI and macro-generated functions.
- **`long-file`:** Excludes `///` / `//!` doc-comment lines, top-level inline `#[cfg(test)]` modules, pure test/bench files, and generated files.
- **`log-and-swallow`:** Ignores functions and closures that do not return `Result` (`Option` has no room for the error; `Drop`, callbacks, spawned tasks, `main` returning `()`/`ExitCode`), branches inside loops (skip-and-continue, retries, event loops), `continue`/`break`, logging followed by `return Err`/`?`/`exit`/`panic!` or any other statement, fallbacks after a success arm that returns early, failures returned as data (`Ok((None, Err(why)))`), `debug!`/`info!`/`trace!` levels, error types that are not `std::error::Error` (`&str` reasons), the error types and calls `silent-error` treats as benign, any comment in the branch or on the line above it (inside the function), and a doc comment that says what a failure does. A branch that falls through or continues with a stand-in value is reported only when the call is the function's main effect: not inside an `if` branch or `match` arm, and followed by no other `?` or call returning `Result`. It never reports a site `silent-error` reports.
- **`error-source-erasure`:** Ignores `map_err(|_| ..)`, conversions that pass the error itself on (`AppError::Io(e)`, `anyhow!(e)`, `e.into()`), `Err` branches that build no `Err(..)` from the text, `String`/text-only targets and foreign error types built only from a message (`serde::de::Error::custom`, `PyErr`, `JsValue`), sources that are no `std::error::Error` or not `Send + Sync + 'static` (only their text can travel), `{e:#}` of an `anyhow::Error`, text passed through a function before it becomes the error (`redact(&e.to_string())`), and an intent comment.
- **`time-in-test`:** Ignores zero-duration yields (`Duration::ZERO`), Tokio sleeps on a paused clock (`start_paused = true`, or `tokio::time::pause()` in the test or in a helper it calls; `std::thread::sleep` still counts), and timestamps (`Instant::now()`, `SystemTime::now()`) unless the test asserts on a measurement taken from them.

</details>

---

## Using with coding agents

Drop this into your `AGENTS.md` or `CLAUDE.md` so agents check the whole workspace right after `cargo test`:

```markdown
After Rust changes, run `korsai check --format json` and fix every finding.
Each finding has `help` (how to fix it) and `docs` (the rule's page).
Do not suppress a finding unless it is a deliberate exception; then add
`// korsai: allow(<rule>) — <reason>` on the reported line with a real reason.
```

- **JSON in the loop.** `--format json` gives one object per finding with the file, line, rule, fix guidance and a stable `fingerprint`, so an agent can fix, rerun and compare without parsing text. Exit code `1` means there is work left.
- **Suppressions need a reason.** An agent cannot silence a finding with a bare comment: a suppression without a reason is ignored and the finding stays, with a note explaining why. Reviewers can grep `korsai: allow` to audit every exception and its justification.
- **Baselines for existing code.** Commit a baseline (`--write-baseline`) so agents are held to "no new findings" from day one, without first fixing the backlog.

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

| Corpus | Repositories | KLOC | Findings / KLOC (`slop` profile) | Findings / KLOC (`architecture` profile) | Labeled precision per rule |
|---|---:|---:|---:|---:|---|
| **Gold** | 14 | to be re-measured | to be re-measured | to be re-measured | to be re-measured |
| **Slop** | 5 | to be re-measured | to be re-measured | to be re-measured | to be re-measured |

Each published number will name the korsai version and manifest commit it was measured with. Timings will be re-measured the same way.

---

## Development

`korsai` dogfoods itself (`korsai check .` must output `korsai: no findings`) with `unsafe_code = "forbid"`, rustfmt and pedantic Clippy. `just check` runs what CI runs: `cargo fmt --check`, Clippy, the tests, and korsai built from the checkout checking the checkout in both profiles:

```bash
just check

# Build a standalone relocatable release tarball locally
scripts/package-bundle.sh dist
```
