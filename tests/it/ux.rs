//! Rule profiles, settings, suppressions, baselines and output formats.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use korsai::{Color, Configuration, Format, Report, check, parse, render};
use serde_json::Value;

use super::workspace;

const UNWIRED: [&str; 3] = [
    "unwired-code mixed::missing_reason",
    "unwired-code mixed::reported",
    "unwired-code mixed::typo",
];
const CYCLE: &str = "module-cycle mixed::kinds,mixed::socket";

fn cli(root: &Path, flags: &[&str]) -> Result<(Configuration, Report), korsai::Error> {
    // Plain text even when the tests run on a terminal; a test's own `--color` comes later.
    let mut arguments = vec![root.display().to_string(), "--color=never".to_owned()];
    arguments.extend(flags.iter().map(|&flag| flag.to_owned()));
    let (_, configuration) = parse(arguments)?;
    let report = check(&configuration)?;
    Ok((configuration, report))
}

fn found(report: &Report) -> BTreeSet<String> {
    report
        .diagnostics
        .iter()
        .map(|diagnostic| format!("{} {}", diagnostic.lint.name(), diagnostic.key))
        .collect()
}

fn notes(report: &Report) -> Vec<String> {
    report
        .notes
        .iter()
        .map(|note| {
            let at = &note.location;
            format!("{}:{}:{}: {}", at.file, at.line, at.column, note.message)
        })
        .collect()
}

fn keys(root: &Path, flags: &[&str]) -> BTreeSet<String> {
    found(&cli(root, flags).unwrap().1)
}

fn set(keys: &[&str]) -> BTreeSet<String> {
    keys.iter().map(|&key| key.to_owned()).collect()
}

fn with_cycle() -> BTreeSet<String> {
    let mut all = set(&UNWIRED);
    all.insert(CYCLE.to_owned());
    all
}

#[test]
fn profiles_select_rules() {
    let root = workspace("ux_mixed", None);
    assert_eq!(keys(&root, &[]), with_cycle());
    assert_eq!(keys(&root, &["--profile", "slop"]), set(&UNWIRED));
    assert_eq!(keys(&root, &["--profile", "architecture"]), set(&[CYCLE]));
    assert_eq!(keys(&root, &["--profile", "all"]), with_cycle());
    assert_eq!(keys(&root, &["--profile=slop,architecture"]), with_cycle());
    assert_eq!(
        keys(&root, &["--profile", "slop", "--profile", "architecture"]),
        with_cycle()
    );
    assert_eq!(keys(&root, &["--only", "module-cycle"]), set(&[CYCLE]));
    assert_eq!(
        keys(&root, &["--profile", "all", "--ignore", "unwired-code"]),
        set(&[CYCLE])
    );
    let library = Configuration {
        root,
        ..Configuration::default()
    };
    assert_eq!(found(&check(&library).unwrap()), with_cycle());
}

#[test]
fn suppressions_need_a_reason_and_unused_ones_are_noted() {
    let root = workspace("ux_mixed", None);
    let (configuration, report) = cli(&root, &[]).unwrap();
    assert_eq!(found(&report), with_cycle());
    assert_eq!(report.suppressed, 4);
    assert_eq!(
        notes(&report),
        [
            "src/main.rs:5:1: unused korsai-ignore[silent-error]: nothing here is reported any more; remove it",
            "src/main.rs:28:1: korsai-ignore[unwired-code] has no reason and is ignored; write `: <reason>` after it",
            "src/main.rs:34:1: korsai-ignore[no-such-rule] names unknown rule `no-such-rule` and is ignored",
        ]
    );
    let text = render(&configuration, &report).unwrap();
    assert!(
        text.ends_with("4 findings in 2 files (4 suppressed)\n"),
        "{text}"
    );

    // Without the file-level allow, the legacy entry points are reported again. Its line stays,
    // with the line ending a Windows checkout gives it.
    let legacy = root.join("src/legacy.rs");
    let source = fs::read_to_string(&legacy).unwrap();
    let allow = "// korsai-ignore-file[unwired-code]: v1 clients link these by name";
    assert!(source.contains(allow));
    fs::write(&legacy, source.replace(allow, "")).unwrap();
    let (_, report) = cli(&root, &[]).unwrap();
    assert_eq!(report.suppressed, 2);
    assert!(found(&report).contains("unwired-code mixed::legacy::old_entry"));
    assert!(found(&report).contains("unwired-code mixed::legacy::older_entry"));
}

