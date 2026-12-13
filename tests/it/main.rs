use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use korsai::{Configuration, run};

const _: &str = env!("CARGO_BIN_EXE_korsai-driver");

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Case<'a> {
    fixture: &'a str,
    variant: Option<&'a str>,
    expected: &'a [&'a str],
}

const fn case<'a>(fixture: &'a str, variant: Option<&'a str>, expected: &'a [&'a str]) -> Case<'a> {
    Case {
        fixture,
        variant,
        expected,
    }
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != "target" {
                copy(&entry.path(), &target);
            }
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn workspace(fixture: &str, variant: Option<&str>) -> PathBuf {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let at = NEXT.fetch_add(1, Ordering::Relaxed);
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{fixture}-{}-{at}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    copy(&tests.join("fixtures").join(fixture), &scratch);
    if let Some(variant) = variant {
        copy(&tests.join("variants").join(fixture).join(variant), &scratch);
    }
    scratch
}

fn keys(root: PathBuf) -> BTreeSet<String> {
    let configuration = Configuration {
        root,
        ..Configuration::default()
    };
    run(&configuration)
        .unwrap()
        .into_iter()
        .map(|diagnostic| format!("{} {}", diagnostic.lint.name(), diagnostic.key))
        .collect()
}

fn check(cases: &[Case<'_>]) {
    let mut failures = Vec::new();
    for case in cases {
        let found = keys(workspace(case.fixture, case.variant));
        let expected: BTreeSet<String> = case.expected.iter().map(|&key| key.to_owned()).collect();
        if found != expected {
            failures.push(format!(
                "{}/{}: expected {expected:?}, found {found:?}",
                case.fixture,
                case.variant.unwrap_or("")
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const RUN_QUEUE: &[&str] = &[
    "field-leak runqueue::queue::ring::RunQueue::head",
    "field-leak runqueue::queue::ring::RunQueue::items",
];

#[test]
fn field_leak() {
    check(&[
        case("field_leak", None, RUN_QUEUE),
        case("field_leak", Some("getters"), RUN_QUEUE),
        case("field_leak", Some("let_getters"), RUN_QUEUE),
        case("field_leak", Some("pasted"), RUN_QUEUE),
        case("field_leak", Some("tuple_getter"), RUN_QUEUE),
        case("field_leak", Some("all_pub"), &[]),
        case("field_leak", Some("lent_read"), &[]),
        case("field_leak", Some("passed_on"), &[]),
        case("field_leak", Some("read"), &[]),
        case("field_leak", Some("real"), &[]),
    ]);
}

#[test]
fn field_leak_shapes() {
    check(&[
        case("small_types", None, &[]),
        case("slice_getters", None, &["field-leak fx::q::Q::tag"]),
        case(
            "slice_receivers",
            None,
            &[
                "field-leak fx::q::Q::count",
                "field-leak fx::q::Q::inner",
                "field-leak fx::q::Q::items",
                "field-leak fx::q::Q::tag",
            ],
        ),
        case(
            "destructured_fields",
            None,
            &[
                "field-leak fx::q::Q::count",
                "field-leak fx::q::Q::flag",
                "field-leak fx::q::Q::inner",
                "field-leak fx::q::Q::items",
                "field-leak fx::q::Q::log",
                "field-leak fx::q::Q::tag",
            ],
        ),
        case(
            "external_receiver",
            None,
            &["field-leak a::q::Q::len", "field-leak a::q::Q::tag"],
        ),
        case("setter", None, &["field-leak setter::guard::MoveGuard::ticks"]),
        case("two_crates", Some("getter_across"), &[]),
        case(
            "macros",
            None,
            &[
                "field-leak macros::queue::Queue::items",
                "field-leak macros::queue::Queue::spare",
            ],
        ),
    ]);
}

#[test]
fn included_files() {
    check(&[
        case("included_module", None, &["field-leak flags::flags::Flags::names"]),
        case("included_root", None, &["field-leak wt::cli::Args::verbose"]),
        case("included_root", Some("renamed"), &["field-leak wt::cli::Args::verbose"]),
    ]);
}

#[test]
fn module_cycle() {
    check(&[
        case("module_cycle", None, &["module-cycle net::kinds,net::socket"]),
        case("module_cycle", Some("reexported"), &["module-cycle net::kinds,net::socket"]),
        case(
            "module_cycle",
            Some("relayed"),
            &["module-cycle net::kinds,net::limits,net::socket"],
        ),
        case("module_cycle", Some("moved"), &[]),
        case("module_cycle", Some("for_tests"), &[]),
        case(
            "implicit_members",
            None,
            &[
                "module-cycle deep::left,deep::right",
                "module-cycle inner::left,inner::right",
                "module-cycle shared::left,shared::right",
            ],
        ),
        case(
            "requested_features",
            None,
            &["module-cycle a::p,a::q", "module-cycle a::x,a::y"],
        ),
        case("two_crates", None, &[]),
        case("two_crates", Some("foreign_impl"), &[]),
        case("foreign_macro", None, &[]),
        case("clean", None, &[]),
    ]);
}

#[test]
fn module_cycle_follows_cfg() {
    let mut expected = BTreeSet::from(["module-cycle gated::metrics::counter,gated::metrics::sink".to_owned()]);
    if cfg!(any(windows, target_arch = "aarch64")) {
        expected.insert("module-cycle gated::console::handle,gated::console::modes".to_owned());
    }
    assert_eq!(keys(workspace("gated", None)), expected);
}

const TASKS_AND_TIMERS: &str = "tangle boot::kernel::tasks::Tasks,boot::kernel::timers::Timers";
const KERNEL_CYCLE: &str = "module-cycle boot::kernel::tasks,boot::kernel::timers";

#[test]
fn tangle() {
    check(&[
        case("tangle", None, &[KERNEL_CYCLE, TASKS_AND_TIMERS]),
        case("tangle", Some("impl_moved"), &[TASKS_AND_TIMERS]),
        case(
            "tangle",
            Some("lifted"),
            &["tangle boot::kernel::Tasks,boot::kernel::timers::Timers"],
        ),
        case("tangle", Some("lifted_untied"), &[]),
        case("tangle", Some("merged"), &[]),
        case("tangle", Some("real"), &[]),
        case("tangle", Some("ring"), &[KERNEL_CYCLE, TASKS_AND_TIMERS]),
    ]);
}

#[test]
fn tangle_of_seven_in_one_module_passes() {
    let root = workspace("tangle", Some("ring"));
    let ring = ["A", "B", "C", "D", "E", "F", "G"]
        .iter()
        .zip(["B", "C", "D", "E", "F", "G", "A"])
        .map(|(name, next)| format!("pub struct {name} {{\n    pub next: Option<Box<{next}>>,\n}}\n\n"))
        .collect::<Vec<_>>()
        .concat();
    fs::write(root.join("src/ring.rs"), ring).unwrap();
    assert_eq!(keys(root), BTreeSet::from([KERNEL_CYCLE.to_owned(), TASKS_AND_TIMERS.to_owned()]));
}

#[test]
fn shallow_module() {
    let store = &["shallow-module inventory::store"];
    check(&[
        case("shallow", None, store),
        case("shallow", Some("padded"), store),
        case("shallow", Some("impls_moved"), store),
        case("shallow", Some("pub_field"), store),
        case("shallow", Some("private_modules"), store),
        case("shallow", Some("some_free_functions"), store),
        case("shallow", Some("free_functions"), store),
        case("shallow", Some("deep"), &[]),
        case("generic_bound", None, &["shallow-module rng"]),
    ]);
}

#[test]
fn time_in_test() {
    check(&[case(
        "clock",
        None,
        &[
            "time-in-test clock::reads_a_renamed_clock",
            "time-in-test clock::ticks",
            "time-in-test clock::waits",
        ],
    )]);
}

fn layout(modules: usize, lines: usize) -> BTreeSet<String> {
    let root = workspace("clean", None);
    let src = root.join("src");
    for entry in fs::read_dir(&src).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            fs::remove_dir_all(entry.path()).unwrap();
        } else {
            fs::remove_file(entry.path()).unwrap();
        }
    }
    let declarations = (0..modules)
        .map(|at| format!("pub mod m{at:02};\n"))
        .collect::<Vec<_>>()
        .concat();
    fs::write(src.join("lib.rs"), declarations).unwrap();
    for at in 0..modules {
        fs::write(src.join(format!("m{at:02}.rs")), "pub fn f() {}\n").unwrap();
    }
    let long_file = format!("pub fn f() {{}}\n{}", "// pad\n".repeat(lines.saturating_sub(1)));
    fs::write(src.join("m00.rs"), long_file).unwrap();
    keys(root)
        .into_iter()
        .filter(|key| key.starts_with("wide-directory") || key.starts_with("long-file"))
        .collect()
}

#[test]
fn wide_directory_and_long_file_limits() {
    assert_eq!(layout(15, 2_000), BTreeSet::new());
    assert_eq!(
        layout(16, 2_001),
        BTreeSet::from(["long-file src/m00.rs".to_owned(), "wide-directory src/".to_owned()])
    );
}

#[test]
fn derived_impls_do_not_trigger_field_leak() {
    let root = workspace("clean", None);
    let src = root.join("src");
    fs::write(
        src.join("lib.rs"),
        "pub mod data;\npub mod user;\n",
    )
    .unwrap();
    fs::write(
        src.join("data.rs"),
        "#[derive(Debug, Clone)]\npub struct Config {\n    pub items: Vec<u32>,\n    secret: u64,\n}\n\npub fn make() -> Config {\n    Config { items: Vec::new(), secret: 1 }\n}\n",
    )
    .unwrap();
    fs::write(
        src.join("user.rs"),
        "use crate::data::Config;\n\npub fn push(cfg: &mut Config, value: u32) {\n    cfg.items.push(value);\n}\n",
    )
    .unwrap();
    assert_eq!(keys(root), BTreeSet::new());
}

#[test]
fn time_in_unit_test_helper() {
    let root = workspace("clean", None);
    let src = root.join("src");
    fs::write(
        src.join("lib.rs"),
        "use std::time::{Duration, Instant};\n\npub fn prod_now() -> Instant {\n    Instant::now()\n}\n\n#[cfg(test)]\nmod tests {\n    use super::{Duration, Instant};\n\n    fn helper() -> Duration {\n        Instant::now().elapsed()\n    }\n\n    #[test]\n    fn checks() {\n        let _ = helper();\n    }\n\n    #[test]\n    fn deterministic_anchor_is_allowed() {\n        let base = Instant::now();\n        let _ = base + Duration::from_secs(1);\n    }\n}\n",
    )
    .unwrap();
    assert_eq!(
        keys(root),
        BTreeSet::from(["time-in-test clean::tests::helper".to_owned()])
    );
}

#[test]
fn incremental_rerun_updates_diagnostics() {
    let root = workspace("module_cycle", None);
    assert_eq!(
        keys(root.clone()),
        BTreeSet::from(["module-cycle net::kinds,net::socket".to_owned()])
    );
    let moved = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/variants/module_cycle/moved/src");
    for file in ["kinds.rs", "socket.rs"] {
        let content = fs::read(moved.join(file)).unwrap();
        fs::write(root.join("src").join(file), content).unwrap();
    }
    assert_eq!(keys(root), BTreeSet::new());
}

#[test]
fn consuming_builder_and_scalar_enums_do_not_false_positive() {
    let root = workspace("clean", None);
    let src = root.join("src");
    fs::write(src.join("lib.rs"), "pub mod client;\npub mod user;\n").unwrap();
    fs::write(
        src.join("client.rs"),
        "#[derive(Clone, Copy)]\npub enum Level { Ok, Fail }\nimpl Level { pub fn is_fail(self) -> bool { matches!(self, Level::Fail) } }\n\npub struct Client {\n    pub level: Level,\n    pub fresh: Option<bool>,\n    pub items: Option<Vec<u32>>,\n    cache: Option<Vec<String>>,\n    marker: (),\n    secret: u64,\n}\n\nimpl Client {\n    pub fn new() -> Self {\n        Self { level: Level::Ok, fresh: Some(true), items: Some(Vec::new()), cache: None, marker: (), secret: 1 }\n    }\n    pub fn with_cache(mut self, cache: Vec<String>) -> Self {\n        self.cache = Some(cache);\n        self\n    }\n    pub fn cache(&self) -> Option<&Vec<String>> {\n        self.cache.as_ref()\n    }\n    pub fn ready(&self) -> bool {\n        self.secret > 0\n    }\n}\n",
    )
    .unwrap();
    fs::write(
        src.join("user.rs"),
        "use crate::client::Client;\n\npub fn use_client() -> (bool, bool, Option<Vec<u32>>) {\n    let mut c = Client::new().with_cache(vec![String::from(\"a\")]);\n    let fail = c.level.is_fail();\n    let fresh = c.fresh.map(|b| !b).unwrap_or(false);\n    let taken = c.items.take();\n    (fail, fresh, taken)\n}\n",
    )
    .unwrap();
    // `level.is_fail()`, `fresh.map(...)`, and consuming builder `with_cache(mut self)`
    // must NOT false-positive, while `c.items.take()` (&mut self) MUST still be caught!
    assert_eq!(
        keys(root),
        BTreeSet::from(["field-leak clean::client::Client::items".to_owned()])
    );
}

#[test]
fn long_file_ignores_inline_cfg_test_and_generated_files() {
    let root = workspace("clean", None);
    let src = root.join("src");
    fs::write(src.join("lib.rs"), "pub mod prod_with_tests;\npub mod gen_file;\n").unwrap();
    let prod_with_tests = format!(
        "pub fn ok() -> u32 {{ 1 }}\n\n#[cfg(test)]\nmod tests {{\n{}\n    #[test]\n    fn runs() {{ assert_eq!(super::ok(), 1); }}\n}}\n",
        "    // test pad\n".repeat(2_100)
    );
    fs::write(src.join("prod_with_tests.rs"), prod_with_tests).unwrap();
    let gen_file = format!(
        "//! This is a generated file, please do not edit manually.\npub fn generated() -> u32 {{ 2 }}\n{}",
        "// gen pad\n".repeat(2_100)
    );
    fs::write(src.join("gen_file.rs"), gen_file).unwrap();
    let doc_heavy = format!("{}pub fn documented() -> u32 {{ 3 }}\n", "/// doc line\n".repeat(2_100));
    fs::write(src.join("doc_heavy.rs"), doc_heavy).unwrap();
    fs::write(
        src.join("lib.rs"),
        "pub mod prod_with_tests;\npub mod gen_file;\npub mod doc_heavy;\n",
    )
    .unwrap();
    assert_eq!(keys(root), BTreeSet::new());
}

#[test]
fn silent_error_catches_swallowed_results_and_ignores_benign_cases() {
    let root = workspace("clean", None);
    let src = root.join("src");
    fs::write(
        src.join("lib.rs"),
        r#"use std::fmt::Write as _;

pub struct MyErr;

fn fallible() -> Result<u32, MyErr> {
    Ok(1)
}

pub fn swallows_let() {
    let _ = fallible();
}

pub fn swallows_ok() {
    fallible().ok();
}

pub fn swallows_unwrap_or_default() -> u32 {
    fallible().unwrap_or_default()
}

pub fn swallows_unwrap_or_else() -> u32 {
    fallible().unwrap_or_else(|_| 0)
}

pub fn swallows_match() {
    match fallible() {
        Ok(_) => {}
        Err(_) => {}
    }
}

pub fn benign_cases(n: u64, opt: Option<u32>, xs: &[u32]) -> (u32, u32, usize, String, usize) {
    let clamped = u32::try_from(n).unwrap_or(u32::MAX);
    let from_opt = opt.unwrap_or_default();
    let idx = xs.binary_search(&1).unwrap_or(0);
    let mut s = String::new();
    let _ = s.write_str("ok");
    let threads = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1);
    let (tx, _rx) = std::sync::mpsc::channel::<u32>();
    let _ = tx.send(1);
    (clamped, from_opt, idx, s, threads)
}

pub fn saturating_add_example() -> u32 {
    fallible().unwrap_or_else(|_| u32::MAX)
}

pub struct Cleanup;
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fallible();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_swallow_ignored() {
        let _ = fallible();
    }
}
"#,
    )
    .unwrap();
    assert_eq!(
        keys(root),
        BTreeSet::from([
            "silent-error clean::swallows_let".to_owned(),
            "silent-error clean::swallows_match".to_owned(),
            "silent-error clean::swallows_ok".to_owned(),
            "silent-error clean::swallows_unwrap_or_default".to_owned(),
            "silent-error clean::swallows_unwrap_or_else".to_owned(),
        ])
    );
}

#[test]
fn blocking_in_async_catches_direct_and_transitive_but_allows_offload() {
    let root = workspace("clean", None);
    let src = root.join("src");
    fs::write(
        src.join("lib.rs"),
        r#"use std::io;

pub async fn direct_blocking() -> io::Result<String> {
    std::fs::read_to_string("config.toml")
}

fn sync_helper() -> io::Result<Vec<u8>> {
    std::fs::read("data.bin")
}

pub async fn transitive_blocking() -> io::Result<Vec<u8>> {
    sync_helper()
}

pub async fn offloaded_blocking() {
    let handle = std::thread::spawn(|| {
        let _ = sync_helper();
        let _ = std::fs::read("other.bin");
    });
    let _ = handle.join();
}

pub fn pure_sync_ok() -> io::Result<Vec<u8>> {
    std::fs::read("ok.bin")
}
"#,
    )
    .unwrap();
    let found: BTreeSet<String> = keys(root)
        .into_iter()
        .filter(|k| k.starts_with("blocking-in-async "))
        .collect();
    assert_eq!(
        found,
        BTreeSet::from([
            "blocking-in-async clean::direct_blocking".to_owned(),
            "blocking-in-async clean::transitive_blocking".to_owned(),
        ])
    );
}

#[test]
fn stringly_error_catches_pub_string_errors_including_async_and_aliases() {
    let root = workspace("clean", None);
    let src = root.join("src");
    fs::write(
        src.join("lib.rs"),
        r"pub type StrResult<T> = Result<T, &'static str>;

pub struct DomainErr;

pub fn bad_string() -> Result<u32, String> {
    Ok(1)
}

pub async fn bad_async() -> Result<(), String> {
    Ok(())
}

pub fn bad_alias() -> StrResult<u32> {
    Ok(2)
}

fn private_ok() -> Result<(), String> {
    Ok(())
}

pub fn good_typed() -> Result<(), DomainErr> {
    if private_ok().is_ok() {
        Ok(())
    } else {
        Err(DomainErr)
    }
}
",
    )
    .unwrap();
    assert_eq!(
        keys(root),
        BTreeSet::from([
            "stringly-error clean::bad_alias".to_owned(),
            "stringly-error clean::bad_async".to_owned(),
            "stringly-error clean::bad_string".to_owned(),
        ])
    );
}

#[test]
fn single_impl_trait_catches_dead_and_single_impl_private_traits() {
    let root = workspace("clean", None);
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"clean\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n\n[workspace]\n",
    )
    .unwrap();
    let src = root.join("src");
    fs::write(
        src.join("lib.rs"),
        r#"trait DeadTrait {
    fn go(&self);
}

trait SingleTrait {
    fn run(&self) -> u32;
}

struct Concrete;
impl SingleTrait for Concrete {
    fn run(&self) -> u32 {
        1
    }
}

trait MockedTrait {
    fn fetch(&self) -> u32;
}

struct RealStore;
impl MockedTrait for RealStore {
    fn fetch(&self) -> u32 {
        42
    }
}

trait StrExt {
    fn is_hi(&self) -> bool;
}
impl StrExt for str {
    fn is_hi(&self) -> bool {
        self == "hi"
    }
}

trait Blanket {
    fn tag(&self) -> u8;
}
impl<T> Blanket for T {
    fn tag(&self) -> u8 {
        0
    }
}

trait Marker {}
impl Marker for Concrete {}

pub fn entry() -> u32 {
    let c = Concrete;
    let s = RealStore;
    let _ = "hi".is_hi();
    c.run() + s.fetch() + u32::from(c.tag())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct FakeStore;
    impl MockedTrait for FakeStore {
        fn fetch(&self) -> u32 {
            0
        }
    }
    #[test]
    fn uses_mock() {
        assert_eq!(FakeStore.fetch(), 0);
    }
}
"#,
    )
    .unwrap();
    let found: BTreeSet<String> = keys(root)
        .into_iter()
        .filter(|k| k.starts_with("single-impl-trait "))
        .collect();
    assert_eq!(
        found,
        BTreeSet::from([
            "single-impl-trait clean::DeadTrait".to_owned(),
            "single-impl-trait clean::SingleTrait".to_owned(),
        ])
    );
}

#[test]
fn unwired_code_catches_test_only_and_allow_dead_code_items() {
    let root = workspace("clean", None);
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"clean\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n\n[workspace]\n",
    )
    .unwrap();
    let src = root.join("src");
    fs::remove_file(src.join("lib.rs")).unwrap();
    fs::write(
        src.join("main.rs"),
        r#"pub fn wired() -> u32 {
    1
}

pub fn only_tested() -> u32 {
    2
}

#[allow(dead_code)]
fn suppressed_slop() -> u32 {
    3
}

#[allow(dead_code, reason = "used under feature flag")]
fn justified_gated() -> u32 {
    4
}

fn used_in_thread_local() -> u32 {
    5
}

thread_local! {
    static VAL: u32 = used_in_thread_local();
}

fn _assert_send() {}

fn main() {
    let _ = wired();
    VAL.with(|v| {
        let _ = *v;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_only_tested() {
        assert_eq!(only_tested(), 2);
    }
}
"#,
    )
    .unwrap();
    assert_eq!(
        keys(root),
        BTreeSet::from([
            "unwired-code clean::only_tested".to_owned(),
            "unwired-code clean::suppressed_slop".to_owned(),
        ])
    );
}

#[test]
fn legacy_cycles_tangles_and_field_leak_refinements() {
    let root = workspace("clean", None);
    let src = root.join("src");
    fs::write(
        src.join("lib.rs"),
        r"pub mod error;
pub mod fmt;
pub mod peer;
pub mod parser;
pub mod source;
pub mod registry;

pub fn entry() -> usize {
    let mut e = error::ErrBox::new(1);
    let _ = e.render();
    let _ = peer::inspect_peer();
    let _ = parser::f0(1);
    let mut reg = registry::Registry::new();
    let mut s = registry::Dummy;
    reg.register(&mut s);
    1
}
",
    )
    .unwrap();
    fs::write(
        src.join("error.rs"),
        r"pub struct ErrBox {
    code: u32,
}

impl ErrBox {
    pub fn new(code: u32) -> Self { Self { code } }
    pub(crate) fn code(&self) -> u32 { self.code }
    pub fn render(&mut self) -> String { self.format_inner() }
}
",
    )
    .unwrap();
    fs::write(
        src.join("fmt.rs"),
        r#"use crate::error::ErrBox;
impl ErrBox {
    pub(crate) fn format_inner(&self) -> String { format!("err-{}", self.code()) }
}
"#,
    )
    .unwrap();
    fs::write(
        src.join("peer.rs"),
        r"pub struct Finder { needle: Vec<u8>, pos: usize }
impl Finder {
    pub fn new(needle: Vec<u8>) -> Self { Self { needle, pos: 0 } }
    pub fn step(&mut self) -> usize { self.pos += 1; self.pos }
}
pub fn inspect_peer() -> usize {
    let mut f = Finder::new(vec![1, 2, 3]);
    f.step() + f.needle.len()
}
",
    )
    .unwrap();
    fs::write(
        src.join("parser.rs"),
        r"pub fn f0(n: u32) -> u32 { if n == 0 { 0 } else { f1(n - 1) } }
pub fn f1(n: u32) -> u32 { if n == 0 { 1 } else { f2(n - 1) } }
pub fn f2(n: u32) -> u32 { if n == 0 { 2 } else { f3(n - 1) } }
pub fn f3(n: u32) -> u32 { if n == 0 { 3 } else { f4(n - 1) } }
pub fn f4(n: u32) -> u32 { if n == 0 { 4 } else { f5(n - 1) } }
pub fn f5(n: u32) -> u32 { if n == 0 { 5 } else { f6(n - 1) } }
pub fn f6(n: u32) -> u32 { if n == 0 { 6 } else { f7(n - 1) } }
pub fn f7(n: u32) -> u32 { if n == 0 { 7 } else { f0(n - 1) } }
",
    )
    .unwrap();
    fs::write(
        src.join("source.rs"),
        "use crate::registry::Registry;\npub trait Source { fn register(&mut self, registry: &mut Registry); }\n",
    )
    .unwrap();
    fs::write(
        src.join("registry.rs"),
        r"use crate::source::Source;
pub struct Registry { count: usize }
impl Registry {
    pub fn new() -> Self { Self { count: 0 } }
    pub fn register<S: Source>(&mut self, src: &mut S) { self.count += 1; src.register(self); }
}
pub struct Dummy;
impl Source for Dummy { fn register(&mut self, _registry: &mut Registry) {} }
",
    )
    .unwrap();
    assert_eq!(keys(root), BTreeSet::new());
}

#[test]
fn generated_header_block_doc_and_unix_epoch_nonce_refinements() {
    let root = workspace("clean", None);
    let src = root.join("src");
    fs::write(
        src.join("lib.rs"),
        r"pub mod generated;
pub mod doc_heavy;

pub fn entry() -> usize {
    let _ = generated::VALUE;
    doc_heavy::work()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[test]
    fn unique_temp_dir_nonce_is_allowed() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        assert!(nanos > 0);
    }

    #[test]
    fn sleep_with_system_time_still_reports() {
        let _ = SystemTime::now().duration_since(UNIX_EPOCH);
        std::thread::sleep(Duration::from_millis(1));
    }
}
",
    )
    .unwrap();
    fs::write(
        src.join("generated.rs"),
        format!(
            "// Generated by test-codegen.\npub const VALUE: u32 = 1;\n{}",
            "// line\n".repeat(2_050)
        ),
    )
    .unwrap();
    fs::write(
        src.join("doc_heavy.rs"),
        format!(
            "/*!\n{}*/\npub fn work() -> usize {{ 1 }}\n",
            "doc line\n".repeat(2_050)
        ),
    )
    .unwrap();
    assert_eq!(
        keys(root),
        BTreeSet::from(["time-in-test clean::tests::sleep_with_system_time_still_reports".to_owned()])
    );
}

