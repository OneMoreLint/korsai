//! Declarative crate model TOML schema and wire-serializable resolved `ActiveModels`.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::semver::VersionReq;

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
    pub held_across_await: HeldAcrossAwaitModel,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrateHeader {
    pub name: String,
    #[serde(default)]
    pub version: VersionReq,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CratePackEntry {
    pub name: String,
    #[serde(default)]
    pub version: VersionReq,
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
    #[serde(default)]
    pub held_across_await: HeldAcrossAwaitModel,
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
    pub held_across_await: HeldAcrossAwaitModel,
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
    /// Test attribute macros that always run under a paused/simulated clock (`madsim::test`, ...).
    pub paused_test_macros: BTreeSet<String>,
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
    /// Third-party I/O, network, database, and parse error types flagged even on `if let Ok(..)`.
    pub strict_errors: BTreeSet<String>,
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

/// Model rules for `held-across-await`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeldAcrossAwaitModel {
    /// Guard types that must not be held alive across `.await` (`tracing::span::EnteredSpan`, ...).
    pub types: BTreeSet<String>,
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
    pub held_across_await: HeldAcrossAwaitModel,
}

macro_rules! impl_rule_section {
    ($ty:ty { $($field:ident),+ $(,)? }) => {
        impl $ty {
            #[must_use]
            pub fn is_empty(&self) -> bool {
                $(self.$field.is_empty())&&+
            }

            pub fn merge_from(&mut self, other: &Self) {
                $(self.$field.extend(other.$field.iter().cloned());)+
            }
        }
    };
}

impl_rule_section!(TimeInTestModel {
    clocks,
    real_io,
    sleep,
    now,
    fake,
    timeouts,
    test_macros,
    paused_test_macros,
});
impl_rule_section!(PanicsModel {
    infallible,
    len_methods,
    slice_types,
    context_methods,
});
impl_rule_section!(SilentErrorModel {
    normal_err,
    normal_err_types,
    optional_api,
    log_crates,
    channel_crates,
    strict_errors,
    timeout_waits,
    error_containers,
});
impl_rule_section!(BlockingModel { calls, offload });
impl_rule_section!(TasksModel { spawner_crates });
impl_rule_section!(ConfigModel {
    cli_traits,
    extractors,
    config_crates,
});
impl_rule_section!(PassthroughModel { locks });
impl_rule_section!(HeldAcrossAwaitModel { types });

macro_rules! impl_has_rules {
    ($ty:ty, $method:ident) => {
        impl $ty {
            /// Whether any rule section is non-empty.
            #[must_use]
            pub fn $method(&self) -> bool {
                !self.time_in_test.is_empty()
                    || !self.panics.is_empty()
                    || !self.silent_error.is_empty()
                    || !self.blocking.is_empty()
                    || !self.tasks.is_empty()
                    || !self.config.is_empty()
                    || !self.passthrough.is_empty()
                    || !self.held_across_await.is_empty()
            }
        }
    };
}

impl_has_rules!(ModelFile, has_top_level_rules);
#[cfg(test)]
impl_has_rules!(CratePackEntry, has_rules);

macro_rules! impl_active_merge {
    ($($method:ident($ty:ty)),+ $(,)?) => {
        impl ActiveModels {
            $(
                pub fn $method(&mut self, source: &$ty) {
                    self.time_in_test.merge_from(&source.time_in_test);
                    self.panics.merge_from(&source.panics);
                    self.silent_error.merge_from(&source.silent_error);
                    self.blocking.merge_from(&source.blocking);
                    self.tasks.merge_from(&source.tasks);
                    self.config.merge_from(&source.config);
                    self.passthrough.merge_from(&source.passthrough);
                    self.held_across_await.merge_from(&source.held_across_await);
                }
            )+
        }
    };
}

impl_active_merge!(
    merge_inline(InlineModels),
    merge_entry(CratePackEntry),
    merge_file_top(ModelFile),
);