#[test]
fn text_output_shows_the_source_and_counts_grammatically() {
    let root = workspace("ux_mixed", None);
    let (configuration, report) = cli(&root, &["--profile", "all"]).unwrap();
    let text = render(&configuration, &report).unwrap();
    assert_eq!(
        text,
        render(
            &configuration,
            &cli(&root, &["--profile", "all"]).unwrap().1
        )
        .unwrap()
    );
    let places: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("  --> "))
        .collect();
    assert_eq!(
        places,
        [
            "src/kinds.rs:10:21",
            "src/main.rs:13:4",
            "src/main.rs:30:4",
            "src/main.rs:36:4",
            "src/main.rs:5:1",
            "src/main.rs:28:1",
            "src/main.rs:34:1",
        ]
    );
    assert!(text.starts_with(
        "warning[module-cycle]: 2 modules in `mixed` use each other in a circle\n  --> src/kinds.rs:10:21\n   |\n10 |         (backlog <= BACKLOG_MOST).then_some(Stream {\n   |                     ^^^^^^^^^^^^\n   = evidence: members: kinds, socket\n"
    ), "{text}");
    assert!(text.contains(
        "error[unwired-code]: `mixed::reported` is unused in production and suppressed with `#[allow(dead_code)]`\n  --> src/main.rs:13:4\n   |\n13 | fn reported() -> u32 {\n   |    ^^^^^^^^\n   = evidence: the `#[allow(dead_code)]` gives no `reason`, so it reads as hiding dead code\n   = fix: delete `mixed::reported`, or call it from production code and drop the allow\n   = legit if: `mixed::reported` is used where korsai cannot see"
    ), "{text}");
    assert!(text.contains(
        "\n\nnote: unused korsai-ignore[silent-error]: nothing here is reported any more; remove it\n  --> src/main.rs:5:1\nnote: korsai-ignore[unwired-code] has no reason"
    ), "{text}");
    assert!(
        text.ends_with("\n\n4 findings in 2 files (4 suppressed)\n"),
        "{text}"
    );

    let (configuration, report) = cli(&root, &["--only", "module-cycle"]).unwrap();
    assert!(
        render(&configuration, &report)
            .unwrap()
            .ends_with("\n\n1 finding in 1 file\n")
    );

    let (configuration, report) = cli(&root, &["--only", "silent-error"]).unwrap();
    let rendered = render(&configuration, &report).unwrap();
    assert!(
        rendered.ends_with("\n\nkorsai: no findings\n"),
        "{rendered}"
    );
}

fn write_toml(root: &Path, text: &str) {
    fs::write(root.join("korsai.toml"), text).unwrap();
}