fn configured_keys(configuration: &Configuration) -> BTreeSet<String> {
    run(configuration)
        .unwrap()
        .into_iter()
        .map(|diagnostic| format!("{} {}", diagnostic.lint.name(), diagnostic.key))
        .collect()
}

fn failure(configuration: &Configuration) -> String {
    match run(configuration) {
        Ok(diagnostics) => panic!("expected a failure, found {} diagnostics", diagnostics.len()),
        Err(error) => error.to_string(),
    }
}

fn facts_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in fs::read_dir(root.join("target/korsai/facts")).unwrap() {
        for file in fs::read_dir(dir.unwrap().path()).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|ext| ext == "json") && !path.ends_with("plan.json") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

#[test]
fn build_failure_is_an_error_even_with_facts_of_an_earlier_run() {
    let root = workspace("clean", None);
    let configuration = Configuration {
        root: root.clone(),
        ..Configuration::default()
    };
    let lib = root.join("src/lib.rs");
    fs::write(&lib, "pub fn helper() -> u32 {\n    1\n}\n\nfn dead() -> u32 {\n    2\n}\n").unwrap();
    assert_eq!(
        configured_keys(&configuration),
        BTreeSet::from(["unwired-code clean::dead".to_owned()])
    );
    assert_ne!(facts_files(&root), Vec::<PathBuf>::new());

    fs::write(&lib, "pub fn helper() -> u32 {\n    \"one\"\n}\n").unwrap();
    let error = failure(&configuration);
    assert!(error.contains("cargo check failed"), "{error}");
    assert!(error.contains("error[E0308]: mismatched types"), "{error}");
    assert!(error.contains("src/lib.rs:2:5"), "{error}");
    assert!(!error.contains("warning"), "{error}");

    fs::write(&lib, "pub fn helper() -> u32 {\n    1\n}\n").unwrap();
    assert_eq!(configured_keys(&configuration), BTreeSet::new());
}

