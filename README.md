<p align="center">
  <img src="assets/banner.png" alt="korsai (釵) — Cut AI slop at the core." width="760" />
</p>

<p align="center">
  <strong>Deterministic Rust linter against AI slop — whole-workspace semantic analysis via <code>rustc_driver</code> for coding agents and teams.</strong>
</p>

<p align="center">
  <a href="https://github.com/OneMoreLint/korsai/releases/latest"><img src="https://img.shields.io/github/v/release/OneMoreLint/korsai" alt="Latest release"></a>
  <a href="https://github.com/OneMoreLint/korsai/actions/workflows/ci.yml"><img src="https://github.com/OneMoreLint/korsai/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="#install--usage"><img src="https://img.shields.io/badge/prebuilt-macOS%20%7C%20Linux-2f81f7" alt="Prebuilt for macOS and Linux"></a>
  <a href="#using-with-coding-agents"><img src="https://img.shields.io/badge/agent%20plugin-Claude%20Code%20%7C%20Codex%20%7C%20Antigravity-8a63d2" alt="Agent plugin for Claude Code, Codex and Antigravity"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#install--usage">Install &amp; Usage</a> &nbsp;·&nbsp;
  <a href="#why-korsai">Why korsai?</a> &nbsp;·&nbsp;
  <a href="#rules">Rules (29)</a> &nbsp;·&nbsp;
  <a href="#using-with-coding-agents">Coding Agents</a> &nbsp;·&nbsp;
  <a href="#benchmarks--corpus-validation">Benchmarks</a> &nbsp;·&nbsp;
  <a href="#development">Development</a>
</p>

---

Coding agents routinely write Rust that passes `cargo check`, Clippy, and unit tests while quietly accumulating structural slop: unwired subsystems kept alive only by tests or bare `#[allow(dead_code)]`, blocking filesystem/process calls buried inside `async fn` call chains, `Result<_, String>` leaking across crate boundaries, silently swallowed `Result` errors, single-implementation traits with no mocks, module cycles, leaked struct internals, and flaky test clocks.

`korsai` catches that whole-workspace slop **deterministically** using a two-phase **`rustc_driver`** architecture — exact compiler types, full macro/trait resolution, zero LLM-as-a-judge, byte-identical output on every run.

```text
error[blocking-in-async]: `prec_async::boxed_transitive` runs on the async executor and transitively calls blocking operations: `std::fs::read`
  --> src/main.rs:21:4
   |
21 | fn boxed_transitive(p: String) -> Pin<Box<dyn Future<Output = usize> + Send>> {
   |    ^^^^^^^^^^^^^^^^
   = evidence: call chain: prec_async::boxed_transitive -> prec_async::read_config
   = evidence: src/main.rs:18:5: `std::fs::read`
   = fix: call `prec_async::read_config` through `tokio::task::spawn_blocking` from `prec_async::boxed_transitive`; or make `prec_async::read_config` async and, in it, use the async versions (`std::fs::read` → `tokio::fs::read`) or move the blocking calls into `tokio::task::spawn_blocking`
   = legit if: the calls cannot block for long, such as reading a small local file, or this code runs on a thread set aside for blocking work; then add `// korsai-ignore[blocking-in-async]: <reason>`

error[fake-implementation]: `stub_fake::send_email` ignores `to`, `subject`, `body` and always returns `Ok(())`
  --> src/main.rs:55:8
   |
