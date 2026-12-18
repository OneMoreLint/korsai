mod baseline;
mod config;
mod diagnostic;
mod facts;
mod fix;
mod graph;
mod lints;
mod output;
mod rules;
mod scan;
mod settings;
mod suppress;
pub mod wire;

use std::collections::BTreeSet;
use std::path::PathBuf;

pub use config::{Color, Configuration, Fixing, Format, Request, USAGE, parse};
pub use diagnostic::{Change, Diagnostic, Edit, Error, Lint, Location, Note};
pub use facts::models;
pub use fix::{Fixed, fix, render as render_fixed};
pub use lints::counted;
pub use rules::{Profile, Severity};

/// Where users report korsai crashes and missing facts (shared by `korsai` and `korsai-driver`).
pub const BUG_REPORT_URL: &str = "https://github.com/PfauLabs/korsai/issues/new";

/// The findings of one run, and what was hidden from them.
#[derive(Debug, Default)]
pub struct Report {
    /// Findings to act on: selected, not excluded, suppressed or baselined.
    pub diagnostics: Vec<Diagnostic>,
    /// Findings hidden by a `korsai-ignore` comment with a reason.
    pub suppressed: usize,
    /// Findings hidden because the baseline records them.
    pub baselined: usize,
    /// Remarks that are not findings, such as unused suppressions.
    pub notes: Vec<Note>,
    /// The workspace root that locations are relative to.
    pub root: PathBuf,
}

/// Analyzes the workspace at `configuration.root` via `rustc_driver` and returns the
/// findings of the selected rules that are left to act on.
///
/// # Errors
///
/// Returns an error when the settings or the baseline are invalid, or Cargo or
/// `korsai-driver` cannot analyze the workspace.
pub fn run(configuration: &Configuration) -> Result<Vec<Diagnostic>, Error> {
    check(configuration).map(|report| report.diagnostics)
}

/// Like [`run`], and also counts what suppressions and the baseline hid.
///
/// Rules come from `--only`, else `--profile`, else the settings, else every rule.
/// Then findings under
/// the settings' `exclude_paths` or the `xtask` package, in their `generated` files (and `impl`s
/// on a type declared in one), findings suppressed with a reason and findings
/// in the baseline are dropped. `--write-baseline` records the findings left
/// before the baseline step and then hides them all.
///
/// # Errors
///
/// Returns an error when the settings or the baseline are invalid, the baseline
/// cannot be written, or Cargo or `korsai-driver` cannot analyze the workspace.
pub fn check(configuration: &Configuration) -> Result<Report, Error> {
    let located = facts::locate(configuration)?;
    let settings =
        settings::Settings::load(configuration, located.workspace_root(), located.xtask_dir())?;
    let known = match &configuration.baseline {
        Some(path) => baseline::read(path)?,
        None => BTreeSet::new(),
    };
    let mut program = facts::analyze(located, configuration, settings.models())?;
    for file in &mut program.files {
        if settings.generated(&file.path) {
            file.generated = true;
        }
    }
    let mut diagnostics = lints::check(&program, settings.selected(), settings.options());
    diagnostics.retain(|diagnostic| {
        settings.selected().contains(&diagnostic.lint)
            && !diagnostic
                .location
                .as_ref()
                .is_some_and(|location| settings.out_of_scope(&location.file))
    });
    let files: BTreeSet<String> = program
        .files
        .iter()
        .filter(|file| !settings.out_of_scope(&file.path))
        .map(|file| file.path.clone())
        .collect();
    let outcome = suppress::apply(
        &settings.workspace,
        &files,
        settings.selected(),
        diagnostics,
    );
    let mut diagnostics = outcome.kept;
    let baselined = if let Some(path) = &configuration.write_baseline {
        baseline::write(path, &diagnostics)?;
        let count = diagnostics.len();
        diagnostics.clear();
        count
    } else if known.is_empty() {
        0
    } else {
        let before = diagnostics.len();
        diagnostics.retain(|diagnostic| !known.contains(&baseline::fingerprint(diagnostic)));
        before - diagnostics.len()
    };
    Ok(Report {
        baselined,
        diagnostics,
        suppressed: outcome.suppressed,
        notes: outcome.notes,
        root: settings.workspace,
    })
}

/// Ensures the pinned nightly `rustc-dev` toolchain is installed via `rustup`
/// when running outside a standalone bundle, plus the standard library for
/// `configuration.target` when one is given.
///
/// # Errors
///
/// Returns an error if `rustup` is unavailable or fails to install the toolchain,
/// or the target's standard library cannot be installed.
pub fn setup(configuration: &Configuration) -> Result<(), Error> {
    facts::setup(configuration.target.as_deref())
}

/// Runs `work` over `items` in parallel across up to `available_parallelism()` threads
/// (reusing the caller thread as worker 0) and returns results in exact input order.
pub(crate) fn parallel_map<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let workers = worker_count(items.len());
    if workers <= 1 {
        return items.iter().map(&work).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut buckets: Vec<Vec<(usize, R)>> = (0..workers).map(|_| Vec::new()).collect();
    let run_worker = |bucket: &mut Vec<(usize, R)>| loop {
        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(item) = items.get(index) else {
            break;
        };
        bucket.push((index, work(item)));
    };
    std::thread::scope(|scope| {
        let mut iter = buckets.iter_mut();
        let first = iter.next();
        for bucket in iter {
            let run_worker = &run_worker;
            scope.spawn(move || run_worker(bucket));
        }
        if let Some(bucket) = first {
            run_worker(bucket);
        }
    });
    let mut ordered: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    for (index, value) in buckets.into_iter().flatten() {
        if let Some(slot) = ordered.get_mut(index) {
            *slot = Some(value);
        }
    }
    ordered.into_iter().flatten().collect()
}

fn worker_count(tasks: usize) -> usize {
    if tasks <= 1 {
        return tasks;
    }
    // Fall back to serial execution when the OS cannot report available parallelism.
    let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    cpus.min(tasks)
}

/// Renders `report` in the format requested by `configuration`.
///
/// # Errors
///
/// Returns an error if serializing JSON or SARIF output fails.
pub fn render(configuration: &Configuration, report: &Report) -> Result<String, Error> {
    match configuration.format {
        Format::Text => Ok(output::text(report, configuration.color.enabled())),
        Format::Json => output::json(report),
        Format::Sarif => output::sarif(report),
    }
}
