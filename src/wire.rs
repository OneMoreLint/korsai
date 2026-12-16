use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Role {
    Normal,
    Test,
    Bench,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WireItemKind {
    Type,
    Impl,
    Function,
    Field,
    Variant,
    Constant,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WireShape {
    Nothing,
    Scalar,
    Plain,
    #[default]
    Other,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireFieldFacts {
    pub shape: WireShape,
    pub may_escape: bool,
}

impl WireFieldFacts {
    #[must_use]
    pub fn holds_nothing(self) -> bool {
        self.shape == WireShape::Nothing
    }

    #[must_use]
    pub fn plain(self) -> bool {
        matches!(self.shape, WireShape::Scalar | WireShape::Plain)
    }

    #[must_use]
    pub fn scalar(self) -> bool {
        self.shape == WireShape::Scalar
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WireAccess {
    CopyOrRead,
    SharedBorrow,
    MethodCall,
    Work,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CanonicalKey {
    pub package: String,
    pub module: Vec<String>,
    pub kind: WireItemKind,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspacePlan {
    pub workspace_root: String,
    pub facts_dir: String,
    pub packages: Vec<PackageInfo>,
    pub targets: Vec<TargetInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageInfo {
    pub package: String,
    pub manifest_dir: String,
    pub lib_crate: Option<String>,
    pub publishable_lib: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetInfo {
    pub src_path: String,
    pub package: String,
    pub crate_name: String,
    pub role: Role,
    pub target_kind: TargetKind,
}

/// A Cargo target's kind, in merge order: the library first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TargetKind {
    #[default]
    Lib,
    Bin,
    BuildScript,
    Example,
    Test,
    Bench,
    Other,
}

impl TargetKind {
    /// The module-path segment that keys a non-library target's own items (`bin`,
    /// `build-script`, ...); `None` for the library, whose items keep plain paths.
    #[must_use]
    pub fn segment(self) -> Option<&'static str> {
        match self {
            TargetKind::Lib => None,
            TargetKind::Bin => Some("bin"),
            TargetKind::BuildScript => Some("build-script"),
            TargetKind::Example => Some("example"),
            TargetKind::Test => Some("test"),
            TargetKind::Bench => Some("bench"),
            TargetKind::Other => Some("target"),
        }
    }
}

/// Version of the facts format that `korsai-driver` writes and `korsai` reads.
/// Bump it whenever a change to these types or to the extraction makes old facts
/// files wrong; the loader regenerates any facts file whose version differs.
pub const WIRE_VERSION: u32 = 45;

/// Where users report korsai crashes and missing facts (shared by `korsai` and `korsai-driver`).
pub const BUG_REPORT_URL: &str = "https://github.com/OneMoreLint/korsai/issues/new";

/// `fs::canonicalize` in the form rustc and Cargo print paths: on Windows without the
/// `\\?\` prefix, so that the plan, the driver and Cargo's messages name a file alike.
///
/// # Errors
///
/// Fails like `fs::canonicalize` when the path does not exist.
pub fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    let path = fs::canonicalize(path)?;
    if cfg!(windows)
        && let Some(plain) = path.to_str().and_then(without_verbatim_prefix)
    {
        return Ok(PathBuf::from(plain));
    }
    Ok(path)
}

/// `\\?\C:\dir` as `C:\dir` and `\\?\UNC\server\share` as `\\server\share`; other
/// verbatim paths (device paths) have no plain form.
fn without_verbatim_prefix(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\")?;
    if let Some(share) = rest.strip_prefix(r"UNC\") {
        return Some(format!(r"\\{share}"));
    }
    let mut chars = rest.chars();
    let drive = chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.next() == Some(':');
    drive.then(|| rest.to_owned())
}

/// The facts file of one Cargo unit. The driver reads `out_dir` and
/// `extra_filename` (without its leading `-`, empty when absent) from rustc's
/// `--out-dir` and `-C extra-filename`; `korsai` reads them back from the
/// unit's artifact path, `<out_dir>/<name>[-<extra_filename>].<ext>`. Together
/// they are unique per unit, also for one target compiled for the host and for
/// `--target`, or with other features as a build-dependency.
#[must_use]
pub fn facts_file_name(crate_name: &str, out_dir: &Path, extra_filename: &str) -> String {
    let mut hash = StableHash::new();
    for component in out_dir.components() {
        hash = hash.field(component.as_os_str().as_encoded_bytes());
    }
    let hash = hash.field(extra_filename.as_bytes());
    format!("{crate_name}-{:016x}.json", hash.finish())
}

/// 64-bit FNV-1a. Unlike `DefaultHasher`, whose algorithm may change between Rust releases, it
/// gives the same value on every platform, build and run, so it can name files that `korsai`
/// and `korsai-driver` both compute, and values Cargo records between runs.
#[derive(Debug, Clone, Copy)]
#[must_use]
pub struct StableHash(u64);

impl StableHash {
    pub const fn new() -> StableHash {
        StableHash(0xcbf2_9ce4_8422_2325)
    }

    /// Adds `bytes` as they are.
    pub fn bytes(self, bytes: &[u8]) -> StableHash {
        let mut hash = self.0;
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        StableHash(hash)
    }

    /// Adds `bytes` after their length, so that consecutive fields cannot run into each other.
    pub fn field(self, bytes: &[u8]) -> StableHash {
        let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        self.bytes(&length.to_le_bytes()).bytes(bytes)
    }

    #[must_use]
    pub const fn finish(self) -> u64 {
        self.0
    }
}

impl Default for StableHash {
    fn default() -> StableHash {
        StableHash::new()
    }
}

#[derive(Debug, Clone, Default)]
pub struct CrateFacts {
    /// [`WIRE_VERSION`] of the driver that wrote the file; 0 when missing.
    pub wire_version: u32,
    pub package: String,
    pub target_src: String,
    pub role: Option<Role>,
    pub target_kind: TargetKind,
    pub is_test_harness: bool,
    pub modules: Vec<RawModule>,
    pub files: Vec<RawFile>,
    pub items: Vec<RawItem>,
    pub references: Vec<RawRef>,
    pub forwarders: Vec<RawForwarder>,
    pub accessors: Vec<RawAccessor>,
    pub clocks: Vec<RawClock>,
    pub clock_contexts: Vec<RawClockContext>,
    pub env_gate_calls: Vec<RawEnvGateCall>,
    pub swallowed_errors: Vec<RawSwallowedError>,
    pub blocking_calls: Vec<RawBlockingCall>,
    pub error_text_matches: Vec<RawErrorTextMatch>,
    pub traits: Vec<RawTraitInfo>,
    pub trait_impls: Vec<RawTraitImpl>,
    pub derive_used: Vec<CanonicalKey>,
    pub log_swallows: Vec<RawLogSwallow>,
    pub source_erasures: Vec<RawSourceErasure>,
    pub detached_tasks: Vec<RawDetachedTask>,
    pub held_across_await: Vec<RawHeldAcrossAwait>,
    pub stub_fns: Vec<RawStubFn>,
    pub config_fields: Vec<RawConfigField>,
    pub field_reads: Vec<RawFieldRead>,
    pub config_uses: Vec<RawConfigUse>,
    pub layer_fns: Vec<RawLayerFn>,
    pub layer_types: Vec<RawLayerType>,
    pub conversions: Vec<RawConversion>,
    pub reexports: Vec<RawReexport>,
    pub import_paths: Vec<RawImportPath>,
    pub bool_args: Vec<RawBoolArg>,
    pub body_hashes: Vec<RawBodyHash>,
    pub tuple_indexes: Vec<RawTupleIndex>,
    pub panic_sites: Vec<RawPanicSite>,
    pub dispatches: Vec<RawDispatch>,
    pub generic_params: Vec<RawGenericParam>,
    pub instantiations: Vec<RawInstantiation>,
    pub bound_sites: Vec<RawBoundSite>,
}

impl CrateFacts {
    /// Whether this unit is a production build target (normal role and not a test harness).
    #[must_use]
    pub fn is_production_unit(&self) -> bool {
        self.role.unwrap_or(Role::Normal) == Role::Normal && !self.is_test_harness
    }
}

/// A positional field read (`.0`) of the tuple that a workspace function declares as its
/// return type, on the call itself or on an immutable local bound to the call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawTupleIndex {
    pub file: String,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    pub callee: CanonicalKey,
    pub index: u32,
    pub test: bool,
}

/// A call that passes a `bool` written in the code to a `bool` parameter of a workspace
/// function.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawBoolArg {
    pub file: String,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    /// The last line of the call and the 1-based column after it.
    pub end: (u32, u32),
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    pub callee: CanonicalKey,
    /// Index of the parameter in the callee's signature, `self` included.
    pub param_index: u32,
    pub param_name: String,
    /// The argument as written (`true`, `flag`, `Self::FAST`).
    pub code: String,
    pub via: BoolArgVia,
    pub test: bool,
}

/// How a `bool` argument got its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum BoolArgVia {
    /// `true` or `false` written in the call.
    Literal,
    /// An immutable local bound to a literal (or to another such value).
    Local,
    /// A constant of the crate whose value is a literal.
    Const,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawModule {
    pub path: Vec<String>,
    pub file: Option<String>,
    pub lines: usize,
    pub generated: bool,
    pub inline_in_file: Option<(String, usize)>,
    pub test_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawFile {
    pub path: String,
    pub module: Vec<String>,
    pub test: bool,
    pub lines: usize,
    pub generated: bool,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawItem {
    pub key: CanonicalKey,
    pub name: String,
    pub owner: Vec<String>,
    pub kind: WireItemKind,
    pub parent: Option<CanonicalKey>,
    pub file: Option<String>,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    pub trait_impl: bool,
    pub takes_self: bool,
    pub own_test: bool,
    pub exported: bool,
    pub allow_dead_code: bool,
    #[serde(default)]
    pub dead_code_justified: bool,
    pub is_entry_or_ffi: bool,
    pub is_async: bool,
    /// Not `async`, but returns a future built from an `async` block in its body.
    #[serde(default)]
    pub async_like: bool,
    pub stringly_error: bool,
    #[serde(default)]
    pub from_macro: bool,
    #[serde(default)]
    pub is_cli_dto: bool,
    pub field: Option<WireFieldFacts>,
    /// The bare crate-root `#![allow(dead_code)]` that silences this item, if any.
    #[serde(default)]
    pub crate_allow: Option<RawCrateAllow>,
    #[serde(default)]
    pub visibility: WireVis,
    /// For `WireVis::Restricted`, the module path within which the item is visible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vis_scope: Option<Vec<String>>,
    /// The features that a production build needs to compile the item: those of each
    /// `cfg(feature = "..")` on it and on the items and modules around it, sorted.
    #[serde(default)]
    pub cfg_features: Vec<String>,
    /// Where the definition's visibility is written as a bare `pub`, for `korsai fix`.
    #[serde(default)]
    pub pub_at: Option<WirePoint>,
    /// The code of the definition, its body included and its attributes not: where it starts
    /// and the point after its end, for `korsai fix`. `None` when a macro wrote it.
    #[serde(default)]
    pub extent: Option<(WirePoint, WirePoint)>,
    /// Workspace structs, enums, unions, aliases and traits named by an exported non-body
    /// signature (a `pub` field, `pub const`/`static`, trait/trait item, or type generics).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sig_types: Vec<CanonicalKey>,
}

/// A place in a source file: a 1-based line and a 1-based column counted in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct WirePoint {
    pub line: u32,
    pub column: u32,
}

/// How far a definition's own visibility reaches. A trait impl member has the trait's.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum WireVis {
    /// `pub`.
    Public,
    /// `pub(crate)`, or `pub(in ..)` up to the crate root.
    Crate,
    /// `pub(super)` or `pub(in ..)` short of the crate root.
    Restricted,
    /// No `pub`; also an impl block, which has no visibility of its own.
    #[default]
    Private,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RawCrateAllow {
    pub file: Option<String>,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    /// Lint name the attribute allows: `dead_code`, `unused` or `warnings`.
    pub lint: String,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawRef {
    pub file: String,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    pub from: Vec<String>,
    pub holder: Option<CanonicalKey>,
    pub item: CanonicalKey,
    pub access: WireAccess,
    pub result: Option<WireAccess>,
    pub test: bool,
    #[serde(default)]
    pub offloaded: bool,
    /// Written inside a `macro_rules!` body (or other expansion) of another package; positioned
    /// at the user's call site. Counts for liveness and call graphs, not for module structure.
    #[serde(default)]
    pub foreign_macro: bool,
    /// Runs only with debug assertions on: under `#[cfg(debug_assertions)]`, in
    /// `if cfg!(debug_assertions)` or in a `debug_assert!`.
    #[serde(default)]
    pub debug_only: bool,
}

/// A place in production code that panics on some input: `unwrap`, `expect`, indexing, a
/// panicking macro, or a call of a known panicking API.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawPanicSite {
    pub file: String,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    /// The last line of the construct and the 1-based column after it.
    pub end: (u32, u32),
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    pub kind: WirePanicKind,
    /// What panics, as written: `Option::unwrap`, `panic!`, `assert_eq!`, `[]`.
    pub call: String,
    /// The workspace `macro_rules!` whose body writes the panic, where the site is a call of
    /// it.
    #[serde(default)]
    pub written_in: Option<RawMacroBody>,
    /// Features required by enclosing statement/expression `#[cfg(...)]` attributes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cfg_features: Vec<String>,
}

/// Where a workspace `macro_rules!` writes a panic in its body.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawMacroBody {
    /// The crate and the name of the macro with `!`, such as `dep::must!`.
    pub name: String,
    pub file: String,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    /// The last line of the construct and the 1-based column after it.
    pub end: (u32, u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WirePanicKind {
    Unwrap,
    /// `unwrap` or `expect` on what `Mutex::lock` or `RwLock::read` returns: it fails when an
    /// earlier holder of the lock panicked.
    Poisoned,
    Indexing,
    Macro,
    Assert,
    Call,
}

/// A call of a trait method that the type checker resolves to a workspace implementation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawDispatch {
    pub holder: CanonicalKey,
    pub callee: CanonicalKey,
}

/// A type parameter of a workspace function or type, where it is declared.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawGenericParam {
    pub param: WireParam,
    /// `T`, or `impl Trait` for an argument-position `impl Trait`.
    pub name: String,
    pub file: Option<String>,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    /// The parameter of a function is only the return type of an `Fn*` bound of the function.
    #[serde(default)]
    pub closure_output: bool,
    /// The parameter of a function has no bound beyond `Sized` and `Copy`, and appears only
    /// as a type argument of a type of another crate, in the signature and in the body.
    #[serde(default)]
    pub forwarded_only: bool,
}

/// A type parameter: the workspace item that declares it and its index in the generics of
/// that item, the parameters of its parent (an impl, a trait) first. A trait's `Self` has
/// index 0 and the trait as its owner.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct WireParam {
    pub owner: CanonicalKey,
    pub index: u32,
}

/// A type that code gives a type parameter of a workspace item: as an argument of a call,
/// a method call or a path, in the type of an expression, a signature, a field, an alias or
/// an impl header. Found once per parameter, argument and holder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawInstantiation {
    pub param: WireParam,
    pub arg: WireTyArg,
    pub file: String,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    pub test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum WireTyArg {
    /// A type without generic parameters in it.
    Type {
        /// The type as rustc prints it with full paths and without lifetimes.
        text: String,
        /// Equal for the same type in every unit.
        hash: u64,
        /// The workspace struct, enum or union it is, references peeled.
        key: Option<CanonicalKey>,
        kind: WireArgKind,
    },
    /// A type parameter of the code that gives the argument, passed on.
    Param(WireParam),
    /// A type that code cannot name or that depends on a type parameter: a closure, a
    /// function item, `impl Trait`, a projection, `Vec<T>`, or a parameter of an item
    /// without a key.
    Opaque,
}

/// A place that names a workspace trait as a bound: a bound on a type parameter, a coercion
/// to `dyn Trait`, or a bound korsai does not follow. Found once per trait, kind and holder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawBoundSite {
    pub trait_key: CanonicalKey,
    pub kind: WireBoundKind,
    pub file: String,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    pub test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum WireBoundKind {
    /// `T: Trait` or `impl Trait` in argument position: the parameter it bounds.
    Param(WireParam),
    /// A coercion to `dyn Trait` from the type that becomes the trait object.
    Dyn(WireTyArg),
    /// A bound whose types korsai does not record: on an associated type, on a return-position
    /// `impl Trait`, or on a type that is not a parameter.
    Untracked,
}

/// What a concrete argument is, for the arguments that do not count as a real use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum WireArgKind {
    Named,
    Unit,
    Never,
    PhantomData,
}

/// A function whose body only calls another function, passing its own parameters on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawForwarder {
    pub item: CanonicalKey,
    pub target: ForwardTarget,
    /// The fields of `self` the call goes through to reach its receiver (`self.a.b.len()`).
    pub fields: Vec<CanonicalKey>,
    /// For each argument of the call, the receiver first, the position of the parameter it
    /// passes on; `self` is position 0.
    #[serde(default)]
    pub arg_map: Vec<u32>,
    /// A hash of the callee's generic arguments and the forwarder's parameter types, equal in
    /// every unit: `Vec<A>::len` and `Vec<B>::len` differ, as do `into::<A>` and `into::<B>`.
    #[serde(default)]
    pub instance: u64,
    /// The body is a call only once `.clone()`, an `as` cast to the same type or `+ 0` is
    /// dropped.
    #[serde(default)]
    pub stripped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ForwardTarget {
    Workspace(CanonicalKey),
    /// A function outside the workspace by its crate and definition path, with an inherent
    /// impl named by its self type: `alloc::vec::Vec::len`.
    External(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawAccessor {
    pub item: CanonicalKey,
    pub lent: Vec<CanonicalKey>,
    pub copied: Vec<CanonicalKey>,
    pub stored: Vec<CanonicalKey>,
    pub to_read: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawClock {
    pub file: String,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    /// The last line of the construct and the 1-based column after it.
    pub end: (u32, u32),
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    pub call: String,
    pub in_test: bool,
    /// Whether this call reads a clock timestamp (`now`) rather than waiting (`sleep`).
    #[serde(default)]
    pub is_now: bool,
}

/// Whole-program context for `time-in-test` attached to a function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ClockContextKind {
    /// Pauses Tokio's clock (`start_paused = true`, `tokio::time::pause`, `tokio::time::advance`).
    Paused,
    /// Skipped in normal test runs (`#[ignore]`, or early-return on missing `std::env::var`).
    SkippedTest,
    /// Calls real external/async I/O that `start_paused = true` auto-advance breaks.
    RealIo,
    /// Reads the system wall clock (`std::time::Instant::now`, `SystemTime::now`, `chrono::{Utc, Local}::now`).
    WallClock,
    /// Returns a `bool`, `Option` or `Result` computed from `std::env::var`/`var_os` (a live-test gate helper).
    EnvGateHelper,
    /// Returns a `bool`, `Option` or `Result` without loops, calling another helper that may be an `EnvGateHelper`.
    EnvGateCandidate,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RawClockContext {
    pub holder: CanonicalKey,
    pub kind: ClockContextKind,
    /// Representative call name (`tokio::net::TcpListener::bind`, `std::time::Instant::now`), empty for `Paused`/`SkippedTest`/`EnvGateHelper`.
    pub call: String,
}

/// A `#[test]` that returns early on the result of a workspace helper (`if !live() { return; }`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RawEnvGateCall {
    pub test: CanonicalKey,
    pub helper: CanonicalKey,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawSwallowedError {
    pub file: String,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    /// The last line of the construct and the 1-based column after it.
    pub end: (u32, u32),
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    /// The discard as written, on one line (`let _pending = fallible()`).
    pub code: String,
    /// The discarded error type, by path (`std::io::Error`).
    pub error: String,
    pub in_test: bool,
    /// Features required by enclosing statement/expression `#[cfg(...)]` attributes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cfg_features: Vec<String>,
}

/// Code that tells the errors of a workspace function apart by their text.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawErrorTextMatch {
    pub file: String,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    /// The last line of the construct and the 1-based column after it.
    pub end: (u32, u32),
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    /// The function whose `Err` the text comes from.
    pub producer: CanonicalKey,
    /// How the text is inspected: `contains`, `starts_with`, `ends_with`, `==`, `!=` or `match`.
    pub method: String,
    /// The inspection as written, on one line (`e.to_string().contains("busy")`).
    pub code: String,
    /// The error type, by path.
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawBlockingCall {
    pub file: String,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    /// The last line of the construct and the 1-based column after it.
    pub end: (u32, u32),
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    pub call: String,
    pub in_async: bool,
    pub in_test: bool,
    /// Features required by enclosing statement/expression `#[cfg(...)]` attributes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cfg_features: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawTraitInfo {
    pub key: CanonicalKey,
    pub file: Option<String>,
    pub line: u32,
    /// 1-based character column of `line`.
    pub column: u32,
    pub exported: bool,
    pub has_members: bool,
    pub is_supertrait: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawTraitImpl {
    pub impl_key: CanonicalKey,
    pub trait_key: CanonicalKey,
    pub self_in_trait_crate: bool,
    pub is_blanket: bool,
    pub test: bool,
    /// The self type, references peeled, when it is a workspace struct, enum or union.
    #[serde(default)]
    pub self_key: Option<CanonicalKey>,
}

/// A `pub` name in one package for a definition of another workspace package.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RawReexport {
    /// The module of the `pub use` or `pub type`.
    pub module: Vec<String>,
    /// The name the re-export adds; `None` for a glob, a module or a crate.
    pub alias: Option<CanonicalKey>,
    /// The definition it names; `None` for a glob, a module or a crate.
    pub target: Option<CanonicalKey>,
    /// The package of the definition.
    pub target_package: String,
    pub kind: ReexportKind,
    pub file: Option<String>,
    pub line: u32,
    pub column: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ReexportKind {
    /// `pub use other::Item;`
    Use,
    /// `pub type Alias = other::Item;`
    TypeAlias,
    /// `pub use other::*;`, `pub use other::module;` or `pub use other;`.
    Glob,
}

/// A `use` of a workspace definition through the crate of another workspace package.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RawImportPath {
    /// The module of the `use`.
    pub module: Vec<String>,
    pub target: CanonicalKey,
    /// The package whose crate the path starts at.
    pub via: String,
    /// The path as written, the crate name first.
    pub written: Vec<String>,
    pub file: Option<String>,
    pub line: u32,
    pub column: u32,
}

/// An error handled only by logging it, after which the code goes on as if the call had
/// succeeded (`log-and-swallow`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawLogSwallow {
    pub file: String,
    pub line: u32,
    pub column: u32,
    /// The last line of the construct and the 1-based column after it.
    pub end: (u32, u32),
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    /// `match arm`, `if let Err`, `unwrap_or_else(|e| ..)`, ...
    pub shape: String,
    /// The error type, by path (`std::io::Error`).
    pub error: String,
    /// The function or method the error came from (`std::fs::read_to_string`), or the local
    /// holding it in backticks; `None` when neither is known.
    pub call: Option<String>,
    /// The logging macro (`log::warn!`, `tracing::error!`, `eprintln!`).
    pub logger: String,
    /// What happens after logging: "continues", "returns \`Ok(())\`", "continues with \`None\`".
    pub outcome: String,
    /// Why `?` was available: "it returns \`Result\`".
    pub returns: String,
}

/// An error converted in a way that drops its `source()` chain (`error-source-erasure`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawSourceErasure {
    pub file: String,
    pub line: u32,
    pub column: u32,
    /// The last line of the construct and the 1-based column after it.
    pub end: (u32, u32),
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    /// The error type converted, by path.
    pub error: String,
    pub call: Option<String>,
    /// The error type it is converted into.
    pub target: String,
    /// How the error is erased: `` `to_string()` ``, `` `format!` ``, `` `anyhow::anyhow!` ``, `` `|_|` ``.
    pub via: String,
    /// Evidence that `target` could have kept the error as its source.
    pub holds: String,
    /// Where the conversion is written: "`map_err`", "the `Err` arm", "the `if let Err` branch".
    #[serde(default)]
    pub shape: String,
}

/// A spawned task or thread whose fallible output is lost: its handle is dropped.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawDetachedTask {
    pub file: String,
    pub line: u32,
    pub column: u32,
    /// The last line of the construct and the 1-based column after it.
    pub end: (u32, u32),
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    /// The resolved spawner, `tokio::spawn` or `std::thread::spawn`.
    pub spawner: String,
    /// The task's output type, `Result<(), anyhow::Error>`.
    pub output: String,
    /// How the handle is lost: dropped at the end of its statement, discarded by `let _ =`,
    /// bound to an unused `_name`, passed to `drop`, or detached by `.detach()`.
    pub dropped: String,
    /// What the task runs, when it is a call: `worker::Worker::run`.
    pub runs: Option<String>,
    /// Why an `Option` output counts as a failure (`?` on an `Option` in the task body).
    pub option_failure: Option<u32>,
}

/// A function whose whole body is a constant "success" value while it ignores parameters.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawStubFn {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub module: Vec<String>,
    pub item: CanonicalKey,
    /// The constant the body returns, as written (`Ok(())`, `Vec::new()`).
    pub returns: String,
    /// Parameters the body ignores, as written (`_input`, `request`).
    pub unused: Vec<String>,
    /// The comment line in or above the function that calls it a placeholder
    /// (`In a real implementation, this would ...`).
    pub marker: String,
    /// Implements a trait method.
    pub trait_impl: bool,
}

/// A named field of a struct or enum variant that a derived `serde::Deserialize` or clap
/// parser fills in from user input.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawConfigField {
    pub field: CanonicalKey,
    /// The struct or enum the derive is on.
    pub owner: CanonicalKey,
    /// `Config` for a struct, `Command::Serve` for an enum variant.
    pub owner_name: String,
    pub source: ConfigSource,
    pub file: Option<String>,
    pub line: u32,
    pub column: u32,
    /// `#[serde(skip)]`, `#[serde(skip_deserializing)]` or `#[arg(skip)]`: not read from input.
    pub skipped: bool,
    /// `#[serde(flatten)]` or `#[command(flatten)]`: the nested type's own fields are judged.
    pub flatten: bool,
    /// `#[allow(dead_code)]`/`#[expect(dead_code)]` with a reason (or another justified allow).
    pub justified: bool,
    /// The owner is reachable from the crate's public API.
    pub exported: bool,
    /// Workspace types named in the field's type, which the derive deserializes too.
    pub nested: Vec<CanonicalKey>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ConfigSource {
    Deserialize,
    Clap,
}

/// The first read of a workspace struct or variant field in one unit: a field projection
/// (`x.field`) or a struct pattern, outside derive-generated code.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawFieldRead {
    pub field: CanonicalKey,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub test: bool,
}