#[test]
fn korsai_toml_selects_rules_and_excludes_paths() {
    let root = workspace("ux_mixed", None);
    write_toml(&root, "profile = \"architecture\"\n");
    assert_eq!(keys(&root, &[]), set(&[CYCLE]));
    assert_eq!(keys(&root, &["--profile", "slop"]), set(&UNWIRED));

    write_toml(
        &root,
        "profile = [\"slop\", \"architecture\"]\n\n[rules.unwired-code]\nenabled = false\n",
    );
    assert_eq!(keys(&root, &[]), set(&[CYCLE]));
    assert_eq!(keys(&root, &["--only", "unwired-code"]), set(&UNWIRED));

    write_toml(
        &root,
        "only = [\"module-cycle\", \"unwired-code\"]\nignore = [\"unwired-code\"]\n",
    );
    assert_eq!(keys(&root, &[]), set(&[CYCLE]));

    write_toml(&root, "[rules.module-cycle]\nenabled = true\n");
    assert_eq!(keys(&root, &[]), with_cycle());

    write_toml(
        &root,
        "profile = \"all\"\nexclude_paths = [\"src/kinds.rs\"]\n",
    );
    assert_eq!(keys(&root, &[]), set(&UNWIRED));
    write_toml(&root, "profile = \"all\"\nexclude_paths = [\"src/*.rs\"]\n");
    assert_eq!(keys(&root, &[]), BTreeSet::new());
}

#[test]
fn cargo_toml_metadata_holds_the_settings() {
    let root = workspace("ux_mixed", None);
    let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let with = |table: &str, text: &str| {
        fs::write(
            root.join("Cargo.toml"),
            format!("{manifest}\n[{table}]\n{text}"),
        )
        .unwrap();
    };
    with("workspace.metadata.korsai", "profile = \"architecture\"\n");
    assert_eq!(keys(&root, &[]), set(&[CYCLE]));
    with("package.metadata.korsai", "profile = \"slop\"\n");
    assert_eq!(keys(&root, &[]), set(&UNWIRED));

    with("workspace.metadata.korsai", "profiles = \"slop\"\n");
    let message = cli(&root, &[]).unwrap_err().to_string();
    assert!(
        message.contains("[workspace.metadata.korsai]")
            && message.contains("unknown field `profiles`"),
        "{message}"
    );

    with("workspace.metadata.korsai", "profile = \"slop\"\n");
    write_toml(&root, "profile = \"architecture\"\n");
    let message = cli(&root, &[]).unwrap_err().to_string();
    assert!(
        message.contains("korsai.toml") && message.contains("keep one"),
        "{message}"
    );
}

#[test]
fn korsai_toml_mistakes_are_errors() {
    let root = workspace("ux_mixed", None);
    let error = |text: &str| {
        write_toml(&root, text);
        cli(&root, &[]).unwrap_err().to_string()
    };
    let message = error("profiles = \"slop\"\n");
    assert!(
        message.contains("korsai.toml") && message.contains("unknown field `profiles`"),
        "{message}"
    );
    let message = error("[rules.tangel]\nenabled = false\n");
    assert!(
        message.contains("unknown rule `tangel`") && message.contains("tangle"),
        "{message}"
    );
    let message = error("profile = \"strict\"\n");
    assert!(message.contains("unknown profile `strict`"), "{message}");
    let message = error("[rules.tangle]\nenable = false\n");
    assert!(message.contains("unknown field `enable`"), "{message}");
    let message = error("[rules.single-impl-trait]\ncount_test_impl = false\n");
    assert!(
        message.contains("[rules.single-impl-trait]")
            && message.contains("unknown field `count_test_impl`"),
        "{message}"
    );
    let message = error("profile = \"slop\"\nonly = [\"tangle\"]\n");
    assert!(message.contains("not both"), "{message}");
}

fn scratch_file(name: &str) -> PathBuf {
    let path =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    let _ = fs::remove_file(&path);
    path
}