#[test]
fn deny_warnings_does_not_stop_the_analysis() {
    let root = workspace("build_deny_warnings", None);
    assert_eq!(
        keys(root),
        BTreeSet::from(["unwired-code denied::never_called".to_owned()])
    );
}

#[test]
fn cargo_lock_stays_untouched() {
    let absent = workspace("clean", None);
    assert_eq!(keys(absent.clone()), BTreeSet::new());
    assert!(!absent.join("Cargo.lock").exists());
    assert!(absent.join("target/korsai/Cargo.lock").is_file());

    let present = workspace("clean", None);
    let lock = "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 3\n\n[[package]]\nname = \"clean\"\nversion = \"0.1.0\"\n";
    fs::write(present.join("Cargo.lock"), lock).unwrap();
    assert_eq!(keys(present.clone()), BTreeSet::new());
    assert_eq!(fs::read_to_string(present.join("Cargo.lock")).unwrap(), lock);
}

#[test]
fn stale_or_missing_facts_are_regenerated() {
    let root = workspace("module_cycle", None);
    let expected = BTreeSet::from(["module-cycle net::kinds,net::socket".to_owned()]);
    assert_eq!(keys(root.clone()), expected);

    // Facts of another wire version, gutted: trusting them would report nothing.
    let files = facts_files(&root);
    for file in &files {
        let mut facts: korsai::wire::CrateFacts = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        assert_eq!(facts.wire_version, korsai::wire::WIRE_VERSION);
        facts.wire_version = 0;
        facts.items.clear();
        facts.references.clear();
        fs::write(file, serde_json::to_vec(&facts).unwrap()).unwrap();
    }
    assert_eq!(keys(root.clone()), expected);
    for file in &files {
        let facts: korsai::wire::CrateFacts = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        assert_eq!(facts.wire_version, korsai::wire::WIRE_VERSION);
    }

    // Cargo still considers every unit fresh, but the facts are gone.
    fs::remove_dir_all(root.join("target/korsai/facts")).unwrap();
    assert_eq!(keys(root.clone()), expected);
    assert_eq!(facts_files(&root), files);
}