/// A workspace type that production code deserializes (`Load`) or serializes (`Output`)
/// through a callee bounded by a config or `Serialize` trait, or loads through a handler
/// parameter such as `axum::Json<T>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RawConfigUse {
    pub owner: CanonicalKey,
    pub output: bool,
    /// The callee belongs to a configuration crate (`toml`, `config`, `figment`, `envy`, ...).
    pub config_crate: bool,
}

/// Where a function lives for `pass-through-layer`: an inherent impl's self type, or a module.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum WireLayer {
    Type(CanonicalKey),
    Trait(CanonicalKey),
    Module { package: String, path: Vec<String> },
}

/// A production inherent method or free function with a body.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawLayerFn {
    pub item: CanonicalKey,
    pub layer: WireLayer,
    /// Visible outside its own module (`pub`, `pub(crate)`, `pub(super)`, ...).
    pub visible: bool,
    /// Reachable from the crate's public API.
    pub exported: bool,
    /// An associated function without `self` that returns `Self` (or `Result`/`Option` of it).
    pub constructor: bool,
    /// The workspace function its body only forwards to, with that function's layer.
    pub target: Option<(CanonicalKey, WireLayer)>,
    pub file: Option<String>,
    pub line: u32,
    pub column: u32,
    /// The workspace structs, enums, unions, aliases and traits that its signature names:
    /// parameters, return type, generic arguments and bounds.
    #[serde(default)]
    pub sig_types: Vec<CanonicalKey>,
    /// The body checks its input: it branches, builds a `None` or an `Err`, or, for a
    /// constructor, returns `Option` or `Result` of `Self`.
    #[serde(default)]
    pub validates: bool,
    /// The body is more than one expression over a field of `self`: it has control flow or a
    /// closure, calls a function or method that is neither on such a field nor a constructor
    /// of `Self`, or reads `self` itself, a parameter, a local or a static.
    #[serde(default)]
    pub own_work: bool,
}

