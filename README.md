<p align="center">
  <img src="assets/banner.png" alt="korsai (釵) — Cut AI slop at the core." width="900" />
</p>

<p align="center">
  <b>Whole-workspace Rust linter for the structural bloat coding agents leave behind.</b>
</p>

<p align="center">
  <a href="https://github.com/PfauLabs/korsai/releases/latest"><img src="https://img.shields.io/github/v/release/PfauLabs/korsai" alt="Latest release"></a>
  <a href="#getting-started"><img src="https://img.shields.io/badge/prebuilt-macOS%20%7C%20Linux%20%7C%20Windows-2f81f7" alt="Prebuilt for macOS, Linux, and Windows"></a>
  <a href="https://github.com/PfauLabs/korsai/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/PfauLabs/korsai/ci.yml?label=CI" alt="CI"></a>
  <a href="#getting-started"><img src="https://img.shields.io/badge/Rust-no%20nightly%20needed-2f81f7" alt="No nightly Rust needed"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

<p align="center">
  <img src="assets/demo-check.png" width="900" alt="korsai check output on ultraworkers/claw-code showing blocking-in-async and unwired-code with evidence, fix, and legit if">
</p>

`rustc` and Clippy check one crate at a time. Coding agents fail across crate boundaries: `pub` permission checks nobody calls, `async fn`s that hit SQLite or `std::fs` three helpers down, silently swallowed `Result`s, single-impl traits, copy-pasted functions across packages, and real-time sleeps in tests.

**korsai** (*釵*) runs `rustc`'s own type-checker across every workspace crate and test target, merges the whole call and type graph, and proves those cross-crate defects deterministically — no LLM, byte-identical output, and your project stays on stable Rust.

## Getting started

Install a standalone bundle (ships its own `rustc` sysroot — no nightly Rust or `rustup` changes needed):

```bash
brew install PfauLabs/tap/korsai
# or: curl -LsSf https://github.com/PfauLabs/korsai/releases/latest/download/install.sh | sh
```

Then run it from any Cargo workspace root:

```bash
korsai check                  # lint the whole workspace (every rule)
korsai check --profile slop   # only the high-precision anti-slop rules
korsai fix --dry-run          # preview mechanical fixes
korsai fix                    # apply fixes, verified with cargo check
```

Prebuilt bundles cover **macOS** (arm64, x64), **Linux** (x64, arm64 glibc), and **Windows** (x64). Builds stay isolated in `target/korsai` so your normal `target/` cache is untouched.

<details>
<summary><b>Other installs (Windows, Cargo, source) &amp; CLI flags</b></summary>