#[test]
fn baseline_round_trip_reports_only_new_findings() {
    let root = workspace("ux_mixed", None);
    let baseline = scratch_file("ux-baseline.json");
    let flag = baseline.display().to_string();
    let (_, report) = cli(&root, &["--write-baseline", &flag]).unwrap();
    assert_eq!(report.diagnostics, []);
    assert_eq!(report.baselined, 4);
    let written = fs::read_to_string(&baseline).unwrap();
    let parsed: Value = serde_json::from_str(&written).unwrap();
    assert_eq!(parsed["version"], 1);
    let rules: Vec<&str> = parsed["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        rules,
        [
            "mixed::kinds,mixed::socket",
            "mixed::missing_reason",
            "mixed::reported",
            "mixed::typo"
        ]
    );
    assert!(!written.contains("main.rs"));

    // Moving code around keeps the baseline valid; a new finding is reported.
    let main = root.join("src/main.rs");
    let source = fs::read_to_string(&main).unwrap();
    fs::write(
        &main,
        format!("\n\n{source}\n#[allow(dead_code)]\nfn fresh() -> u32 {{\n    8\n}}\n"),
    )
    .unwrap();
    let (configuration, report) = cli(&root, &["--baseline", &flag]).unwrap();
    assert_eq!(found(&report), set(&["unwired-code mixed::fresh"]));
    assert_eq!(report.baselined, 4);
    assert!(
        render(&configuration, &report)
            .unwrap()
            .ends_with("\n1 finding in 1 file (4 suppressed, 4 baselined)\n")
    );

    cli(&root, &["--write-baseline", &flag]).unwrap();
    let again = fs::read_to_string(&baseline).unwrap();
    assert_eq!(
        again
            .lines()
            .filter(|line| line.contains("\"key\""))
            .count(),
        5
    );
    cli(&root, &["--write-baseline", &flag]).unwrap();
    assert_eq!(fs::read_to_string(&baseline).unwrap(), again);

    fs::write(&baseline, "{\"version\": 9, \"findings\": []}").unwrap();
    assert!(
        cli(&root, &["--baseline", &flag])
            .unwrap_err()
            .to_string()
            .contains("version 9")
    );
}