/// A workspace struct or enum that holds inherent functions, as a `pass-through-layer` candidate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawLayerType {
    pub key: CanonicalKey,
    pub file: Option<String>,
    pub line: u32,
    pub column: u32,
    /// A struct with exactly one field.
    pub newtype: bool,
    /// Implements `Deref` or `DerefMut`.
    pub deref: bool,
}

/// A production impl of a std conversion trait for a workspace struct, enum or union.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RawConversion {
    pub target: CanonicalKey,
    pub via: ConversionTrait,
    /// The conversion function checks its input, as in [`RawLayerFn::validates`].
    pub validates: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ConversionTrait {
    From,
    TryFrom,
    FromStr,
}

/// The fingerprint of a production function's signature and body (`duplicate-body`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawBodyHash {
    pub item: CanonicalKey,
    /// Equal for two functions that differ only in the names of locals and in how paths are
    /// written.
    pub exact: u64,
    /// Like `exact`, but also equal when literal values differ or the operands of a
    /// commutative operator on primitive types are swapped.
    pub near: u64,
    /// The expressions in the body.
    pub size: u32,
}

/// One `.await` suspension site across which a guard remains alive.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RawAwaitSite {
    pub file: String,
    pub line: u32,
    pub column: u32,
}

/// A non-suspendable guard (tracing span guard, sync lock guard, `RefCell` borrow, or
/// modeled guard type) kept alive across one or more `.await` points in production async code.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawHeldAcrossAwait {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub end: (u32, u32),
    pub module: Vec<String>,
    pub holder: Option<CanonicalKey>,
    pub guard_type: String,
    pub await_sites: Vec<RawAwaitSite>,
}