**Windows:** download `korsai-<version>-x86_64-pc-windows-msvc.zip` from [GitHub Releases](https://github.com/PfauLabs/korsai/releases), unpack it, and put its `bin/` directory on `PATH`.

**Nix (binary cache via Cachix):**

```bash
nix run github:PfauLabs/korsai -- check .
```

**Cargo (requires `rustup`):**

```bash
cargo install --git https://github.com/PfauLabs/korsai --locked korsai
korsai setup   # installs the pinned nightly rustc-dev toolchain once
```

**Useful flags:**

```bash
korsai check path/to/workspace --only blocking-in-async,unwired-code
korsai check . --ignore long-file,wide-directory
korsai check . --exclude legacy-crate --all-features
korsai check . --format json
korsai check . --format sarif > korsai.sarif
korsai check . --write-baseline korsai-baseline.json
korsai check . --baseline korsai-baseline.json
```

Also supports `--target <triple>`, `-F`/`--features`, `--no-default-features`, `--color` (`auto`, `always`, `never`), and `--allow-dirty` on `korsai fix`. Exit codes: `0` clean, `1` findings, `2` compiler or config error. Pin installer versions with `KORSAI_VERSION=<version>`.

</details>

## Features

<img align="right" width="52%" hspace="16" src="assets/demo-fix.png" alt="korsai fix applying mechanical fixes verified with cargo check, with a git diff">

### Mechanical fixes, verified by `cargo check`

`korsai fix` narrows workspace-internal `pub` items to `pub(crate)` (`pub-without-workspace-user`), deletes dead code with its attributes (`unwired-code`), removes redundant accessors (`accessor-beside-pub-field`), cleans up `shim-reexport`s, and collapses `synonym-function` getters.

Every batch is checked with `cargo check`; any edit that breaks the build is bisected out automatically, `#[cfg]`-gated names are skipped safely, and `cargo fmt` runs when the tree was already formatted. Refuses dirty git trees unless `--allow-dirty` is passed.

<br clear="all">

### Built for coding agents and CI

Every finding includes `evidence`, a concrete `fix`, `legit_if`, a ready-to-paste `suppress` comment, and a line-free `fingerprint` — so an agent repairs the structure instead of muting warnings.

Install the [Pfau Labs agent plugin](https://github.com/PfauLabs/linters-agent-plugins) once for Claude Code, Codex, and Antigravity (covers `tsuka`, `korsai`, `kotachi`, and `jakiri`):

```bash
# Claude Code
claude plugin install deslop-linters --marketplace PfauLabs/linters-agent-plugins
# Codex
codex plugin marketplace add PfauLabs/linters-agent-plugins
codex plugin add deslop-linters@deslop-linters
# Antigravity
agy plugin install https://github.com/PfauLabs/linters-agent-plugins
```

Without the plugin, add one line to your `AGENTS.md` or `CLAUDE.md`:

> After Rust changes, run `korsai check --format json` and fix what it reports (or add `// korsai-ignore[<rule>]: <reason>` only when `legit if` holds).

### Honest about real Rust builds

- **Published libraries stay safe.** Reachable public APIs in publishable crates keep their exports, while binaries and `publish = false` workspace crates get full closed-world checks.
- **Macros, frameworks, and Crate Models.** Tracks `#[derive(Parser/Deserialize)]`, `#[async_trait]`, `#[tokio::main]`, `#[wasm_bindgen]`, `#[uniffi::export]`, skips `@generated` / `OUT_DIR` code, and ships versioned [Crate Models](models/) (`tokio`, `sqlx`, `axum`, `serde`, `alloy`, `rusqlite`, ...).
- **Honest partial results.** If some packages do not compile (a build script that needs a missing `protoc`, say), `korsai` prints `rustc`'s and Cargo's errors, reports only the rules that judge code where it is written for the packages that did compile, skips the rules that need the whole workspace, and exits with code `2`. `korsai fix` and `--write-baseline` need a workspace that compiles. If nothing compiles, it aborts with exit code `2`.

## What it checks

All rules run by default (`slop` as errors, `architecture` as warnings). Run `--profile slop` for the high-precision anti-slop rules only:

| Rule (`slop`) | Autofix | Catches |
|---|:---:|---|
| [`blocking-in-async`](docs/rules/blocking-in-async.md) | — | Blocking std/SQLite/HTTP calls reached directly or transitively from `async` code |
| [`held-across-await`](docs/rules/held-across-await.md) | — | Tracing span guards, sync lock guards, `RefCell` borrows, or modeled guards held across `.await` |
| [`unwired-code`](docs/rules/unwired-code.md) | Yes | Production items and dead clusters unreachable from any entry point or public API |
| [`silent-error`](docs/rules/silent-error.md) | — | Production `Result`s dropped via `let _ =`, `.ok()`, `.unwrap_or*`, or empty `Err(_)` |
| [`error-source-erasure`](docs/rules/error-source-erasure.md) | — | Errors turned into text (`to_string()`/`format!`) where the target can keep `source()` |
| [`stringly-error`](docs/rules/stringly-error.md) | — | Public functions returning `Result<_, String>`, `&str`, or `Cow<str>` |
| [`stringly-matched-error`](docs/rules/stringly-matched-error.md) | — | Callers branching on error message text (`contains`, `starts_with`, `==`, `match`) |
| [`detached-fallible-task`](docs/rules/detached-fallible-task.md) | — | Spawned tasks or threads returning `Result` whose `JoinHandle` is dropped |
| [`time-in-test`](docs/rules/time-in-test.md) | — | Real wall-clock sleeps and elapsed-time asserts outside paused clocks or polling loops |
| [`test-only-api`](docs/rules/test-only-api.md) | — | Library items gated on dev-only features or non-private `#[cfg(test)]` helpers |
| [`single-impl-trait`](docs/rules/single-impl-trait.md) | — | Internal traits with 0 production impls, or 1 impl and no test double |
| [`inert-config-field`](docs/rules/inert-config-field.md) | — | `Deserialize` / `clap` config fields loaded in production but never read |
| [`fake-implementation`](docs/rules/fake-implementation.md) | — | Reachable placeholder bodies returning constant success under a `TODO` / stub comment |
| [`duplicate-body`](docs/rules/duplicate-body.md) | — | Functions in different crates with identical normalized bodies after renaming locals |

Plus the `architecture` rules (design opinions; see every rule page under [`docs/rules/`](docs/rules/)):

| Group | Rules |
|---|---|
| **Visibility & boundaries** | [`pub-without-workspace-user`](docs/rules/pub-without-workspace-user.md) *(autofix)* · [`shim-reexport`](docs/rules/shim-reexport.md) *(autofix)* · [`field-leak`](docs/rules/field-leak.md) · [`impl-away-from-type`](docs/rules/impl-away-from-type.md) · [`dependency-for-one-item`](docs/rules/dependency-for-one-item.md) |
| **Hollow & redundant APIs** | [`accessor-beside-pub-field`](docs/rules/accessor-beside-pub-field.md) *(autofix)* · [`synonym-function`](docs/rules/synonym-function.md) *(autofix)* · [`pass-through-layer`](docs/rules/pass-through-layer.md) · [`forwarding-wrapper`](docs/rules/forwarding-wrapper.md) · [`single-instantiation-generic`](docs/rules/single-instantiation-generic.md) · [`bool-literal-argument`](docs/rules/bool-literal-argument.md) |
| **Error & return safety** | [`panic-reachable-from-pub`](docs/rules/panic-reachable-from-pub.md) · [`unwrap-on-lookup`](docs/rules/unwrap-on-lookup.md) · [`log-and-swallow`](docs/rules/log-and-swallow.md) · [`tuple-return-indexed`](docs/rules/tuple-return-indexed.md) · [`untyped-json`](docs/rules/untyped-json.md) |
| **Cycles & layout** | [`module-cycle`](docs/rules/module-cycle.md) · [`tangle`](docs/rules/tangle.md) · [`wide-directory`](docs/rules/wide-directory.md) · [`long-file`](docs/rules/long-file.md) |

## Measured on real repositories

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/corpus-signal-dark.png">
    <img src="assets/corpus-signal-light.png" width="900" alt="Corpus signal with korsai 0.9.2 across 12 Rust repos (1,020 KLOC): agent-written repos average 1.74 slop/KLOC vs 0.70 for reference apps and 0.34 for reference libraries">
  </picture>
</p>

Measured with **`korsai 0.9.2`** across **12 pinned Rust repositories** (**1,020 KLOC**, [`scripts/corpus/manifest.csv`](scripts/corpus/manifest.csv)). Reproduce with `python3 scripts/corpus/corpus.py run`; methodology and precision labeling rules live in [`docs/benchmarks.md`](docs/benchmarks.md).

These are raw finding counts from a preliminary run. No finding is labeled yet, the two reference apps are synchronous CLIs while four of the five agent-written repos are async, and the async reference workspaces in the manifest (`uv`, `nushell`, `helix`, `atuin`, `lemmy`, `vector`) are not measured yet. Read the numbers as a signal, not as precision.

<details>
<summary><b>Full 12-repository corpus table &amp; per-rule breakdown (korsai 0.9.2)</b></summary>

| Repository | Kind | KLOC | `slop` | `slop`/KLOC | `arch` | Wall time |
|---|---|---:|---:|---:|---:|---:|
| [`dtolnay/anyhow`](https://github.com/dtolnay/anyhow) | reference library | 3.88 | 0 | 0.00 | 6 | 4.0s |
| [`tokio-rs/bytes`](https://github.com/tokio-rs/bytes) | reference library | 7.50 | 0 | 0.00 | 43 | 3.4s |
| [`serde-rs/json`](https://github.com/serde-rs/json) | reference library | 16.99 | 0 | 0.00 | 28 | 4.3s |
| [`BurntSushi/bstr`](https://github.com/BurntSushi/bstr) | reference library | 6.65 | 0 | 0.00 | 68 | 5.6s |
| [`BurntSushi/jiff`](https://github.com/BurntSushi/jiff) | reference library | 77.36 | 38 | 0.49 | 303 | 15.4s |
| [`sharkdp/fd`](https://github.com/sharkdp/fd) | reference app | 7.13 | 14 | 1.96 | 12 | 4.3s |
| [`BurntSushi/ripgrep`](https://github.com/BurntSushi/ripgrep) | reference app | 42.97 | 21 | 0.49 | 192 | 4.3s |
| [`StartripAI/claw_code`](https://github.com/StartripAI/claw_code) | agent-written | 10.52 | 63 | 5.99 | 38 | 8.7s |
| [`wulawulu/learn-claude-code-rs`](https://github.com/wulawulu/learn-claude-code-rs) | agent-written | 26.46 | 384 | 14.51 | 50 | 15.4s |
| [`srothgan/claude-code-rust`](https://github.com/srothgan/claude-code-rust) | agent-written | 160.90 | 51 | 0.32 | 297 | 31.9s |
| [`ultraworkers/claw-code`](https://github.com/ultraworkers/claw-code) | agent-written | 118.55 | 484 | 4.08 | 641 | 13.2s |
| [`2AMLogic/vibesql`](https://github.com/2AMLogic/vibesql) | agent-written | 541.12 | 509 | 0.94 | 1,197 | 44.2s |

`slop` findings by rule across the 12 repositories (raw finding counts, not human-labeled precision — see [`docs/benchmarks.md`](docs/benchmarks.md)):

| Rule (`slop`) | Agent-written (5 repos, 858 KLOC) | Reference (7 repos, 162 KLOC) |
|---|---:|---:|
| `silent-error` | 399 | 7 |
| `unwired-code` | 388 | 5 |
| `error-source-erasure` | 225 | 13 |
| `blocking-in-async` | 219 | 0 |
| `stringly-error` | 127 | 0 |
| `time-in-test` | 63 | 3 |
| `duplicate-body` | 35 | 0 |
| `inert-config-field` | 22 | 9 |
| `stringly-matched-error` | 5 | 0 |
| `single-impl-trait` | 4 | 1 |
| `test-only-api` | 3 | 35 |
| `fake-implementation` | 1 | 0 |
| `detached-fallible-task` | 0 | 0 |

</details>

## Configuration & suppressions

Every option is optional. Configure in your root `Cargo.toml` when you want to narrow profiles, skip rules, or exclude paths:

```toml
[workspace.metadata.korsai]
profile = "slop"                         # slop, architecture, or all (default)
ignore = ["long-file", "wide-directory"]
exclude_paths = ["examples/**"]
generated = ["src/proto/**"]
```

<details>
<summary><b><code>korsai.toml</code>, per-rule options &amp; custom Crate Models</b></summary>

Single-package projects can use `[package.metadata.korsai]` or a root `korsai.toml` with the same keys (`xtask` is skipped unless `include_xtask = true`).

```toml
# Per-rule options
[workspace.metadata.korsai.rules.single-impl-trait]
count_test_impls = false
self_scope = "workspace"                      # trait-crate (default) or workspace

[workspace.metadata.korsai.rules.shim-reexport]
facades = ["my-facade-crate"]

# Extend or override built-in Crate Models (see models/)
[workspace.metadata.korsai.models]
files = ["korsai-models/*.toml"]
blocking_calls = ["my_ffi::blocking_read"]
benign_error_types = ["my_crate::AlreadyInitialized"]
strict_errors = ["redis::RedisError"]
```

Disable a built-in model pack with `disable_models = ["hmac"]`.

</details>

**Suppressions** always require a reason; bare comments are ignored and unused suppressions are reported as notes:

```rust
// korsai-ignore[silent-error]: best-effort socket close on shutdown
let _ = stream.shutdown();

// korsai-ignore-file[long-file]: cohesive protocol state machine
```

**Gradual adoption & CI:** snapshot existing findings with `--write-baseline korsai-baseline.json` and pass `--baseline korsai-baseline.json` (keyed by symbol, not line number), or emit SARIF 2.1.0 with `--format sarif > korsai.sarif` for GitHub code scanning.

---

Part of the [Pfau Labs `#deslop` linters](https://github.com/orgs/PfauLabs/repositories?q=topic:deslop) alongside [`tsuka`](https://github.com/PfauLabs/tsuka) (TypeScript), [`kotachi`](https://github.com/PfauLabs/kotachi) (Kotlin), and [`jakiri`](https://github.com/PfauLabs/jakiri) (Java). Architecture & contributor invariants live in [`AGENTS.md`](AGENTS.md). Licensed under [MIT](LICENSE).
