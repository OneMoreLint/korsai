//! Declarative crate model TOML schema and wire-serializable resolved `ActiveModels`.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// A parsed model TOML file (`models/*.toml` or a user-supplied `models = ["..."]` file).
///
/// A file may use one of three forms:
/// 1. Single crate pack: `[crate]` header (`name` + optional `version`) plus top-level rule sections.
/// 2. Multi-crate pack: `[[crates]]` array, each entry with `name`, optional `version`, and rule sections.
/// 3. Project-local file (no `[crate]` or `[[crates]]`): top-level rule sections, always active.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelFile {
    #[serde(rename = "crate")]
    pub krate: Option<CrateHeader>,
    pub crates: Vec<CratePackEntry>,
    pub time_in_test: TimeInTestModel,
    pub panics: PanicsModel,
    pub silent_error: SilentErrorModel,
    pub blocking: BlockingModel,
    pub tasks: TasksModel,
    pub config: ConfigModel,
    pub passthrough: PassthroughModel,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrateHeader {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CratePackEntry {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub time_in_test: TimeInTestModel,
    #[serde(default)]
    pub panics: PanicsModel,
    #[serde(default)]
    pub silent_error: SilentErrorModel,
    #[serde(default)]
    pub blocking: BlockingModel,
    #[serde(default)]
    pub tasks: TasksModel,
    #[serde(default)]
    pub config: ConfigModel,
    #[serde(default)]
    pub passthrough: PassthroughModel,
}

fn default_version() -> String {
    "*".to_owned()
}

/// Inline `[models]` table in `korsai.toml` / `[workspace.metadata.korsai]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InlineModels {
    /// Additional model TOML files relative to the workspace root (useful when combining
    /// external files with inline `[models.*]` tables in one TOML document).
    pub files: Vec<String>,
    pub time_in_test: TimeInTestModel,
    pub panics: PanicsModel,
    pub silent_error: SilentErrorModel,
    pub blocking: BlockingModel,
    pub tasks: TasksModel,
    pub config: ConfigModel,
    pub passthrough: PassthroughModel,
}

/// User model configuration extracted from `korsai.toml` / `[workspace.metadata.korsai]`.
#[derive(Debug, Clone, Default)]
pub struct ModelsConfig {
    /// Paths to additional model TOML files, relative to workspace root.
    pub files: Vec<String>,
    /// Built-in preset crate or pack names to disable (normalized `-` -> `_`).
    pub disable_models: BTreeSet<String>,
    /// Project-local inline model rules (always active).
    pub inline: InlineModels,
}

/// Model rules for `time-in-test`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TimeInTestModel {
    /// Clock crates or types whose `elapsed`/`duration_since` count as timing measurements.
    pub clocks: BTreeSet<String>,
    /// Real external/async I/O calls, types (`Type::*`), or modules (`krate::mod::*`).
    pub real_io: BTreeSet<String>,
    /// Real-time wait calls (`tokio::time::sleep`, `async_std::task::sleep`, ...).
    pub sleep: BTreeSet<String>,
    /// Clock-read calls (`chrono::Utc::now`, `tokio::time::Instant::now`, ...).
    pub now: BTreeSet<String>,
    /// Calls that pause or advance a fake clock (`tokio::time::pause`, ...).
    pub fake: BTreeSet<String>,
    /// Timeout wrappers that bound polling loops (`tokio::time::timeout`, ...).
    pub timeouts: BTreeSet<String>,
    /// Attribute macros marking a function as a test (`tokio::test`, `rstest`, ...).
    pub test_macros: BTreeSet<String>,
}

/// Model rules for `panic-reachable-from-pub`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PanicsModel {
    /// Calls (including trait methods on concrete `Self`) guaranteed `Ok`/`Some` so `.unwrap()`/`.expect()` cannot panic.
    pub infallible: BTreeSet<String>,
    /// External `.len()` methods for sequence bounds proofs (`bytes::Bytes::len`, ...).
    pub len_methods: BTreeSet<String>,
    /// External byte-buffer / sequence ADTs with slice-like `0..len()` indexing (`bytes::Bytes`, ...).
    pub slice_types: BTreeSet<String>,
    /// Methods converting `Option<T>` -> `Result<T, E>` preserving the inner value (`anyhow::Context::context`, ...).
    pub context_methods: BTreeSet<String>,
}