#[derive(Serialize)]
struct CompactKeyRef<'a>(u32, u32, u8, &'a str);

#[derive(Deserialize)]
struct CompactKey(u32, u32, u8, String);

#[derive(Clone, Copy, Serialize, Deserialize)]
struct CompactRef(u32, u32, u32, u32, Option<u32>, u32, u16);

#[derive(Serialize)]
struct CompactItemRef<'a> {
    k: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    n: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    o: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kd: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    p: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    f: Option<u32>,
    l: u32,
    c: u32,
    #[serde(skip_serializing_if = "is_zero_u16")]
    fl: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    fd: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ca: Option<&'a RawCrateAllow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vs: Option<u32>,
    #[serde(skip_serializing_if = "slice_is_empty")]
    cf: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    pa: Option<(u32, u32)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ex: Option<(u32, u32, u32, u32)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    st: Vec<u32>,
}

#[derive(Deserialize)]
struct CompactItem {
    k: u32,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    o: Option<u32>,
    #[serde(default)]
    kd: Option<u8>,
    #[serde(default)]
    p: Option<u32>,
    #[serde(default)]
    f: Option<u32>,
    l: u32,
    c: u32,
    #[serde(default)]
    fl: u16,
    #[serde(default)]
    fd: Option<u8>,
    #[serde(default)]
    ca: Option<RawCrateAllow>,
    #[serde(default)]
    vs: Option<u32>,
    #[serde(default)]
    cf: Vec<String>,
    #[serde(default)]
    pa: Option<(u32, u32)>,
    #[serde(default)]
    ex: Option<(u32, u32, u32, u32)>,
    #[serde(default)]
    st: Vec<u32>,
}