55 | pub fn send_email(to: &str, subject: &str, body: &str) -> Result<(), AppError> {
   |        ^^^^^^^^^^
   = evidence: its comment calls it a placeholder: "In a real implementation, this would talk to the SMTP relay."
   = fix: implement `stub_fake::send_email` so that it uses `to`, `subject` and `body`; until then, make the placeholder fail loudly with `todo!()` or an error
   = legit if: returning `Ok(())` is the intended behavior, such as a deliberate no-op; then reword the comment to say so instead of calling it a placeholder
```

---

## Install & Usage

> Writing code with an AI agent? Install the [OneMoreLint agent plugin](#agent-plugin) and run `/onemorelint:setup`: it sets korsai up for you, and the agent then fixes what korsai finds after every change.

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

On Windows, download `korsai-<version>-x86_64-pc-windows-msvc.zip` from the [latest release](https://github.com/OneMoreLint/korsai/releases/latest), unpack it anywhere and put its `bin\` on your `PATH`:

```powershell
$v = "X.Y.Z"  # the version you downloaded
Expand-Archive "korsai-$v-x86_64-pc-windows-msvc.zip" $env:LOCALAPPDATA
$bin = "$env:LOCALAPPDATA\korsai-$v-x86_64-pc-windows-msvc\bin"
[Environment]::SetEnvironmentVariable("Path", "$bin;" + [Environment]::GetEnvironmentVariable("Path", "User"), "User")
```

`bin\` holds `korsai.exe`, `cargo-korsai.exe` and the compiler it runs; keep the folder together.

- **Platforms:** macOS 11+ on Apple Silicon and Intel (Intel bundles ship from the release after 0.1.0), and Linux x86_64 / arm64 with **glibc 2.28 or newer** (Debian 10+, Ubuntu 20.04+, RHEL/Alma/Rocky 8+, Amazon Linux 2023). Linux bundles are built on glibc 2.28, and CI fails the build if any binary needs a newer `GLIBC_*` symbol. musl (Alpine) is not supported. Windows 10+ on x86_64 with the MSVC build tools (`link.exe`), which Rust needs there anyway to build build scripts and proc-macros. `korsai setup --target <triple>` on Windows needs `sha256sum` and a `tar` that reads `.tar.xz`, as Git Bash has.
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
# Lint the current workspace with every rule
korsai check

# Or run as a Cargo subcommand
cargo korsai

# Lint a specific workspace
korsai check path/to/workspace

# Run only the precise `slop` rules, or only the architecture rules
korsai check --profile slop
korsai check --profile architecture

# Run exactly some rules, or skip some
korsai check --only silent-error,unwired-code
korsai check --ignore silent-error

# Enable features or pick a target triple
korsai check . --all-features
korsai check . -F serde,tokio --target x86_64-unknown-linux-gnu

# Leave workspace packages out of the analysis
korsai check . --exclude fuzz

# Machine-readable output (`--json` is an alias for `--format json`)
korsai check --format json
korsai check --format sarif > korsai.sarif

# Adopt on existing code: record today's findings, then fail only on new ones
korsai check --write-baseline korsai-baseline.json
korsai check --baseline korsai-baseline.json

# Make the changes korsai can make by itself, then count what is left
korsai fix
korsai fix --only pub-without-workspace-user --dry-run
```

`korsai` exits with **`0`** when clean, **`1`** when findings are reported, and **`2`** on build or CLI errors — ready for CI and coding-agent verification loops out of the box. The workspace must compile: when it does not, `korsai` prints rustc's errors and exits with `2`. `korsai check` never modifies the workspace (only `korsai fix` does): its build cache and its copy of `Cargo.lock` live in `target/korsai`.

### 3. Configure in `Cargo.toml`

Settings go in the workspace's root `Cargo.toml`, under `[workspace.metadata.korsai]` (`[package.metadata.korsai]` in a single package without `[workspace]`); Cargo leaves the table alone. Every key is optional; unknown keys, rules and profiles are errors.

```toml
[workspace.metadata.korsai]
# Profiles to run: "slop", "architecture" or "all" (the default).
profile = "slop"

# Or run exactly these rules instead of a profile (not together with `profile`).
# only = ["silent-error", "unwired-code"]

# Rules to skip.
ignore = ["long-file"]

# Drop findings located under these paths (globs relative to the workspace
# root; `*` and `?` match within a path segment, `**` across segments).
exclude_paths = ["crates/legacy", "src/generated/**"]

# The workspace's `xtask` package is excluded the same way without being
# listed: it holds the workspace's own build scripts. It is still analyzed, so
# what only it uses counts as used. Report its findings too:
# include_xtask = true

# Generated files, same globs. Findings located in them are dropped, and so is an
# `impl-away-from-type` finding for a hand-written `impl` of a type declared in one.
# Dropped findings are out of scope: they are not counted as suppressed.
generated = ["**/registry_keys.rs"]

# Turn single rules on or off on top of the profile.
[workspace.metadata.korsai.rules.tangle]
enabled = false

# Options of one rule; a rule's page under docs/rules/ lists them.
[workspace.metadata.korsai.rules.single-impl-trait]
count_test_impls = false
```

Command-line flags win: `--only` replaces every other selection, `--profile` replaces the settings' `profile`/`only`, and `--ignore` adds to `ignore`. The settings' `ignore` and `rules` tables apply on top of a `--profile`.

#### Crate models

`korsai` embeds built-in declarative TOML models (`models/*.toml`) for major Rust ecosystem crates (`tokio`, `async-std`, `smol`, `futures`, `reqwest`, `hyper`, `axum`, `actix`, `tonic`, `sqlx`, `rusqlite`, `diesel`, `redis`, `chrono`, `time`, `jiff`, `quanta`, `hmac`, `rustls`, `bytes`, `bstr`, `smallvec`, `serde_json`, `alloy`, `anyhow`, `eyre`, `tracing`, `log`, `clap`, and more). They activate automatically when the crate and matching semver range are resolved in `Cargo.lock`.

You can disable built-in presets, load extra model files, or declare project-local rules inline in `korsai.toml` or `[workspace.metadata.korsai]`:

```toml
# Opt out of specific built-in crate presets (crate or pack name).
disable_models = ["hmac"]

# Load additional TOML model files (paths relative to the workspace root).
models = ["tools/korsai-models.toml"]

# Or declare project-local rules inline (use `[models] files = [...]` to combine with files).
[models.panics]
infallible = ["my_crate::always_ok"]
len_methods = ["my_crate::Buf::len"]
slice_types = ["my_crate::Buf"]

[models.silent_error]
normal_err = ["my_crate::close"]
normal_err_types = ["my_crate::AlreadyClosed"]
optional_api = ["my_crate::try_lookup"]

[models.time_in_test]
clocks = ["my_crate::Clock"]
sleep = ["my_crate::sleep_ms"]
now = ["my_crate::Clock::now"]
real_io = ["my_crate::HttpClient::send"]

[models.blocking]
calls = ["my_crate::sync_rpc"]
```

Editing `korsai.toml`, custom model files, or resolved dependency versions automatically invalidates cached facts.

### 4. Suppress a finding, with a reason

When the `legit if:` line of a finding applies, keep the code and say why in a comment:

```rust
// korsai-ignore[silent-error]: best-effort cleanup; the temp dir may be gone already
let _ = fs::remove_dir_all(&scratch);

let port = env_port().unwrap_or(8080); // korsai-ignore[silent-error]: a bad PORT falls back on purpose
```

The comment covers the next line of code (past blank lines, other comments and attribute lines, down to the item), or its own line when it follows code. `// korsai-ignore-file[<rule>]: <reason>` covers the whole file, and one comment can name several rules: `korsai-ignore[silent-error, blocking-in-async]`. The reason is required. korsai ignores a comment without one, with an unknown rule or with no rule, and prints a note. It also notes a comment that silences nothing while its rule runs, so stale suppressions do not pile up. Notes never change the exit code. Suppressed findings are counted in the summary (`korsai: no findings (3 suppressed)`).

The older `// korsai: allow(<rule>) — <reason>`, and `//! korsai: allow(<rule>) — <reason>` in a file's header, still work; each use adds a note naming the new form.

### 5. Let `korsai fix` make the mechanical changes

`korsai fix` runs the selected rules (the same `--only`, `--ignore`, `--profile` and settings as `check`) and makes the changes their findings ask for where the change is mechanical:

- `pub-without-workspace-user`: `pub` becomes `pub(crate)`;
- `accessor-beside-pub-field`: the field loses its `pub`, the accessor stays;
- `unwired-code`: code that nothing references, not even a test, goes with its doc comment and attributes, and a type with its `impl` blocks;
- `shim-reexport`: the `pub use` goes, and the imports through it name the item's own crate;
- `synonym-function`: of getters that read one field the same way, one stays (an exported one, else the one named after the field, else the most called); the others go and their callers call it.

It edits only those words and lines, then builds the workspace. A change that breaks the build goes back, alone: korsai bisects the changes until the rest build. The build runs for this machine's platform and the features korsai checks with, so korsai also leaves alone a change to a name that code under `#[cfg(...)]` (other than `cfg(test)`) mentions, and lists it: only a build where that code compiles can tell. When `cargo fmt --check` passed before, it runs `cargo fmt` after. It ends with what it fixed, what it left alone and why, and the findings left for a person, by rule. On a workspace of 19 crates:

```text
korsai: fixed 102 findings
     98  pub-without-workspace-user
      3  unwired-code
      1  shim-reexport
korsai: left 17 fixable findings as they were: the fix broke the build
  crates/proto/src/input.rs:48:12: accessor-beside-pub-field `proto::input::Input::event`
  ...
korsai: left 21 fixable findings as they were: the code is not in a shape korsai can edit, or another fix changes the same lines
  ...
korsai: left 79 fixable findings as they were: code that `#[cfg]` leaves out of this build mentions their names, so only a build with that platform or feature can tell
  crates/platform/src/socket.rs:219:7: unwired-code `platform::socket::PROBE_AFTER`
  ...
korsai: formatted the fixed code with cargo fmt
korsai: 851 findings left that korsai could not fix by itself; `korsai check` lists them
    320  panic-reachable-from-pub
    147  silent-error
    ...
```

The findings it left alone stay in `korsai check` for a person, like the rest.

It refuses a work tree with uncommitted changes, so that the fixes can be reviewed and undone with git; `--allow-dirty` fixes one anyway. `--dry-run` reports the same and puts every file back. `korsai check` says how many findings `fix` can take. `fix` exits like `check`: `0` when nothing is left, `1` when findings are, `2` on errors.

### 6. Adopt gradually with a baseline

`--write-baseline <file>` records the current findings and exits `0`; commit the file. `--baseline <file>` then hides those findings and fails only on new ones (`1 finding in 1 file (12 baselined)`). Fingerprints hash the rule and the names involved, not line numbers, so moving code does not invalidate the baseline; fixing a finding simply removes it. Rewrite the baseline when you pay debt down.

### Output formats

`--format text` (the default) prints each finding with its source line and carets under what it is about, then `= evidence:`, `= fix:` and `= legit if:` lines, sorted by file, line and column. Notes follow, then a summary: `2 findings in 1 file (1 suppressed, 3 baselined)`, or `korsai: no findings`. Findings of `slop` rules are errors and the others warnings; any finding exits with `1`. `--color auto|always|never` colors it as tsuka does; `auto`, the default, colors only on a terminal and only when `NO_COLOR` is unset or empty.

### JSON output

`--format json` prints one object, the same contract as tsuka and kotachi. `schema_version` changes only when a field changes meaning or goes away.

```json
{
  "schema_version": 2,
  "tool": { "name": "korsai", "version": "0.3.0" },
  "count": 1,
  "suppressed": 0,
  "baselined": 0,
  "findings": [
    {
      "rule": "stringly-error",
      "severity": "error",
      "profile": "slop",
      "category": "Error discipline",
      "fingerprint": "13f5ce6849e5deeb",
      "message": "`col_locations::stringly` returns a stringly-typed error (`Result<_, String>` or `&str`)",
      "location": { "file": "src/lib.rs", "line": 21, "column": 8, "end_line": 21, "end_column": 16 },
      "evidence": ["`col_locations::stringly` is public, so callers outside its module get the failure only as text"],
      "fix": "give `col_locations::stringly` an error enum with a variant per failure that implements `std::error::Error`, or return `anyhow::Error` when callers only report it",
      "legit_if": "every caller only shows the message to a person and never tells failures apart; then add `// korsai-ignore[stringly-error]: <reason>`",
      "suppress": "// korsai-ignore[stringly-error]: <reason>",
      "docs_url": "https://github.com/OneMoreLint/korsai/blob/main/docs/rules/stringly-error.md"
    }
  ],
  "notes": []
}
```

Lines and columns are 1-based. Columns count characters (Unicode code points), and `end_column` is the column after what the finding is about. `location` is `null` for a finding without one, such as a wide directory with no module file. `suppress` is the comment that silences the finding. A note has a `message` and a `location`. Findings are ordered by rule, then by what they are about, and the output is byte-identical across runs.

### GitHub code scanning

```yaml
- run: korsai check --format sarif > korsai.sarif || true
- uses: github/codeql-action/upload-sarif@v3
  with:
    sarif_file: korsai.sarif
```

SARIF 2.1.0 results carry the level of their rule's profile, start and end positions (`columnKind` is `unicodeCodePoints`), and a message with the evidence, fix and legit-if. Each result carries the finding's fingerprint as `partialFingerprints["korsai/v1"]`, so code scanning keeps tracking an alert when the lines around it move. Findings without a location point at the workspace `Cargo.toml`.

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
2. **Phase 2 — Whole-workspace analysis (`korsai`)**: Merges all crate facts (including production vs `--test` diffs) into a unified workspace graph and runs all 30 rules across crate boundaries.

---

## Rules

All 12 rules were tuned and validated across **12 real-world Rust repositories** (7 hand-crafted reference codebases alongside 5 large AI-generated codebases). Each rule has a page under [`docs/rules/`](docs/rules/) with what it catches, how to fix it, how to suppress it, and its known limitations.

Rules come in two profiles, and both run by default. Findings of `slop` rules are errors, findings of `architecture` rules warnings; both fail the run. `--profile slop` runs only the precise rules.

- **`slop`**: `silent-error`, `stringly-error`, `blocking-in-async`, `unwired-code`, `single-impl-trait`, `time-in-test`, `error-source-erasure`, `detached-fallible-task`, `fake-implementation`, `inert-config-field`, `test-only-api`, `stringly-matched-error`, `duplicate-body`. Precise checks for the mistakes coding agents make.
- **`architecture`**: `tangle`, `module-cycle`, `pass-through-layer`, `field-leak`, `wide-directory`, `long-file`, `log-and-swallow`, `impl-away-from-type`, `accessor-beside-pub-field`, `synonym-function`, `shim-reexport`, `pub-without-workspace-user`, `dependency-for-one-item`, `bool-literal-argument`, `tuple-return-indexed`, `forwarding-wrapper`, `panic-reachable-from-pub`, `single-instantiation-generic`. Design opinions that also fire on idiomatic code: on five gold-standard crates (`bstr`, `serde_json`, `regex-automata`, `clap_builder`, `jiff`; test targets left out, `jiff` with `-F serde`) they fire mostly on deliberate designs such as `regex-automata`'s module cycles and `jiff`'s tangle. The `slop` profile reports 5 findings on the same crates: two stale `#[allow(dead_code)]` helpers in `clap_builder` ("Will be used later"), one debatable `let _ = it.try_advance(..).transpose()?` in `regex-automata` that turns a search error into the end of iteration, and two false positives on `regex-automata`'s `let _ = patset.try_insert(..)`, whose capacity error is ignored on purpose.

| Category | Rule (profile) | What it catches |
|---|---|---|
| **Error discipline** | [`silent-error`](docs/rules/silent-error.md) (slop) | Production code that silently discards `Result` values (`let _ = <Result>`, `let _x = <Result>` never used, `drop(<Result>)`, `.ok();`, `.unwrap_or[_default]()`, `.unwrap_or_else(\|_\| ...)`, `Err(_) => {}`, `Err(_) => return Ok(..)` / `return Default::default()`, and `if let Ok(..) = <io/parse/network call>` without `else`). |
| | [`stringly-error`](docs/rules/stringly-error.md) (slop) | Public functions and `async fn`s (including through type aliases) returning `Result<_, String>`, `Result<_, &str>`, or `Result<_, Cow<str>>`. |
| | [`stringly-matched-error`](docs/rules/stringly-matched-error.md) (slop) | Production callers that tell the errors of a workspace function apart by their text: `contains`, `starts_with` or `ends_with` on the `Err` value or its `to_string()`, `==` / `!=` against a string literal, or a `match` with string literal arms. |
| | [`error-source-erasure`](docs/rules/error-source-erasure.md) (slop) | `.map_err(\|e\| ..)` closures, `Err(e)` arms and `if let Err(e)` branches that only use the error as text (`e.to_string()`, `format!("{e}")`, `anyhow!("{e}")`, `bail!("{e}")`, `anyhow::Error::msg`) to build an error type that could have kept it as its source (`anyhow::Error`, `std::io::Error`, `Box<dyn Error>`, a workspace error type with a field holding an error, or a type with a constructor taking the error itself). |
| | [`log-and-swallow`](docs/rules/log-and-swallow.md) (architecture) | Errors handled only by `warn!`/`error!`/`eprintln!` (`log`, `tracing`, std) after which a function returning `Result` goes on as if its main effect had succeeded (returns `Ok(..)`, or falls through or continues with a constant when no other fallible work follows). |
| | [`panic-reachable-from-pub`](docs/rules/panic-reachable-from-pub.md) (architecture) | `unwrap`/`expect`, panicking macros (`panic!`, `unreachable!`, `todo!`, `assert!`), indexing and standard APIs that panic on some arguments (`split_at`, `copy_from_slice`, `Vec::insert`/`remove`) in production code that an exported function of a library reaches through workspace calls, with the call path as evidence. |
| **Async safety** | [`blocking-in-async`](docs/rules/blocking-in-async.md) (slop) | Blocking calls (`std::fs::*`, `Path::exists`/`is_file`/`metadata`, `std::io::Read`/`Write` on a `File`, `std::thread::sleep`, `JoinHandle::join`, `mpsc::Receiver::recv`, `Condvar::wait`, `Command::output/status`, `Child::wait`, `TcpStream::connect`, `to_socket_addrs`, `block_on`, `reqwest::blocking`, `ureq`, `rusqlite`, etc.) called directly or **transitively** (cross-crate BFS up to depth 4) from `async fn`, `async {}` / `async \|\| {}`, or functions returning a future built from an `async` block (`-> impl Future`, `-> Pin<Box<dyn Future>>`, `#[async_trait]`), without `spawn_blocking` / `block_in_place` / `thread::spawn`. |
| **Dead & hollow layers** | [`unwired-code`](docs/rules/unwired-code.md) (slop) | Production functions, types, and constants that production cannot reach from its roots (binary `main`s, FFI/entry points, the exported API of publishable libraries): test-only code, dead clusters that only call each other, bare `#[allow(dead_code)]`, or unwired `pub` items in binaries and `publish = false` crates. Each dead group is reported once, with its members listed. |
| | [`single-impl-trait`](docs/rules/single-impl-trait.md) (slop) | Internal or non-publishable traits with 0 production implementations, 1 production implementation and 0 test doubles, or several implementations of which bound sites and calls use only one. |
| | [`inert-config-field`](docs/rules/inert-config-field.md) (slop) | Fields of a clap parser or a `Deserialize` configuration type (loaded through `toml`/`config`/`figment`/`envy`/..., or named `*Config`/`*Settings`/`*Options`/`*Args`/... and loaded any other way, axum and rmcp handler parameters included) that production code loads, but that nothing outside derived impls reads: a knob users can set that does nothing. |
| | [`pass-through-layer`](docs/rules/pass-through-layer.md) (architecture) | Types and modules whose public functions are at least 70% one-call forwarders to one other type, trait or module (`fn get_user(&self, id) { self.repo.get_user(id) }`, `async`/`?`/`.await` and lock guards included; constructors left out). Replaces `shallow-module`. |
| | [`forwarding-wrapper`](docs/rules/forwarding-wrapper.md) (architecture) | One-field tuple structs whose visible methods forward to the field (`fn len(&self) -> usize { self.0.len() }`) or do no work of their own (one expression over `self.0`, such as `self.0.len() == 0`), that some visible field, constructor or `From` impl builds without a check, and that no function, `TryFrom` or `FromStr` of theirs checks. |
| | [`single-instantiation-generic`](docs/rules/single-instantiation-generic.md) (architecture) | Type parameters of workspace functions and types that production code fills with one concrete type only, directly or through other generics that pass theirs on; `PhantomData`, marker types, and `()` or `!` for a type's parameter beside it do not count. |
| **Architecture & state** | [`module-cycle`](docs/rules/module-cycle.md) (architecture) | Circular dependencies between sibling modules within a package. |
| | [`tangle`](docs/rules/tangle.md) (architecture) | Strongly connected cycles of tightly coupled types/functions spanning modules or exceeding complexity bounds. |
| | [`field-leak`](docs/rules/field-leak.md) (architecture) | Struct internals mutated or leaked outside their owning type (directly or through mutating accessors). |
| | [`impl-away-from-type`](docs/rules/impl-away-from-type.md) (architecture) | Inherent `impl` blocks written outside the module of their type, and impls of a workspace trait for a workspace type in a module of neither the type nor the trait. |
| | [`accessor-beside-pub-field`](docs/rules/accessor-beside-pub-field.md) (architecture) | Getters and setters that only hand out a field which is visible at least as far as the accessor, so callers have two paths to one value. |
| | [`synonym-function`](docs/rules/synonym-function.md) (architecture) | Getters of one type that read the same field the same way under different names, and functions that only forward to the same call. |
| | [`shim-reexport`](docs/rules/shim-reexport.md) (architecture) | `pub use` and `pub type` names for an item of another workspace crate that no public signature of the crate needs, or that leave callers two import paths to the item. |
| | [`pub-without-workspace-user`](docs/rules/pub-without-workspace-user.md) (architecture) | `pub` items of a library with `publish = false` that only the library itself uses. |
| | [`dependency-for-one-item`](docs/rules/dependency-for-one-item.md) (architecture) | A normal dependency on another workspace crate of which production code uses one item. |
| | [`bool-literal-argument`](docs/rules/bool-literal-argument.md) (architecture) | `bool` parameters of workspace functions that production calls fill with `true`, `false`, or a local or constant bound to one, where the function's name does not contain the parameter's name. |
| | [`duplicate-body`](docs/rules/duplicate-body.md) (slop) | Functions of different packages with the same signature and body, up to local names, how paths are written, literal values and the order of commutative operands. |
| | [`tuple-return-indexed`](docs/rules/tuple-return-indexed.md) (architecture) | Workspace functions that return a tuple of two or more values whose fields production calls read by position (`f().0`, or `.1` of an immutable local bound to the call). |
| **Layout** | [`wide-directory`](docs/rules/wide-directory.md) (architecture) | Directories with more than 15 source files/subdirectories (excluding pure test/bench files, `src/bin/`, and directories like `crates/` whose members are different workspace packages). |
| | [`long-file`](docs/rules/long-file.md) (architecture) | Non-generated production files exceeding 2,000 non-doc, non-test lines. |
| **Tests** | [`time-in-test`](docs/rules/time-in-test.md) (slop) | Tests that sleep on the real clock, or assert on an elapsed-time measurement (`assert!(start.elapsed() < ..)`), without a fake/paused clock (`tokio::time::pause` / `start_paused = true`). |
| | [`test-only-api`](docs/rules/test-only-api.md) (slop) | Library items that exist only for tests: gated by a feature that only `[dev-dependencies]` switch on, or `#[cfg(test)]` items that are not private and that tests of other modules use. |
| **Async safety** | [`detached-fallible-task`](docs/rules/detached-fallible-task.md) (slop) | Tasks and threads spawned with `tokio::spawn`, `spawn_blocking`, `spawn_local`, `std::thread::spawn`, `thread::Builder::spawn`, `async_std::task::spawn` or `.detach()` whose output is a `Result` (judged from the `JoinHandle<T>` type) while the handle is dropped by `;`, `let _ =` or `drop(..)`, or kept in a local (also a local `Vec` or a `collect()`ed one) that nothing awaits, joins, aborts, returns, passes on or stores, so the task's error is never seen. |
| **Dead & hollow layers** | [`fake-implementation`](docs/rules/fake-implementation.md) (slop) | Functions production reaches whose whole body is a constant success value (`Ok(())`, `Ok(vec![])`, `Ok(Default::default())`, `Ok(None)`, `Default::default()`, `true`, `0`, ...) while they ignore their parameters, under a comment that calls it a placeholder ("in a real implementation", "for now", "simulated", `TODO`, ...), which the finding quotes. Types and traits named as no-ops or test doubles (`Noop*`, `Mock*`, `Fake*`, ...), trait defaults and platform `cfg` variants are exempt. |

<details>
<summary><strong>When rules stay silent (built-in noise guards)</strong></summary>

- **Publishable libraries:** Reachable public APIs (`effective_visibilities.is_reachable`) in publishable library crates are exempt from closed-world checks (`unwired-code`, `single-impl-trait`).
- **Generated & macro code:** Files marked `@generated` / `do not edit`, external bang-macro items (`peg::parser!`, `thread_local!`), `#[derive(...)]` impls, and `macro_rules!`-expanded items are handled safely — references from `#[derive(Parser)]`, `#[derive(Deserialize)]`, `peg::parser!`, and `thread_local!` still count as live production uses for `unwired-code`.
- **`unwired-code`:** Respects `#[allow(dead_code, reason = "...")]`, `#[cfg(...)]`-gated items, leading `_`-prefixed compile-time assertions, FFI/entry points (`main`, `extern "C"`, `#[no_mangle]`, `#[wasm_bindgen]`, `#[uniffi::export]` and uniffi types, proc macros), and trait impls of reachable types (a live type keeps its fields, variants and trait impls, but not its unused inherent methods). Items generated outside the workspace (`include!(concat!(env!("OUT_DIR"), ...))`) are never reported.
- **`silent-error`:** Ignores `Drop` impls, tests (including dev-only test-support crates and dev-only features), `saturating_*` methods, `#[cold]` functions and functions returning an error value (error construction), `Infallible`, `fmt::Error`, `TryFromIntError`, `SystemTimeError`, `chrono::OutOfRangeError`, `StripPrefixError`, `VarError`, `AccessError` (`std` and `tokio` `LocalKey::try_with`), `SetError` and `OnceLock::set` / `OnceCell::set` / `SetOnce::set`, `rustls::crypto::CryptoProvider::install_default`, `tracing_subscriber::filter::EnvFilter::try_from_default_env` / `try_from_env`, `handle.abort()` followed by `let _ = handle.await`, `tokio::time::timeout` around `Notify::notified` or `CancellationToken::cancelled`, `try_*` control flow (`TryLockError`, `TryReserveError`, `TryRecvError`), channel `SendError`/`TrySendError` (std, Tokio, crossbeam, futures, async-channel, flume), `binary_search`/`compare_exchange` primitive `Err`, a borrowed rest-of-input `Err` (`&OsStr`, `&[u8]`, `&Path`), `available_parallelism()`, `canonicalize()`, `metadata()`, std/Tokio/futures `flush()`, `stdout`/`stderr` writes, `serde_json::to_string*(&Value)`, `.unwrap_or*` directly inside `log::*`/`tracing::*` macros, and `r.as_ref().map(..).unwrap_or*` (including field projections like `p.read.as_ref()`) when that same place is handled later in the block. `Err` arms are judged on the source, so a logging macro compiled out by a feature still counts as handling. **Escape hatch:** a comment stating the intent on the same line or the line above (`let _ = self.print(); // Swallow broken pipe errors`), or inside the `Err` arm, marks the discard as deliberate. It must say so: words like `ignore`, `intentional`, `deliberate`, `on purpose`, `best effort`, `swallow`, `don't care`, `ok if`/`fine if`, `can fail`/`may fail`, `harmless`, `nothing to do`, `no-op`, `broken pipe`, or `already logged/reported/handled`; a comment that narrates the code (`// Try to read config`) does not count, and a `korsai-ignore[..]` comment is handled as an inline suppression; so does dropping a cleanup error right before `return Err(..)` or inside `.inspect_err`/`.map_err`/`.or_else`/`.unwrap_or_else`. A discard that logs the error first (`.map_err(|e| warn!(..)).unwrap_or_default()`, `.inspect_err(log).ok();`, `.unwrap_or_else(|_| { warn!(..); x })`) is `log-and-swallow`'s, not this rule's.
- **`blocking-in-async`:** Respects offloading via `tokio::task::spawn_blocking`, `tokio::task::block_in_place`, `Handle::spawn_blocking`, `async_std::task::spawn_blocking`, `actix_web::web::block`, `blocking::unblock` / `smol::unblock`, `std::thread::spawn`, and `rayon::spawn` (including transitive calls inside offloaded closures). `std::sync::Mutex::lock` is not reported. Blocking in `#[tokio::main] async fn main` is still reported, with a "startup code in `main`" note.
- **`field-leak`:** Ignores `#[derive(clap::Parser/Args/Subcommand)]` CLI DTOs, consuming builders (`mut self -> Self`), scalar/fieldless enums, `Option<Scalar>`, derived impls, and standard `get_mut()`/`into_inner()` adapters.
- **`inert-config-field`:** Ignores types exported by libraries that can be published (`publish` names a registry, or crates.io's required `description` and `license` are set), `#[serde(skip)]`/`#[arg(skip)]` and `flatten` fields, fields with `#[allow(dead_code, reason = "...")]`, types that production code serializes but never deserializes (a round trip is judged), and types never loaded in production. Reads only from tests do not count; the finding points to them.
- **`pass-through-layer`:** Ignores trait impls, `Deref`/`DerefMut` adapters, one-field tuple newtypes exposing a subset of a larger API, a publishable library's public facade over internal functions, layers with fewer than 3 public functions besides constructors, private forwarders, FFI and macro-generated functions.
- **`forwarding-wrapper`:** Ignores a newtype with a check (a branch, a `None` or `Err`, a fallible constructor, `TryFrom`, `FromStr`), a visible method with work of its own (more than one statement, control flow, a closure, a call that is not on `self.0` or a constructor of `Self`, or a parameter, `self`, a local or a static beside the field), no visible way to build it, and generated files. A type it reports gets no `pass-through-layer` finding.
- **`single-instantiation-generic`:** Ignores a parameter that a closure, an `impl Trait` value or a trait call fills, items that a publishable library exports and the parameters they pass on, test code, dev-only packages, and an argument that contains a parameter of the item around it (`&T`, `Vec<T>`).
- **`long-file`:** Excludes `///` / `//!` doc-comment lines, top-level inline `#[cfg(test)]` modules, pure test/bench files, and generated files.
- **`log-and-swallow`:** Ignores functions and closures that do not return `Result` (`Option` has no room for the error; `Drop`, callbacks, spawned tasks, `main` returning `()`/`ExitCode`), branches inside loops (skip-and-continue, retries, event loops), `continue`/`break`, logging followed by `return Err`/`?`/`exit`/`panic!` or any other statement, fallbacks after a success arm that returns early, failures returned as data (`Ok((None, Err(why)))`), `debug!`/`info!`/`trace!` levels, error types that are not `std::error::Error` (`&str` reasons), the error types and calls `silent-error` treats as benign, any comment in the branch or on the line above it (inside the function), and a doc comment that says what a failure does. A branch that falls through or continues with a stand-in value is reported only when the call is the function's main effect: not inside an `if` branch or `match` arm, and followed by no other `?` or call returning `Result`. It never reports a site `silent-error` reports.
- **`error-source-erasure`:** Ignores `map_err(|_| ..)`, conversions that pass the error itself on (`AppError::Io(e)`, `anyhow!(e)`, `e.into()`), `Err` branches that build no `Err(..)` from the text, `String`/text-only targets and foreign error types built only from a message (`serde::de::Error::custom`, `PyErr`, `JsValue`), sources that are no `std::error::Error` or not `Send + Sync + 'static` (only their text can travel), `{e:#}` of an `anyhow::Error`, text passed through a function before it becomes the error (`redact(&e.to_string())`), and an intent comment.
- **`time-in-test`:** Ignores zero-duration yields (`Duration::ZERO`), Tokio sleeps on a paused clock (`start_paused = true`, `tokio::time::pause()` in the test or a helper it calls, and test helpers whose only callers run on a paused Tokio clock; `std::thread::sleep` still counts), `#[ignore]` tests and tests gated on an early return when a `std::env::var`/`var_os` (or a workspace helper reading one) is missing, bounded polling loops (a conditional early exit with an `elapsed`/`Instant::now` deadline, enclosing `tokio::time::timeout`, or `for` bound), and timestamps (`Instant::now()`, `SystemTime::now()`) unless the test asserts on a measurement taken from them outside a bounded polling loop. When a reported test reaches real I/O or a production wall-clock read through the workspace call graph, the evidence names it and the fix suggests event synchronization, a bounded polling loop, `tokio::time::timeout`, or an injectable clock instead of `start_paused = true`.

</details>

---

## Using with coding agents

`korsai` sits in an agent's verification loop next to `cargo test`. Agents that parse output should use `--format json`: every finding carries `evidence`, `fix`, `legit_if` and a `docs_url`, so the agent can fix the structure instead of guessing.

### Agent plugin

If agents write your code, install the [OneMoreLint agent plugin](https://github.com/OneMoreLint/agent-plugins) next to korsai. It works in Claude Code, Codex and Antigravity, and one install covers tsuka, korsai and kotachi:

```bash
# Claude Code
claude plugin install onemorelint --marketplace OneMoreLint/agent-plugins
# Codex
codex plugin marketplace add OneMoreLint/agent-plugins && codex plugin add onemorelint@onemorelint
# Antigravity
agy plugin install https://github.com/OneMoreLint/agent-plugins
```

- `/onemorelint:setup` installs korsai with Homebrew, or with the installer when there is no Homebrew, and runs it once. Run it again later to update.
- After the agent changes Rust code, the plugin's `lint` skill runs korsai, makes the change that each finding's `fix` names, and suppresses a finding only when its `legit_if` holds, with a reason. When it cannot tell, it asks you. When a finding is wrong, it says why in the suppression and offers to report the false positive. It never moves findings into a baseline or turns rules off in korsai's settings unless you ask.

Antigravity uses the same `/onemorelint:setup` and `/onemorelint:lint`. In Codex, type `$` instead of `/`: `$onemorelint:setup`, `$onemorelint:lint`.

### Without the plugin

Drop this into your `AGENTS.md` or `CLAUDE.md`:

```markdown
After Rust changes, run `korsai check --format json` and fix every finding as its `fix` says.
If its `legit_if` holds, keep the code and add `// korsai-ignore[<rule>]: <reason>` above it; never suppress without a reason.
```

- **JSON in the loop.** Each finding has its file, line, rule, a fix that names the code involved and a stable `fingerprint`, so an agent can fix, rerun and compare without parsing text. Exit code `1` means there is work left.
- **Suppressions need a reason.** An agent cannot silence a finding with a bare comment: a suppression without a reason is ignored with a note, and the finding stays. Reviewers can grep `korsai-ignore` to audit every exception and its justification.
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