#[test]
fn json_follows_the_shared_contract() {
    let root = workspace("ux_mixed", None);
    let (configuration, report) = cli(&root, &["--json", "--profile", "all"]).unwrap();
    assert_eq!(configuration.format, Format::Json);
    let rendered = render(&configuration, &report).unwrap();
    let json: Value = serde_json::from_str(&rendered).unwrap();
    assert_eq!(json["schema_version"], 2);
    assert_eq!(json["tool"]["name"], "korsai");
    assert_eq!(json["tool"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(json["count"], 4);
    assert_eq!(json["suppressed"], 4);
    assert_eq!(json["baselined"], 0);
    // Fields come in the documented order.
    let in_order = |indent: &str, fields: &[&str]| {
        let at: Vec<usize> = fields
            .iter()
            .map(|field| rendered.find(&format!("\n{indent}\"{field}\": ")).unwrap())
            .collect();
        assert!(at.is_sorted(), "{fields:?} out of order in {rendered}");
    };
    in_order(
        "  ",
        &[
            "schema_version",
            "tool",
            "count",
            "suppressed",
            "baselined",
            "findings",
            "notes",
        ],
    );
    in_order(
        "      ",
        &[
            "rule",
            "severity",
            "profile",
            "category",
            "fingerprint",
            "message",
            "location",
            "evidence",
            "fix",
            "legit_if",
            "suppress",
            "docs_url",
        ],
    );
    let first = &json["findings"][0];
    assert_eq!(first.as_object().unwrap().len(), 12);
    assert_eq!(first["rule"], "module-cycle");
    assert_eq!(first["profile"], "architecture");
    assert_eq!(first["severity"], "warning");
    assert_eq!(first["category"], "Architecture & state");
    assert_eq!(
        first["location"],
        serde_json::json!({ "file": "src/kinds.rs", "line": 10, "column": 21, "end_line": 10, "end_column": 33 })
    );
    let unwired = &json["findings"][1];
    assert_eq!(unwired["rule"], "unwired-code");
    assert_eq!(unwired["severity"], "error");
    assert_eq!(
        json["notes"][0],
        serde_json::json!({
            "message": "unused korsai-ignore[silent-error]: nothing here is reported any more; remove it",
            "location": { "file": "src/main.rs", "line": 5, "column": 1, "end_line": 5, "end_column": 58 },
        })
    );
    assert_eq!(
        first["suppress"],
        "// korsai-ignore[module-cycle]: <reason>"
    );
    assert_eq!(first["fingerprint"].as_str().unwrap().len(), 16);
}

#[test]
fn sarif_carries_levels_regions_and_categories() {
    let root = workspace("ux_mixed", None);
    let (configuration, report) = cli(&root, &["--format", "sarif", "--profile", "all"]).unwrap();
    let sarif: Value = serde_json::from_str(&render(&configuration, &report).unwrap()).unwrap();
    assert_eq!(sarif["version"], "2.1.0");
    assert!(sarif["$schema"].as_str().unwrap().contains("sarif-2.1.0"));
    let run = &sarif["runs"][0];
    assert_eq!(run["tool"]["driver"]["name"], "korsai");
    let rules = run["tool"]["driver"]["rules"].as_array().unwrap();
    // One rule per page under docs/rules.
    let documented = fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/rules"))
        .unwrap()
        .count();
    assert_eq!(rules.len(), documented);
    assert!(rules.iter().all(|rule| rule["helpUri"]
        == format!(
            "https://github.com/PfauLabs/korsai/blob/main/docs/rules/{}.md",
            rule["id"].as_str().unwrap()
        )));
    let results = run["results"].as_array().unwrap();
    assert_eq!(results.len(), 4);
    for result in results {
        let index = usize::try_from(result["ruleIndex"].as_u64().unwrap()).unwrap();
        assert_eq!(rules[index]["id"], result["ruleId"]);
        let location = &result["locations"][0]["physicalLocation"];
        assert!(location["artifactLocation"]["uri"].is_string());
        assert!(location["region"]["startLine"].is_u64());
        assert!(
            location["region"]["startColumn"]
                .as_u64()
                .is_some_and(|column| column >= 1)
        );
        assert!(result["partialFingerprints"]["korsai/v1"].is_string());
        let region = &location["region"];
        assert_eq!(region["endLine"], region["startLine"]);
        assert!(region["endColumn"].as_u64() > region["startColumn"].as_u64());
        let level = if rules[index]["properties"]["tags"][1] == "slop" {
            "error"
        } else {
            "warning"
        };
        assert_eq!(result["level"], level);
        assert_eq!(rules[index]["defaultConfiguration"]["level"], level);
        let text = result["message"]["text"].as_str().unwrap();
        assert!(
            text.contains("\nevidence: ")
                && text.contains("\nfix: ")
                && text.contains("\nlegit if: ")
        );
    }
    assert_eq!(run["columnKind"], "unicodeCodePoints");
    assert_eq!(rules[0]["properties"]["tags"][0], "Architecture & state");
}

#[test]
fn command_line_mistakes_are_explained() {
    let error = |arguments: &[&str]| {
        parse(arguments.iter().map(|&argument| argument.to_owned()))
            .unwrap_err()
            .to_string()
    };
    assert_eq!(error(&["chekc"]), "unknown command or path `chekc`");
    assert!(error(&["--profile", "strict"]).contains("known profiles: slop, architecture, all"));
    assert!(error(&["--only", "tangel"]).contains("unknown rule `tangel`"));
    assert!(error(&["--format", "xml"]).contains("unknown format `xml`"));
    assert!(error(&["--color", "yes"]).contains("unknown color mode `yes`"));
    let (_, configuration) = parse(["--format".to_owned(), "sarif".to_owned()]).unwrap();
    assert_eq!(configuration.format, Format::Sarif);
    assert_eq!(configuration.color, Color::Auto);
    let (_, configuration) = parse(["--color=always".to_owned()]).unwrap();
    assert_eq!(configuration.color, Color::Always);
    for flag in [
        "--profile",
        "--only",
        "--baseline",
        "--write-baseline",
        "--format",
        "--color",
        "architecture",
    ] {
        assert!(korsai::USAGE.contains(flag), "{flag}");
    }

    let output = Command::new(env!("CARGO_BIN_EXE_korsai"))
        .arg("chekc")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .starts_with("korsai: unknown command or path `chekc`")
    );
}

/// What one variant of the `suppress` fixture is expected to give.
struct Suppression<'a> {
    variant: Option<&'a str>,
    reported: bool,
    notes: &'a [&'a str],
}