#[derive(Serialize)]
struct CompactCrateFactsRef<'a> {
    wire_version: u32,
    package: &'a str,
    target_src: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<Role>,
    target_kind: TargetKind,
    #[serde(skip_serializing_if = "is_false")]
    is_test_harness: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    str_tbl: Vec<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    mod_tbl: Vec<&'a [String]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    key_tbl: Vec<CompactKeyRef<'a>>,
    #[serde(skip_serializing_if = "slice_is_empty")]
    modules: &'a [RawModule],
    #[serde(skip_serializing_if = "slice_is_empty")]
    files: &'a [RawFile],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    items: Vec<CompactItemRef<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    references: Vec<CompactRef>,
    #[serde(skip_serializing_if = "slice_is_empty")]
    forwarders: &'a [RawForwarder],
    #[serde(skip_serializing_if = "slice_is_empty")]
    accessors: &'a [RawAccessor],
    #[serde(skip_serializing_if = "slice_is_empty")]
    clocks: &'a [RawClock],
    #[serde(skip_serializing_if = "slice_is_empty")]
    clock_contexts: &'a [RawClockContext],
    #[serde(skip_serializing_if = "slice_is_empty")]
    env_gate_calls: &'a [RawEnvGateCall],
    #[serde(skip_serializing_if = "slice_is_empty")]
    swallowed_errors: &'a [RawSwallowedError],
    #[serde(skip_serializing_if = "slice_is_empty")]
    blocking_calls: &'a [RawBlockingCall],
    #[serde(skip_serializing_if = "slice_is_empty")]
    error_text_matches: &'a [RawErrorTextMatch],
    #[serde(skip_serializing_if = "slice_is_empty")]
    traits: &'a [RawTraitInfo],
    #[serde(skip_serializing_if = "slice_is_empty")]
    trait_impls: &'a [RawTraitImpl],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    derive_used: Vec<u32>,
    #[serde(skip_serializing_if = "slice_is_empty")]
    log_swallows: &'a [RawLogSwallow],
    #[serde(skip_serializing_if = "slice_is_empty")]
    source_erasures: &'a [RawSourceErasure],
    #[serde(skip_serializing_if = "slice_is_empty")]
    detached_tasks: &'a [RawDetachedTask],
    #[serde(skip_serializing_if = "slice_is_empty")]
    held_across_await: &'a [RawHeldAcrossAwait],
    #[serde(skip_serializing_if = "slice_is_empty")]
    stub_fns: &'a [RawStubFn],
    #[serde(skip_serializing_if = "slice_is_empty")]
    config_fields: &'a [RawConfigField],
    #[serde(skip_serializing_if = "slice_is_empty")]
    field_reads: &'a [RawFieldRead],
    #[serde(skip_serializing_if = "slice_is_empty")]
    config_uses: &'a [RawConfigUse],
    #[serde(skip_serializing_if = "slice_is_empty")]
    layer_fns: &'a [RawLayerFn],
    #[serde(skip_serializing_if = "slice_is_empty")]
    layer_types: &'a [RawLayerType],
    #[serde(skip_serializing_if = "slice_is_empty")]
    conversions: &'a [RawConversion],
    #[serde(skip_serializing_if = "slice_is_empty")]
    reexports: &'a [RawReexport],
    #[serde(skip_serializing_if = "slice_is_empty")]
    import_paths: &'a [RawImportPath],
    #[serde(skip_serializing_if = "slice_is_empty")]
    bool_args: &'a [RawBoolArg],
    #[serde(skip_serializing_if = "slice_is_empty")]
    body_hashes: &'a [RawBodyHash],
    #[serde(skip_serializing_if = "slice_is_empty")]
    tuple_indexes: &'a [RawTupleIndex],
    #[serde(skip_serializing_if = "slice_is_empty")]
    panic_sites: &'a [RawPanicSite],
    #[serde(skip_serializing_if = "slice_is_empty")]
    dispatches: &'a [RawDispatch],
    #[serde(skip_serializing_if = "slice_is_empty")]
    generic_params: &'a [RawGenericParam],
    #[serde(skip_serializing_if = "slice_is_empty")]
    instantiations: &'a [RawInstantiation],
    #[serde(skip_serializing_if = "slice_is_empty")]
    bound_sites: &'a [RawBoundSite],
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CompactCrateFacts {
    wire_version: u32,
    package: String,
    target_src: String,
    role: Option<Role>,
    target_kind: TargetKind,
    is_test_harness: bool,
    str_tbl: Vec<String>,
    mod_tbl: Vec<Vec<String>>,
    key_tbl: Vec<CompactKey>,
    modules: Vec<RawModule>,
    files: Vec<RawFile>,
    items: Vec<CompactItem>,
    references: Vec<CompactRef>,
    forwarders: Vec<RawForwarder>,
    accessors: Vec<RawAccessor>,
    clocks: Vec<RawClock>,
    clock_contexts: Vec<RawClockContext>,
    env_gate_calls: Vec<RawEnvGateCall>,
    swallowed_errors: Vec<RawSwallowedError>,
    blocking_calls: Vec<RawBlockingCall>,
    error_text_matches: Vec<RawErrorTextMatch>,
    traits: Vec<RawTraitInfo>,
    trait_impls: Vec<RawTraitImpl>,
    derive_used: Vec<u32>,
    log_swallows: Vec<RawLogSwallow>,
    source_erasures: Vec<RawSourceErasure>,
    detached_tasks: Vec<RawDetachedTask>,
    held_across_await: Vec<RawHeldAcrossAwait>,
    stub_fns: Vec<RawStubFn>,
    config_fields: Vec<RawConfigField>,
    field_reads: Vec<RawFieldRead>,
    config_uses: Vec<RawConfigUse>,
    layer_fns: Vec<RawLayerFn>,
    layer_types: Vec<RawLayerType>,
    conversions: Vec<RawConversion>,
    reexports: Vec<RawReexport>,
    import_paths: Vec<RawImportPath>,
    bool_args: Vec<RawBoolArg>,
    body_hashes: Vec<RawBodyHash>,
    tuple_indexes: Vec<RawTupleIndex>,
    panic_sites: Vec<RawPanicSite>,
    dispatches: Vec<RawDispatch>,
    generic_params: Vec<RawGenericParam>,
    instantiations: Vec<RawInstantiation>,
    bound_sites: Vec<RawBoundSite>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(value: &bool) -> bool {
    !*value
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero_u16(value: &u16) -> bool {
    *value == 0
}

fn slice_is_empty<T>(slice: &[T]) -> bool {
    slice.is_empty()
}

fn item_kind_to_u8(kind: WireItemKind) -> u8 {
    match kind {
        WireItemKind::Type => 0,
        WireItemKind::Impl => 1,
        WireItemKind::Function => 2,
        WireItemKind::Field => 3,
        WireItemKind::Variant => 4,
        WireItemKind::Constant => 5,
    }
}

fn item_kind_from_u8(code: u8) -> Result<WireItemKind, &'static str> {
    match code {
        0 => Ok(WireItemKind::Type),
        1 => Ok(WireItemKind::Impl),
        2 => Ok(WireItemKind::Function),
        3 => Ok(WireItemKind::Field),
        4 => Ok(WireItemKind::Variant),
        5 => Ok(WireItemKind::Constant),
        _ => Err("invalid WireItemKind code"),
    }
}

fn access_to_u8(access: WireAccess) -> u8 {
    match access {
        WireAccess::CopyOrRead => 0,
        WireAccess::SharedBorrow => 1,
        WireAccess::MethodCall => 2,
        WireAccess::Work => 3,
    }
}

fn access_from_u8(code: u8) -> Result<WireAccess, &'static str> {
    match code {
        0 => Ok(WireAccess::CopyOrRead),
        1 => Ok(WireAccess::SharedBorrow),
        2 => Ok(WireAccess::MethodCall),
        3 => Ok(WireAccess::Work),
        _ => Err("invalid WireAccess code"),
    }
}

fn vis_to_u16(vis: WireVis) -> u16 {
    match vis {
        WireVis::Private => 0,
        WireVis::Public => 1,
        WireVis::Crate => 2,
        WireVis::Restricted => 3,
    }
}

fn vis_from_u16(code: u16) -> Result<WireVis, &'static str> {
    match code {
        0 => Ok(WireVis::Private),
        1 => Ok(WireVis::Public),
        2 => Ok(WireVis::Crate),
        3 => Ok(WireVis::Restricted),
        _ => Err("invalid WireVis code"),
    }
}

fn field_facts_to_u8(facts: WireFieldFacts) -> u8 {
    let shape = match facts.shape {
        WireShape::Nothing => 0,
        WireShape::Scalar => 1,
        WireShape::Plain => 2,
        WireShape::Other => 3,
    };
    shape | (u8::from(facts.may_escape) << 2)
}

fn field_facts_from_u8(code: u8) -> Result<WireFieldFacts, &'static str> {
    if code >= 8 {
        return Err("invalid WireFieldFacts code");
    }
    let shape = match code & 0b11 {
        0 => WireShape::Nothing,
        1 => WireShape::Scalar,
        2 => WireShape::Plain,
        _ => WireShape::Other,
    };
    Ok(WireFieldFacts {
        shape,
        may_escape: (code & 0b100) != 0,
    })
}

fn pack_item_flags(item: &RawItem) -> u16 {
    u16::from(item.trait_impl)
        | (u16::from(item.takes_self) << 1)
        | (u16::from(item.own_test) << 2)
        | (u16::from(item.exported) << 3)
        | (u16::from(item.allow_dead_code) << 4)
        | (u16::from(item.dead_code_justified) << 5)
        | (u16::from(item.is_entry_or_ffi) << 6)
        | (u16::from(item.is_async) << 7)
        | (u16::from(item.async_like) << 8)
        | (u16::from(item.stringly_error) << 9)
        | (u16::from(item.from_macro) << 10)
        | (u16::from(item.is_cli_dto) << 11)
        | (vis_to_u16(item.visibility) << 12)
}

fn pack_ref_meta(reference: &RawRef) -> u16 {
    let access = u16::from(access_to_u8(reference.access));
    let result = match reference.result {
        None => 0,
        Some(res) => u16::from(access_to_u8(res)) + 1,
    };
    access
        | (result << 2)
        | (u16::from(reference.test) << 5)
        | (u16::from(reference.offloaded) << 6)
        | (u16::from(reference.foreign_macro) << 7)
        | (u16::from(reference.debug_only) << 8)
}

/// Deterministic append-only interner used when serializing [`CrateFacts`].
/// Indices are assigned strictly in order of first appearance, never by map iteration.
#[derive(Default)]
struct WireInterner<'a> {
    str_map: HashMap<&'a str, u32>,
    strings: Vec<&'a str>,
    mod_map: HashMap<&'a [String], u32>,
    modules: Vec<&'a [String]>,
    key_map: HashMap<&'a CanonicalKey, u32>,
    keys: Vec<CompactKeyRef<'a>>,
}