/// Model rules for `silent-error`, `log-and-swallow`, and `error-source-erasure`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SilentErrorModel {
    /// Calls whose `Err` is a normal expected outcome when discarded (`rustls::CryptoProvider::install_default`, ...).
    pub normal_err: BTreeSet<String>,
    /// Error types whose `Err` is a normal control-flow outcome (`chrono::OutOfRangeError`, ...).
    pub normal_err_types: BTreeSet<String>,
    /// Calls whose `Err` is benign with `.unwrap_or*` (`tracing_subscriber::EnvFilter::try_from_default_env`, ...).
    pub optional_api: BTreeSet<String>,
    /// Crates whose macros log (`log`, `tracing`, `tracing_core`).
    pub log_crates: BTreeSet<String>,
    /// Crates whose channel send/recv errors mean the peer dropped (`tokio`, `flume`, ...).
    pub channel_crates: BTreeSet<String>,
    /// Third-party I/O, network, database, and parse error types flagged on `if let Ok(..)`.
    pub known_error_types: BTreeSet<String>,
    /// Signal futures returning `()` whose `timeout(d, sig)` is a pure wait (`tokio::sync::Notify::notified`, ...).
    pub timeout_waits: BTreeSet<String>,
    /// Error chain containers that do not directly implement `std::error::Error` (`anyhow::Error`, `eyre::Report`).
    pub error_containers: BTreeSet<String>,
}

/// Model rules for `blocking-in-async`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BlockingModel {
    /// Blocking calls disallowed inside async functions.
    pub calls: BTreeSet<String>,
    /// Calls that offload blocking work off the async executor (`tokio::task::spawn_blocking`, ...).
    pub offload: BTreeSet<String>,
}

/// Model rules for `detached-fallible-task`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TasksModel {
    /// Crates whose `spawn`/`spawn_local`/`spawn_blocking` return a `JoinHandle`.
    pub spawner_crates: BTreeSet<String>,
}

/// Model rules for `inert-config-field` and CLI DTO detection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConfigModel {
    /// CLI parser traits whose derived fields are read by the macro (`clap::Parser`, ...).
    pub cli_traits: BTreeSet<String>,
    /// Framework request extractors that deserialize their type argument (`axum::Json`, ...).
    pub extractors: BTreeSet<String>,
    /// Crates whose deserializers load configuration files/env.
    pub config_crates: BTreeSet<String>,
}

/// Model rules for `pass-through-layer`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PassthroughModel {
    /// Lock methods whose guard a forwarder may call through (`tokio::sync::Mutex::lock`, ...).
    pub locks: BTreeSet<String>,
}

/// The deterministic, merged set of active crate models passed from Phase 2 (`korsai`)
/// to Phase 1 (`korsai-driver`) via `models.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActiveModels {
    pub time_in_test: TimeInTestModel,
    pub panics: PanicsModel,
    pub silent_error: SilentErrorModel,
    pub blocking: BlockingModel,
    pub tasks: TasksModel,
    pub config: ConfigModel,
    pub passthrough: PassthroughModel,
}

impl ModelFile {
    /// Whether any top-level rule section is non-empty.
    #[must_use]
    pub fn has_top_level_rules(&self) -> bool {
        !self.time_in_test.is_empty()
            || !self.panics.is_empty()
            || !self.silent_error.is_empty()
            || !self.blocking.is_empty()
            || !self.tasks.is_empty()
            || !self.config.is_empty()
            || !self.passthrough.is_empty()
    }
}

impl TimeInTestModel {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.clocks.is_empty()
            && self.real_io.is_empty()
            && self.sleep.is_empty()
            && self.now.is_empty()
            && self.fake.is_empty()
            && self.timeouts.is_empty()
            && self.test_macros.is_empty()
    }

    pub fn merge_from(&mut self, other: &Self) {
        self.clocks.extend(other.clocks.iter().cloned());
        self.real_io.extend(other.real_io.iter().cloned());
        self.sleep.extend(other.sleep.iter().cloned());
        self.now.extend(other.now.iter().cloned());
        self.fake.extend(other.fake.iter().cloned());
        self.timeouts.extend(other.timeouts.iter().cloned());
        self.test_macros.extend(other.test_macros.iter().cloned());
    }
}