const fn case<'a>(variant: &'a str, reported: bool, notes: &'a [&'a str]) -> Suppression<'a> {
    Suppression {
        variant: Some(variant),
        reported,
        notes,
    }
}

#[test]
fn suppression_comments_cover_lines_and_files_and_explain_mistakes() {
    let cases = [
        Suppression {
            variant: None,
            reported: true,
            notes: &[],
        },
        // Past blank lines, comments and attributes to the item.
        case("next_line", false, &[]),
        case("trailing", false, &[]),
        case("file_wide", false, &[]),
        case(
            "no_reason",
            true,
            &[
                "src/main.rs:9:1: korsai-ignore[unwired-code] has no reason and is ignored; write `: <reason>` after it",
            ],
        ),
        case(
            "unknown_rule",
            true,
            &[
                "src/main.rs:9:1: korsai-ignore[unwired-code, no-such-rule] names unknown rule `no-such-rule` and is ignored",
            ],
        ),
        case(
            "no_rule",
            true,
            &[
                "src/main.rs:9:1: korsai-ignore names no rule and is ignored; write `korsai-ignore[<rule>]: <reason>`",
            ],
        ),
        case(
            "unused",
            true,
            &[
                "src/main.rs:5:1: unused korsai-ignore[silent-error]: nothing here is reported any more; remove it",
            ],
        ),
        case(
            "legacy",
            false,
            &[
                "src/main.rs:9:1: `korsai: allow(unwired-code)` is the old form; write `// korsai-ignore[unwired-code]: <reason>`",
            ],
        ),
        case(
            "legacy_file",
            false,
            &[
                "src/main.rs:1:1: `korsai: allow(unwired-code)` is the old form; write `// korsai-ignore-file[unwired-code]: <reason>`",
            ],
        ),
    ];
    let mut failures = Vec::new();
    for case in cases {
        let (_, report) = cli(&workspace("suppress", case.variant), &[]).unwrap();
        let found = (found(&report), report.suppressed, notes(&report));
        let reported: &[&str] = if case.reported {
            &["unwired-code suppress::unused"]
        } else {
            &[]
        };
        let wanted = (
            set(reported),
            usize::from(!case.reported),
            case.notes.iter().map(|&note| note.to_owned()).collect(),
        );
        if found != wanted {
            failures.push(format!(
                "{:?}: expected {wanted:?}, found {found:?}",
                case.variant
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn generated_files_drop_findings_located_in_them_and_impls_on_their_types() {
    let root = workspace("impl_away_pos", None);
    let only = ["--only", "impl-away-from-type"];
    let both = set(&[
        "impl-away-from-type fx::consumer::impl State",
        "impl-away-from-type fx::glue::<State as Step>",
    ]);
    assert_eq!(keys(&root, &only), both);

    write_toml(&root, "generated = [\"src/consumer.rs\"]\n");
    assert_eq!(
        keys(&root, &only),
        set(&["impl-away-from-type fx::glue::<State as Step>"])
    );

    write_toml(&root, "generated = [\"src/state.rs\"]\n");
    assert_eq!(keys(&root, &only), BTreeSet::new());
}

fn fix_cli(root: &Path, flags: &[&str]) -> Result<korsai::Fixed, korsai::Error> {
    let mut arguments = vec!["fix".to_owned(), root.display().to_string()];
    arguments.extend(flags.iter().map(|&flag| flag.to_owned()));
    let (request, configuration) = parse(arguments)?;
    let korsai::Request::Fix(fixing) = request else {
        panic!("not a fix request: {request:?}");
    };
    korsai::fix(&configuration, fixing)
}

fn fix_keys(diagnostics: &[korsai::Diagnostic]) -> BTreeSet<String> {
    diagnostics
        .iter()
        .map(|diagnostic| format!("{} {}", diagnostic.lint.name(), diagnostic.key))
        .collect()
}

#[test]
fn fix_makes_the_mechanical_changes_and_counts_the_rest() {
    let root = workspace("fix_mixed", None);
    let engine = root.join("fixme/src/engine.rs");
    let before = fs::read_to_string(&engine).unwrap();

    // Outside a git work tree the fixes could not be undone.
    let refused = fix_cli(&root, &[]).unwrap_err().to_string();
    assert!(refused.contains("--allow-dirty"), "{refused}");

    let fixable = set(&[
        "pub-without-workspace-user fixme::engine::Gauge::new",
        "synonym-function fixme::engine::Meter::count,total",
        "pub-without-workspace-user fixme::engine::scale",
        "unwired-code fixme::engine::unused",
    ]);
    let breaks = set(&["accessor-beside-pub-field fixme::engine::Gauge::level"]);
    let dry = fix_cli(&root, &["--allow-dirty", "--dry-run"]).unwrap();
    assert_eq!(fix_keys(&dry.applied), fixable);
    assert_eq!(fs::read_to_string(&engine).unwrap(), before);

    let fixed = fix_cli(&root, &["--allow-dirty"]).unwrap();
    assert_eq!(fix_keys(&fixed.applied), fixable);
    assert_eq!(fix_keys(&fixed.undone), breaks);
    assert_eq!(fix_keys(&fixed.unmatched), BTreeSet::new());
    assert_eq!(
        fix_keys(&fixed.gated),
        set(&["unwired-code fixme::engine::elsewhere"])
    );
    assert_eq!(
        fix_keys(&fixed.left.diagnostics),
        set(&[
            "accessor-beside-pub-field fixme::engine::Gauge::level",
            "silent-error fixme::engine::clean",
            "unwired-code fixme::engine::elsewhere",
            "unwired-code fixme::engine::tested",
        ])
    );
    let after = fs::read_to_string(&engine).unwrap();
    assert!(after.contains("pub(crate) fn scale("), "{after}");
    assert!(after.contains("    pub level: u32,"), "{after}");
    assert!(after.contains("pub(crate) fn new()"), "{after}");
    assert!(!after.contains("fn total"), "{after}");
    let app = fs::read_to_string(root.join("app/src/main.rs")).unwrap();
    assert!(app.contains("meter.count(), meter.count()"), "{app}");
    assert!(
        !after.contains("fn unused") && !after.contains("#[inline]"),
        "{after}"
    );
    assert!(
        after.contains("fn tested") && after.contains("fn elsewhere"),
        "{after}"
    );

    let text = korsai::render_fixed(&fixed);
    assert!(
        text.contains("korsai: fixed 4 findings")
            && text
                .contains("korsai: left 1 fixable finding as they were: the fix broke the build")
            && text.contains("korsai: 4 findings left that korsai could not fix by itself"),
        "{text}"
    );
}

#[test]
fn fix_drops_a_shim_and_imports_the_item_from_its_crate() {
    let root = workspace("shim_reexport_pos", None);
    let fixed = fix_cli(&root, &["--allow-dirty", "--only", "shim-reexport"]).unwrap();
    assert_eq!(
        fix_keys(&fixed.applied),
        set(&["shim-reexport facade::Compression"])
    );
    assert_eq!(fix_keys(&fixed.left.diagnostics), BTreeSet::new());
    let facade = fs::read_to_string(root.join("facade/src/lib.rs")).unwrap();
    assert!(!facade.contains("pub use"), "{facade}");
    let app = fs::read_to_string(root.join("app/src/main.rs")).unwrap();
    assert!(
        app.contains("use core_lib::model::Compression;") && !app.contains("use facade::"),
        "{app}"
    );
}