impl<'a> WireInterner<'a> {
    fn string(&mut self, value: &'a str) -> Result<u32, &'static str> {
        if let Some(&id) = self.str_map.get(value) {
            return Ok(id);
        }
        let id = u32::try_from(self.strings.len()).map_err(|_| "string table overflow")?;
        self.strings.push(value);
        self.str_map.insert(value, id);
        Ok(id)
    }

    fn module(&mut self, path: &'a [String]) -> Result<u32, &'static str> {
        if let Some(&id) = self.mod_map.get(path) {
            return Ok(id);
        }
        let id = u32::try_from(self.modules.len()).map_err(|_| "module table overflow")?;
        self.modules.push(path);
        self.mod_map.insert(path, id);
        Ok(id)
    }

    fn key(&mut self, key: &'a CanonicalKey) -> Result<u32, &'static str> {
        if let Some(&id) = self.key_map.get(key) {
            return Ok(id);
        }
        let package = self.string(&key.package)?;
        let module = self.module(&key.module)?;
        let kind = item_kind_to_u8(key.kind);
        let id = u32::try_from(self.keys.len()).map_err(|_| "key table overflow")?;
        self.keys
            .push(CompactKeyRef(package, module, kind, &key.name));
        self.key_map.insert(key, id);
        Ok(id)
    }
}

fn pack_item<'a>(
    interner: &mut WireInterner<'a>,
    item: &'a RawItem,
) -> Result<CompactItemRef<'a>, &'static str> {
    let key_id = interner.key(&item.key)?;
    let name_override = (item.name != item.key.name).then_some(item.name.as_str());
    let owner_override = if item.owner == item.key.module {
        None
    } else {
        Some(interner.module(&item.owner)?)
    };
    let kind_override = (item.kind != item.key.kind).then_some(item_kind_to_u8(item.kind));
    let parent_id = item
        .parent
        .as_ref()
        .map(|key| interner.key(key))
        .transpose()?;
    let file_id = item
        .file
        .as_deref()
        .map(|file| interner.string(file))
        .transpose()?;
    let vis_scope = item
        .vis_scope
        .as_deref()
        .map(|scope| interner.module(scope))
        .transpose()?;
    let sig_types = item
        .sig_types
        .iter()
        .map(|key| interner.key(key))
        .collect::<Result<Vec<u32>, _>>()?;
    Ok(CompactItemRef {
        k: key_id,
        n: name_override,
        o: owner_override,
        kd: kind_override,
        p: parent_id,
        f: file_id,
        l: item.line,
        c: item.column,
        fl: pack_item_flags(item),
        fd: item.field.map(field_facts_to_u8),
        ca: item.crate_allow.as_ref(),
        vs: vis_scope,
        cf: &item.cfg_features,
        pa: item.pub_at.map(|pt| (pt.line, pt.column)),
        ex: item
            .extent
            .map(|(start, end)| (start.line, start.column, end.line, end.column)),
        st: sig_types,
    })
}

fn pack_ref<'a>(
    interner: &mut WireInterner<'a>,
    reference: &'a RawRef,
) -> Result<CompactRef, &'static str> {
    let file = interner.string(&reference.file)?;
    let from = interner.module(&reference.from)?;
    let holder = reference
        .holder
        .as_ref()
        .map(|key| interner.key(key))
        .transpose()?;
    let item = interner.key(&reference.item)?;
    Ok(CompactRef(
        file,
        reference.line,
        reference.column,
        from,
        holder,
        item,
        pack_ref_meta(reference),
    ))
}

fn lookup<'a, T>(table: &'a [T], id: u32, label: &'static str) -> Result<&'a T, String> {
    usize::try_from(id)
        .ok()
        .and_then(|idx| table.get(idx))
        .ok_or_else(|| format!("invalid {label} index {id}"))
}

fn resolve_keys(
    strings: &[String],
    modules: &[Vec<String>],
    raw_keys: Vec<CompactKey>,
) -> Result<Vec<CanonicalKey>, String> {
    let mut keys = Vec::with_capacity(raw_keys.len());
    for CompactKey(pkg_id, mod_id, kind_code, name) in raw_keys {
        let package = lookup(strings, pkg_id, "string")?.clone();
        let module = lookup(modules, mod_id, "module")?.clone();
        let kind = item_kind_from_u8(kind_code).map_err(str::to_owned)?;
        keys.push(CanonicalKey {
            package,
            module,
            kind,
            name,
        });
    }
    Ok(keys)
}

fn unpack_item(
    item: CompactItem,
    strings: &[String],
    modules: &[Vec<String>],
    keys: &[CanonicalKey],
) -> Result<RawItem, String> {
    if (item.fl >> 14) != 0 {
        return Err(format!("invalid item flags {}", item.fl));
    }
    let key = lookup(keys, item.k, "key")?.clone();
    let name = item.n.unwrap_or_else(|| key.name.clone());
    let owner = match item.o {
        Some(id) => lookup(modules, id, "module")?.clone(),
        None => key.module.clone(),
    };
    let kind = match item.kd {
        Some(code) => item_kind_from_u8(code).map_err(str::to_owned)?,
        None => key.kind,
    };
    let parent = item
        .p
        .map(|id| lookup(keys, id, "key").cloned())
        .transpose()?;
    let file = item
        .f
        .map(|id| lookup(strings, id, "string").cloned())
        .transpose()?;
    let field = item
        .fd
        .map(|code| field_facts_from_u8(code).map_err(str::to_owned))
        .transpose()?;
    let visibility = vis_from_u16((item.fl >> 12) & 0b11).map_err(str::to_owned)?;
    let vis_scope = item
        .vs
        .map(|id| lookup(modules, id, "module").cloned())
        .transpose()?;
    let sig_types = item
        .st
        .into_iter()
        .map(|id| lookup(keys, id, "key").cloned())
        .collect::<Result<Vec<_>, _>>()?;
    let fl = item.fl;
    Ok(RawItem {
        key,
        name,
        owner,
        kind,
        parent,
        file,
        line: item.l,
        column: item.c,
        trait_impl: (fl & 1) != 0,
        takes_self: (fl & (1 << 1)) != 0,
        own_test: (fl & (1 << 2)) != 0,
        exported: (fl & (1 << 3)) != 0,
        allow_dead_code: (fl & (1 << 4)) != 0,
        dead_code_justified: (fl & (1 << 5)) != 0,
        is_entry_or_ffi: (fl & (1 << 6)) != 0,
        is_async: (fl & (1 << 7)) != 0,
        async_like: (fl & (1 << 8)) != 0,
        stringly_error: (fl & (1 << 9)) != 0,
        from_macro: (fl & (1 << 10)) != 0,
        is_cli_dto: (fl & (1 << 11)) != 0,
        field,
        crate_allow: item.ca,
        visibility,
        vis_scope,
        cfg_features: item.cf,
        pub_at: item.pa.map(|(line, column)| WirePoint { line, column }),
        extent: item.ex.map(|(sl, sc, el, ec)| {
            (
                WirePoint {
                    line: sl,
                    column: sc,
                },
                WirePoint {
                    line: el,
                    column: ec,
                },
            )
        }),
        sig_types,
    })
}

fn unpack_ref(
    reference: CompactRef,
    strings: &[String],
    modules: &[Vec<String>],
    keys: &[CanonicalKey],
) -> Result<RawRef, String> {
    let CompactRef(file_id, line, column, from_id, holder_id, item_id, meta) = reference;
    if (meta >> 9) != 0 {
        return Err(format!("invalid reference flags {meta}"));
    }
    let access_code = u8::try_from(meta & 0b11).map_err(|_| "invalid access code".to_owned())?;
    let access = access_from_u8(access_code).map_err(str::to_owned)?;
    let result_code =
        u8::try_from((meta >> 2) & 0b111).map_err(|_| "invalid result code".to_owned())?;
    let result = match result_code {
        0 => None,
        1..=4 => Some(access_from_u8(result_code - 1).map_err(str::to_owned)?),
        _ => return Err(format!("invalid reference result code {result_code}")),
    };
    let file = lookup(strings, file_id, "string")?.clone();
    let from = lookup(modules, from_id, "module")?.clone();
    let holder = holder_id
        .map(|id| lookup(keys, id, "key").cloned())
        .transpose()?;
    let item = lookup(keys, item_id, "key")?.clone();
    Ok(RawRef {
        file,
        line,
        column,
        from,
        holder,
        item,
        access,
        result,
        test: (meta & (1 << 5)) != 0,
        offloaded: (meta & (1 << 6)) != 0,
        foreign_macro: (meta & (1 << 7)) != 0,
        debug_only: (meta & (1 << 8)) != 0,
    })
}

