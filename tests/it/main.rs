use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use onemorelint::{Configuration, run};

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
        case(
            "two_crates",
            Some("getter_across"),
            &["field-leak lib::versioned::Versioned::value"],
        ),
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
        case(
            "tangle",
            Some("ring"),
            &[
                KERNEL_CYCLE,
                TASKS_AND_TIMERS,
                "tangle boot::ring::A,boot::ring::B,boot::ring::C,boot::ring::D,boot::ring::E,boot::ring::F,boot::ring::G,boot::ring::H",
            ],
        ),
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
    fs::write(src.join("m00.rs"), "pub fn f() {}\n".repeat(lines)).unwrap();
    keys(root)
        .into_iter()
        .filter(|key| key.starts_with("wide-directory") || key.starts_with("long-file"))
        .collect()
}

#[test]
fn wide_directory_and_long_file_limits() {
    assert_eq!(layout(14, 2_000), BTreeSet::new());
    assert_eq!(
        layout(15, 2_001),
        BTreeSet::from(["long-file src/m00.rs".to_owned(), "wide-directory src/".to_owned()])
    );
}