#[test]
fn one_target_compiled_twice_uses_the_normal_and_target_build() {
    let expected = BTreeSet::from(["unwired-code table::runtime_only_unused".to_owned()]);
    let root = workspace("build_variants", None);
    assert_eq!(keys(root.clone()), expected);
    let cross = Configuration {
        root,
        target: Some(env!("KORSAI_HOST").to_owned()),
        ..Configuration::default()
    };
    assert_eq!(configured_keys(&cross), expected);
}

#[test]
fn excluded_packages_need_not_compile() {
    let root = workspace("build_exclude", None);
    let mut configuration = Configuration {
        root,
        ..Configuration::default()
    };
    let error = failure(&configuration);
    assert!(error.contains("broken/src/lib.rs"), "{error}");
    configuration.exclude = vec!["broken".to_owned()];
    assert_eq!(
        configured_keys(&configuration),
        BTreeSet::from([
            "unwired-code good::never_called".to_owned(),
            "unwired-code good::used".to_owned(),
        ])
    );
}

#[test]
fn other_codegen_backends_are_overridden() {
    let build_script = "fn main() {\n    println!(\"cargo::rerun-if-changed=build.rs\");\n}\n";
    let config = workspace("clean", None);
    fs::write(config.join("build.rs"), build_script).unwrap();
    fs::create_dir_all(config.join(".cargo")).unwrap();
    fs::write(
        config.join(".cargo/config.toml"),
        "[unstable]\ncodegen-backend = true\n\n[profile.dev]\ncodegen-backend = \"cranelift\"\n",
    )
    .unwrap();
    assert_eq!(keys(config), BTreeSet::new());

    let manifest = workspace("clean", None);
    fs::write(manifest.join("build.rs"), build_script).unwrap();
    let cargo_toml = fs::read_to_string(manifest.join("Cargo.toml")).unwrap();
    fs::write(
        manifest.join("Cargo.toml"),
        format!(
            "cargo-features = [\"codegen-backend\"]\n\n{cargo_toml}\n[profile.dev]\ncodegen-backend = \"cranelift\"\n\n[profile.test]\ncodegen-backend = \"cranelift\"\n"
        ),
    )
    .unwrap();
    assert_eq!(keys(manifest), BTreeSet::new());
}

#[test]
fn missing_target_std_points_to_setup() {
    let configuration = Configuration {
        root: workspace("clean", None),
        target: Some("riscv32imc-unknown-none-elf".to_owned()),
        ..Configuration::default()
    };
    let error = failure(&configuration);
    assert!(
        error.contains("korsai setup --target riscv32imc-unknown-none-elf"),
        "{error}"
    );
}

#[test]
fn exclude_and_setup_target_options() {
    let args = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
    let (request, configuration) = korsai::parse(args("--exclude a,b --exclude=c .")).unwrap();
    assert_eq!(request, korsai::Request::Run);
    assert_eq!(configuration.exclude, ["a", "b", "c"]);
    let (request, configuration) =
        korsai::parse(args("setup --target wasm32-unknown-unknown")).unwrap();
    assert_eq!(request, korsai::Request::Setup);
    assert_eq!(configuration.target.as_deref(), Some("wasm32-unknown-unknown"));
    assert!(korsai::parse(args("setup somewhere")).is_err());
}

mod ux;