impl Serialize for CrateFacts {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut interner = WireInterner::default();
        let items = self
            .items
            .iter()
            .map(|item| pack_item(&mut interner, item))
            .collect::<Result<Vec<_>, _>>()
            .map_err(serde::ser::Error::custom)?;
        let references = self
            .references
            .iter()
            .map(|reference| pack_ref(&mut interner, reference))
            .collect::<Result<Vec<_>, _>>()
            .map_err(serde::ser::Error::custom)?;
        let derive_used = self
            .derive_used
            .iter()
            .map(|key| interner.key(key))
            .collect::<Result<Vec<_>, _>>()
            .map_err(serde::ser::Error::custom)?;
        let compact = CompactCrateFactsRef {
            wire_version: self.wire_version,
            package: &self.package,
            target_src: &self.target_src,
            role: self.role,
            target_kind: self.target_kind,
            is_test_harness: self.is_test_harness,
            str_tbl: interner.strings,
            mod_tbl: interner.modules,
            key_tbl: interner.keys,
            modules: &self.modules,
            files: &self.files,
            items,
            references,
            forwarders: &self.forwarders,
            accessors: &self.accessors,
            clocks: &self.clocks,
            clock_contexts: &self.clock_contexts,
            env_gate_calls: &self.env_gate_calls,
            swallowed_errors: &self.swallowed_errors,
            blocking_calls: &self.blocking_calls,
            error_text_matches: &self.error_text_matches,
            traits: &self.traits,
            trait_impls: &self.trait_impls,
            derive_used,
            log_swallows: &self.log_swallows,
            source_erasures: &self.source_erasures,
            detached_tasks: &self.detached_tasks,
            held_across_await: &self.held_across_await,
            stub_fns: &self.stub_fns,
            config_fields: &self.config_fields,
            field_reads: &self.field_reads,
            config_uses: &self.config_uses,
            layer_fns: &self.layer_fns,
            layer_types: &self.layer_types,
            conversions: &self.conversions,
            reexports: &self.reexports,
            import_paths: &self.import_paths,
            bool_args: &self.bool_args,
            body_hashes: &self.body_hashes,
            tuple_indexes: &self.tuple_indexes,
            panic_sites: &self.panic_sites,
            dispatches: &self.dispatches,
            generic_params: &self.generic_params,
            instantiations: &self.instantiations,
            bound_sites: &self.bound_sites,
        };
        compact.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for CrateFacts {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let compact = CompactCrateFacts::deserialize(deserializer)?;
        let keys = resolve_keys(&compact.str_tbl, &compact.mod_tbl, compact.key_tbl)
            .map_err(serde::de::Error::custom)?;
        let items = compact
            .items
            .into_iter()
            .map(|item| unpack_item(item, &compact.str_tbl, &compact.mod_tbl, &keys))
            .collect::<Result<Vec<_>, _>>()
            .map_err(serde::de::Error::custom)?;
        let references = compact
            .references
            .into_iter()
            .map(|reference| unpack_ref(reference, &compact.str_tbl, &compact.mod_tbl, &keys))
            .collect::<Result<Vec<_>, _>>()
            .map_err(serde::de::Error::custom)?;
        let derive_used = compact
            .derive_used
            .into_iter()
            .map(|id| lookup(&keys, id, "key").cloned())
            .collect::<Result<Vec<_>, _>>()
            .map_err(serde::de::Error::custom)?;
        Ok(CrateFacts {
            wire_version: compact.wire_version,
            package: compact.package,
            target_src: compact.target_src,
            role: compact.role,
            target_kind: compact.target_kind,
            is_test_harness: compact.is_test_harness,
            modules: compact.modules,
            files: compact.files,
            items,
            references,
            forwarders: compact.forwarders,
            accessors: compact.accessors,
            clocks: compact.clocks,
            clock_contexts: compact.clock_contexts,
            env_gate_calls: compact.env_gate_calls,
            swallowed_errors: compact.swallowed_errors,
            blocking_calls: compact.blocking_calls,
            error_text_matches: compact.error_text_matches,
            traits: compact.traits,
            trait_impls: compact.trait_impls,
            derive_used,
            log_swallows: compact.log_swallows,
            source_erasures: compact.source_erasures,
            detached_tasks: compact.detached_tasks,
            held_across_await: compact.held_across_await,
            stub_fns: compact.stub_fns,
            config_fields: compact.config_fields,
            field_reads: compact.field_reads,
            config_uses: compact.config_uses,
            layer_fns: compact.layer_fns,
            layer_types: compact.layer_types,
            conversions: compact.conversions,
            reexports: compact.reexports,
            import_paths: compact.import_paths,
            bool_args: compact.bool_args,
            body_hashes: compact.body_hashes,
            tuple_indexes: compact.tuple_indexes,
            panic_sites: compact.panic_sites,
            dispatches: compact.dispatches,
            generic_params: compact.generic_params,
            instantiations: compact.instantiations,
            bound_sites: compact.bound_sites,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_prefixes_come_off_drive_and_share_paths_only() {
        assert_eq!(
            without_verbatim_prefix(r"\\?\C:\work\src\lib.rs").as_deref(),
            Some(r"C:\work\src\lib.rs")
        );
        assert_eq!(
            without_verbatim_prefix(r"\\?\UNC\server\share\src").as_deref(),
            Some(r"\\server\share\src")
        );
        assert_eq!(without_verbatim_prefix(r"\\?\Volume{1234}\src"), None);
        assert_eq!(without_verbatim_prefix(r"C:\work"), None);
        assert_eq!(without_verbatim_prefix("/home/work"), None);
    }

    fn key(pkg: &str, module: &[&str], kind: WireItemKind, name: &str) -> CanonicalKey {
        CanonicalKey {
            package: pkg.to_owned(),
            module: module.iter().map(|s| (*s).to_owned()).collect(),
            kind,
            name: name.to_owned(),
        }
    }

    fn base_item(item_key: CanonicalKey, line: u32, column: u32) -> RawItem {
        RawItem {
            name: item_key.name.clone(),
            owner: item_key.module.clone(),
            kind: item_key.kind,
            key: item_key,
            parent: None,
            file: None,
            line,
            column,
            trait_impl: false,
            takes_self: false,
            own_test: false,
            exported: false,
            allow_dead_code: false,
            dead_code_justified: false,
            is_entry_or_ffi: false,
            is_async: false,
            async_like: false,
            stringly_error: false,
            from_macro: false,
            is_cli_dto: false,
            field: None,
            crate_allow: None,
            visibility: WireVis::Private,
            vis_scope: None,
            cfg_features: Vec::new(),
            pub_at: None,
            extent: None,
            sig_types: Vec::new(),
        }
    }

    fn sample_items(keys: &[CanonicalKey; 6]) -> Vec<RawItem> {
        let [k_type, k_fn, k_field, k_const, k_impl, k_var] = keys;
        let default_item = base_item(k_type.clone(), 10, 5);
        let all_flags_item = RawItem {
            parent: Some(k_type.clone()),
            file: Some("src/net/http.rs".to_owned()),
            trait_impl: true,
            takes_self: true,
            own_test: true,
            exported: true,
            allow_dead_code: true,
            dead_code_justified: true,
            is_entry_or_ffi: true,
            is_async: true,
            async_like: true,
            stringly_error: true,
            from_macro: true,
            is_cli_dto: true,
            field: Some(WireFieldFacts {
                shape: WireShape::Scalar,
                may_escape: true,
            }),
            crate_allow: Some(RawCrateAllow {
                file: Some("src/lib.rs".to_owned()),
                line: 1,
                column: 1,
                lint: "dead_code".to_owned(),
            }),
            visibility: WireVis::Restricted,
            vis_scope: Some(vec!["net".to_owned()]),
            cfg_features: vec!["tls".to_owned()],
            pub_at: Some(WirePoint {
                line: 42,
                column: 5,
            }),
            extent: Some((
                WirePoint {
                    line: 42,
                    column: 5,
                },
                WirePoint {
                    line: 60,
                    column: 6,
                },
            )),
            sig_types: vec![k_type.clone(), k_const.clone()],
            ..base_item(k_fn.clone(), 42, 9)
        };
        let override_item = RawItem {
            name: "custom_name".to_owned(),
            owner: vec!["other".to_owned()],
            kind: WireItemKind::Constant,
            parent: Some(k_type.clone()),
            file: Some("src/net/http.rs".to_owned()),
            exported: true,
            field: Some(WireFieldFacts {
                shape: WireShape::Nothing,
                may_escape: false,
            }),
            visibility: WireVis::Public,
            ..base_item(k_field.clone(), 12, 5)
        };
        let crate_vis_item = RawItem {
            file: Some("src/net/mod.rs".to_owned()),
            field: Some(WireFieldFacts {
                shape: WireShape::Plain,
                may_escape: true,
            }),
            visibility: WireVis::Crate,
            ..base_item(k_impl.clone(), 3, 1)
        };
        let other_shape_item = RawItem {
            field: Some(WireFieldFacts {
                shape: WireShape::Other,
                may_escape: false,
            }),
            ..base_item(k_var.clone(), 7, 5)
        };
        vec![
            default_item,
            all_flags_item,
            override_item,
            crate_vis_item,
            other_shape_item,
        ]
    }

    fn sample_refs(keys: &[CanonicalKey; 6]) -> Vec<RawRef> {
        let [k_type, k_fn, k_field, k_const, k_impl, k_var] = keys;
        vec![
            RawRef {
                file: "src/net/http.rs".to_owned(),
                line: 45,
                column: 12,
                from: vec!["net".to_owned(), "http".to_owned()],
                holder: Some(k_fn.clone()),
                item: k_field.clone(),
                access: WireAccess::CopyOrRead,
                result: None,
                test: false,
                offloaded: false,
                foreign_macro: false,
                debug_only: false,
            },
            RawRef {
                file: "src/net/http.rs".to_owned(),
                line: 46,
                column: 12,
                from: vec!["net".to_owned(), "http".to_owned()],
                holder: None,
                item: k_const.clone(),
                access: WireAccess::SharedBorrow,
                result: Some(WireAccess::CopyOrRead),
                test: true,
                offloaded: false,
                foreign_macro: false,
                debug_only: false,
            },
            RawRef {
                file: "src/net/http.rs".to_owned(),
                line: 47,
                column: 12,
                from: vec!["net".to_owned(), "http".to_owned()],
                holder: Some(k_fn.clone()),
                item: k_fn.clone(),
                access: WireAccess::MethodCall,
                result: Some(WireAccess::SharedBorrow),
                test: false,
                offloaded: true,
                foreign_macro: true,
                debug_only: false,
            },
            RawRef {
                file: "src/net/http.rs".to_owned(),
                line: 48,
                column: 12,
                from: vec!["net".to_owned(), "http".to_owned()],
                holder: Some(k_fn.clone()),
                item: k_type.clone(),
                access: WireAccess::Work,
                result: Some(WireAccess::MethodCall),
                test: true,
                offloaded: true,
                foreign_macro: true,
                debug_only: true,
            },
            RawRef {
                file: "src/net/mod.rs".to_owned(),
                line: 9,
                column: 4,
                from: vec!["net".to_owned()],
                holder: Some(k_impl.clone()),
                item: k_var.clone(),
                access: WireAccess::Work,
                result: Some(WireAccess::Work),
                test: false,
                offloaded: false,
                foreign_macro: false,
                debug_only: true,
            },
        ]
    }

    fn assert_item_eq(got: &RawItem, want: &RawItem) {
        assert_eq!(got.key, want.key);
        assert_eq!(got.name, want.name);
        assert_eq!(got.owner, want.owner);
        assert_eq!(got.kind, want.kind);
        assert_eq!(got.parent, want.parent);
        assert_eq!(got.file, want.file);
        assert_eq!(got.line, want.line);
        assert_eq!(got.column, want.column);
        assert_eq!(got.trait_impl, want.trait_impl);
        assert_eq!(got.takes_self, want.takes_self);
        assert_eq!(got.own_test, want.own_test);
        assert_eq!(got.exported, want.exported);
        assert_eq!(got.allow_dead_code, want.allow_dead_code);
        assert_eq!(got.dead_code_justified, want.dead_code_justified);
        assert_eq!(got.is_entry_or_ffi, want.is_entry_or_ffi);
        assert_eq!(got.is_async, want.is_async);
        assert_eq!(got.async_like, want.async_like);
        assert_eq!(got.stringly_error, want.stringly_error);
        assert_eq!(got.from_macro, want.from_macro);
        assert_eq!(got.is_cli_dto, want.is_cli_dto);
        assert_eq!(got.field, want.field);
        assert_eq!(got.crate_allow, want.crate_allow);
        assert_eq!(got.visibility, want.visibility);
        assert_eq!(got.vis_scope, want.vis_scope);
        assert_eq!(got.cfg_features, want.cfg_features);
        assert_eq!(got.pub_at, want.pub_at);
        assert_eq!(got.extent, want.extent);
        assert_eq!(got.sig_types, want.sig_types);
    }

    fn assert_ref_eq(got: &RawRef, want: &RawRef) {
        assert_eq!(got.file, want.file);
        assert_eq!(got.line, want.line);
        assert_eq!(got.column, want.column);
        assert_eq!(got.from, want.from);
        assert_eq!(got.holder, want.holder);
        assert_eq!(got.item, want.item);
        assert_eq!(got.access, want.access);
        assert_eq!(got.result, want.result);
        assert_eq!(got.test, want.test);
        assert_eq!(got.offloaded, want.offloaded);
        assert_eq!(got.foreign_macro, want.foreign_macro);
        assert_eq!(got.debug_only, want.debug_only);
    }

    #[test]
    fn compact_crate_facts_round_trip_and_determinism() {
        let keys = [
            key("app", &["net", "http"], WireItemKind::Type, "Client"),
            key(
                "app",
                &["net", "http"],
                WireItemKind::Function,
                "Client::get",
            ),
            key("app", &["net", "http"], WireItemKind::Field, "Client::url"),
            key("dep", &[], WireItemKind::Constant, "LIMIT"),
            key("app", &["net"], WireItemKind::Impl, "impl Client"),
            key("app", &["net"], WireItemKind::Variant, "State::Ready"),
        ];
        let original = CrateFacts {
            wire_version: WIRE_VERSION,
            package: "app".to_owned(),
            target_src: "src/lib.rs".to_owned(),
            role: Some(Role::Test),
            target_kind: TargetKind::Bin,
            is_test_harness: true,
            items: sample_items(&keys),
            references: sample_refs(&keys),
            derive_used: vec![keys[0].clone(), keys[3].clone()],
            dispatches: vec![RawDispatch {
                holder: keys[1].clone(),
                callee: keys[0].clone(),
            }],
            ..CrateFacts::default()
        };

        let bytes1 = serde_json::to_vec(&original).unwrap();
        let bytes2 = serde_json::to_vec(&original).unwrap();
        assert_eq!(bytes1, bytes2, "wire serialization must be deterministic");

        let json = std::str::from_utf8(&bytes1).unwrap();
        assert!(json.contains("\"wire_version\":45"));
        assert!(
            !json.contains("\"forwarders\""),
            "empty vecs must be omitted"
        );

        let decoded: CrateFacts = serde_json::from_slice(&bytes1).unwrap();
        assert_eq!(decoded.wire_version, original.wire_version);
        assert_eq!(decoded.package, original.package);
        assert_eq!(decoded.target_src, original.target_src);
        assert_eq!(decoded.role, original.role);
        assert_eq!(decoded.target_kind, original.target_kind);
        assert_eq!(decoded.is_test_harness, original.is_test_harness);
        assert_eq!(decoded.derive_used, original.derive_used);
        assert_eq!(decoded.dispatches.len(), original.dispatches.len());
        assert_eq!(decoded.dispatches[0].holder, original.dispatches[0].holder);
        assert_eq!(decoded.dispatches[0].callee, original.dispatches[0].callee);

        assert_eq!(decoded.items.len(), original.items.len());
        for (got, want) in decoded.items.iter().zip(&original.items) {
            assert_item_eq(got, want);
        }
        assert_eq!(decoded.references.len(), original.references.len());
        for (got, want) in decoded.references.iter().zip(&original.references) {
            assert_ref_eq(got, want);
        }
    }

    #[test]
    fn compact_crate_facts_stale_and_invalid_inputs() {
        let stale = CrateFacts {
            wire_version: 0,
            package: "app".to_owned(),
            target_src: "src/lib.rs".to_owned(),
            ..CrateFacts::default()
        };
        let bytes = serde_json::to_vec(&stale).unwrap();
        let decoded: CrateFacts = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded.wire_version, 0);
        assert!(decoded.items.is_empty());
        assert!(decoded.references.is_empty());

        let bad_index = r#"{"wire_version":45,"references":[[99,1,1,0,null,0,0]]}"#;
        assert!(serde_json::from_str::<CrateFacts>(bad_index).is_err());

        let bad_flags = r#"{"wire_version":45,"str_tbl":["a"],"mod_tbl":[[]],"key_tbl":[[0,0,0,"T"]],"items":[{"k":0,"l":1,"c":1,"fl":65535}]}"#;
        assert!(serde_json::from_str::<CrateFacts>(bad_flags).is_err());
    }
}