impl PanicsModel {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.infallible.is_empty()
            && self.len_methods.is_empty()
            && self.slice_types.is_empty()
            && self.context_methods.is_empty()
    }

    pub fn merge_from(&mut self, other: &Self) {
        self.infallible.extend(other.infallible.iter().cloned());
        self.len_methods.extend(other.len_methods.iter().cloned());
        self.slice_types.extend(other.slice_types.iter().cloned());
        self.context_methods
            .extend(other.context_methods.iter().cloned());
    }
}

impl SilentErrorModel {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.normal_err.is_empty()
            && self.normal_err_types.is_empty()
            && self.optional_api.is_empty()
            && self.log_crates.is_empty()
            && self.channel_crates.is_empty()
            && self.known_error_types.is_empty()
            && self.timeout_waits.is_empty()
            && self.error_containers.is_empty()
    }

    pub fn merge_from(&mut self, other: &Self) {
        self.normal_err.extend(other.normal_err.iter().cloned());
        self.normal_err_types
            .extend(other.normal_err_types.iter().cloned());
        self.optional_api.extend(other.optional_api.iter().cloned());
        self.log_crates.extend(other.log_crates.iter().cloned());
        self.channel_crates
            .extend(other.channel_crates.iter().cloned());
        self.known_error_types
            .extend(other.known_error_types.iter().cloned());
        self.timeout_waits
            .extend(other.timeout_waits.iter().cloned());
        self.error_containers
            .extend(other.error_containers.iter().cloned());
    }
}

impl BlockingModel {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.calls.is_empty() && self.offload.is_empty()
    }

    pub fn merge_from(&mut self, other: &Self) {
        self.calls.extend(other.calls.iter().cloned());
        self.offload.extend(other.offload.iter().cloned());
    }
}

impl TasksModel {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.spawner_crates.is_empty()
    }

    pub fn merge_from(&mut self, other: &Self) {
        self.spawner_crates
            .extend(other.spawner_crates.iter().cloned());
    }
}

impl ConfigModel {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cli_traits.is_empty() && self.extractors.is_empty() && self.config_crates.is_empty()
    }

    pub fn merge_from(&mut self, other: &Self) {
        self.cli_traits.extend(other.cli_traits.iter().cloned());
        self.extractors.extend(other.extractors.iter().cloned());
        self.config_crates
            .extend(other.config_crates.iter().cloned());
    }
}

impl PassthroughModel {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.locks.is_empty()
    }

    pub fn merge_from(&mut self, other: &Self) {
        self.locks.extend(other.locks.iter().cloned());
    }
}

impl ActiveModels {
    pub fn merge_inline(&mut self, inline: &InlineModels) {
        self.time_in_test.merge_from(&inline.time_in_test);
        self.panics.merge_from(&inline.panics);
        self.silent_error.merge_from(&inline.silent_error);
        self.blocking.merge_from(&inline.blocking);
        self.tasks.merge_from(&inline.tasks);
        self.config.merge_from(&inline.config);
        self.passthrough.merge_from(&inline.passthrough);
    }

    pub fn merge_entry(&mut self, entry: &CratePackEntry) {
        self.time_in_test.merge_from(&entry.time_in_test);
        self.panics.merge_from(&entry.panics);
        self.silent_error.merge_from(&entry.silent_error);
        self.blocking.merge_from(&entry.blocking);
        self.tasks.merge_from(&entry.tasks);
        self.config.merge_from(&entry.config);
        self.passthrough.merge_from(&entry.passthrough);
    }

    pub fn merge_file_top(&mut self, file: &ModelFile) {
        self.time_in_test.merge_from(&file.time_in_test);
        self.panics.merge_from(&file.panics);
        self.silent_error.merge_from(&file.silent_error);
        self.blocking.merge_from(&file.blocking);
        self.tasks.merge_from(&file.tasks);
        self.config.merge_from(&file.config);
        self.passthrough.merge_from(&file.passthrough);
    }

    /// Crates that declare at least one `fake` clock call (e.g. `tokio`), extracted from the
    /// leading segment of each `time_in_test.fake` path.
    #[must_use]
    pub fn has_fake_clock_for_crate(&self, krate: &str) -> bool {
        self.time_in_test
            .fake
            .iter()
            .any(|path| path.split_once("::").is_some_and(|(c, _)| c == krate))
    }
}
