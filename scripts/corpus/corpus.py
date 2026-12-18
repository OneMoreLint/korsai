#!/usr/bin/env python3
"""Reproducible corpus measurements for korsai. Method: docs/benchmarks.md.

    corpus.py run        clone (or reuse) pinned corpus repos, run korsai, write tables
    corpus.py precision  per-rule precision with 95% Wilson intervals from labeled findings
    corpus.py pin        resolve each manifest ref to a commit and rewrite the manifest

Only the standard library is used. Run with --help on any subcommand for its options.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import math
import os
import shutil
import subprocess
import sys
import time
from collections import Counter, defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parent.parent
DEFAULT_MANIFEST = HERE / "manifest.csv"

# Each finding names its rule's profile; korsai 0.1.0 did not, and these were its slop rules.
LEGACY_SLOP = {"blocking-in-async", "silent-error", "single-impl-trait", "stringly-error", "time-in-test", "unwired-code"}

LABEL_COLUMNS = ["fingerprint", "repo", "corpus", "rule", "location", "key", "message", "label", "annotator", "note"]
LABELS = {"tp": "TP", "fp": "FP", "unsure": "unsure"}
Z95 = 1.959963984540054


def log(message: str) -> None:
    print(f"corpus: {message}", file=sys.stderr, flush=True)


# --------------------------------------------------------------------------- manifest

def read_manifest(path: Path) -> list[dict[str, str]]:
    with path.open(newline="", encoding="utf-8") as handle:
        return [{k: (v or "").strip() for k, v in row.items()} for row in csv.DictReader(handle)]


def select(rows: list[dict[str, str]], args: argparse.Namespace) -> list[dict[str, str]]:
    only = {name for name in (args.only or "").split(",") if name}
    unknown = only - {row["name"] for row in rows}
    if unknown:
        sys.exit(f"corpus: --only names not in the manifest: {', '.join(sorted(unknown))}")
    chosen = []
    for row in rows:
        if only and row["name"] not in only:
            continue
        if args.corpus and row["corpus"] != args.corpus:
            continue
        if args.subset and row["subset"] != args.subset:
            continue
        chosen.append(row)
    return chosen


# --------------------------------------------------------------------------- checkout

def git(*argv: str, cwd: Path | None = None) -> str:
    return subprocess.run(["git", *argv], cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


def checkout(row: dict[str, str], cache: Path) -> Path:
    """Shallow-fetches exactly the pinned commit into <cache>/repos/<name>."""
    dest = cache / "repos" / row["name"]
    commit = row["commit"]
    if not commit:
        sys.exit(f"corpus: {row['name']} has no pinned commit; run `corpus.py pin` first")
    if (dest / ".git").is_dir():
        try:
            if git("rev-parse", "HEAD", cwd=dest) == commit:
                return dest
        except subprocess.CalledProcessError:
            pass
    else:
        dest.mkdir(parents=True, exist_ok=True)
        git("init", "-q", cwd=dest)
        git("remote", "add", "origin", row["url"], cwd=dest)
    log(f"{row['name']}: fetching {commit[:12]} from {row['url']}")
    git("fetch", "-q", "--depth", "1", "origin", commit, cwd=dest)
    git("checkout", "-q", "--detach", "FETCH_HEAD", cwd=dest)
    return dest


def copy_local(name: str, source: Path, cache: Path) -> Path:
    """Copies a local tree into the cache so korsai's target/korsai never lands in it."""
    dest = cache / "local" / name
    shutil.copytree(
        source,
        dest,
        dirs_exist_ok=True,
        symlinks=True,
        ignore=shutil.ignore_patterns("target", ".git"),
    )
    return dest


def workspace_root(checkout_dir: Path, override: str) -> Path:
    if override:
        return checkout_dir / override
    if (checkout_dir / "Cargo.toml").is_file():
        return checkout_dir
    manifests = sorted(
        (p for p in checkout_dir.rglob("Cargo.toml") if "target" not in p.parts),
        key=lambda p: (len(p.parts), str(p)),
    )
    if not manifests:
        sys.exit(f"corpus: no Cargo.toml under {checkout_dir}")
    return manifests[0].parent


# --------------------------------------------------------------------------- measuring

def rust_kloc(root: Path) -> tuple[float, str]:
    """Rust code lines in thousands: tokei's count if installed, else non-blank lines
    that are not `//` comments, over every *.rs outside target/ and .git/."""
    tokei = shutil.which("tokei")
    if tokei:
        out = subprocess.run(
            [tokei, "--output", "json", "--types", "Rust", "--exclude", "target", str(root)],
            capture_output=True, text=True, check=False,
        )
        if out.returncode == 0:
            try:
                return json.loads(out.stdout)["Rust"]["code"] / 1000, "tokei"
            except (KeyError, ValueError):
                pass
    lines = 0
    for path in root.rglob("*.rs"):
        rel = path.relative_to(root).parts
        if "target" in rel or ".git" in rel:
            continue
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        for line in text.splitlines():
            stripped = line.strip()
            if stripped and not stripped.startswith("//"):
                lines += 1
    return lines / 1000, "wc"


def workspace_packages(root: Path, offline: bool) -> tuple[str, str]:
    """(packages, packages with publish = false), or blanks when cargo is unavailable.
    Closed-world rules exempt the reachable API of publishable libraries, so the share
    of publish = false code says how much of a repo those rules can see at all."""
    cargo = shutil.which("cargo")
    if not cargo:
        return "", ""
    argv = [cargo, "metadata", "--no-deps", "--format-version", "1"]
    if offline:
        argv.append("--offline")
    out = subprocess.run(argv, cwd=root, capture_output=True, text=True, check=False)
    if out.returncode != 0:
        return "", ""
    packages = json.loads(out.stdout).get("packages", [])
    unpublished = sum(1 for p in packages if p.get("publish") == [])
    return str(len(packages)), str(unpublished)


def korsai_flags(korsai: str) -> list[str]:
    """`--format json --profile all` when this korsai has them, else the 0.1.0 `--json`."""
    out = subprocess.run([korsai, "--help"], capture_output=True, text=True, check=False)
    usage = out.stdout + out.stderr
    if "--format" in usage and "--profile" in usage:
        return ["--format", "json", "--profile", "all"]
    return ["--json"]


def diagnostics_of(document: object) -> list[dict]:
    if isinstance(document, dict):
        # `findings` since JSON schema 2; `diagnostics` before.
        document = document.get("findings", document.get("diagnostics", []))
    return [d for d in document if isinstance(d, dict)] if isinstance(document, list) else []


def rule_of(diagnostic: dict) -> str:
    return str(diagnostic.get("lint") or diagnostic.get("rule") or "unknown")


def location_of(diagnostic: dict) -> tuple[str, str]:
    location = diagnostic.get("location") or {}
    file = location.get("file") if isinstance(location, dict) else None
    line = location.get("line") if isinstance(location, dict) else None
    return str(file or ""), str(line or "")


def fingerprint(repo: str, diagnostic: dict) -> str:
    """Stable across re-runs at the same commit and across line shifts: repo, rule, the
    diagnostic key and the file."""
    file, _ = location_of(diagnostic)
    # Schema 2 drops the key; korsai's own fingerprint is a hash of the rule and the key.
    key = diagnostic.get("key") or diagnostic.get("fingerprint", "")
    material = "\0".join([repo, rule_of(diagnostic), str(key), file])
    return hashlib.sha256(material.encode("utf-8")).hexdigest()[:16]


def run_korsai(korsai: str, flags: list[str], root: Path, offline: bool, timeout: int) -> tuple[str, float, str, str]:
    env = dict(os.environ)
    if offline:
        env["CARGO_NET_OFFLINE"] = "true"
    started = time.monotonic()
    try:
        out = subprocess.run(
            [korsai, "check", str(root), *flags],
            capture_output=True, text=True, env=env, timeout=timeout, check=False,
        )
    except subprocess.TimeoutExpired:
        return "timeout", time.monotonic() - started, "", f"timed out after {timeout}s"
    seconds = time.monotonic() - started
    status = {0: "ok", 1: "findings"}.get(out.returncode, f"error({out.returncode})")
    return status, seconds, out.stdout, out.stderr


# --------------------------------------------------------------------------- run

def cmd_run(args: argparse.Namespace) -> int:
    rows = select(read_manifest(args.manifest), args)
    locals_: dict[str, Path] = {}
    for spec in args.local or []:
        name, _, path = spec.partition("=")
        corpus = ""
        if ":" in name:
            corpus, name = name.split(":", 1)
        if not path:
            sys.exit(f"corpus: --local expects [gold:|slop:]NAME=PATH, got {spec!r}")
        locals_[name] = Path(path).expanduser().resolve()
        if not any(row["name"] == name for row in rows):
            rows.append({"name": name, "corpus": corpus or "gold", "kind": "", "subset": "", "url": "",
                         "ref": "", "commit": "", "workspace": "", "notes": "local copy"})
    if args.local_only:
        rows = [row for row in rows if row["name"] in locals_]
    if not rows:
        sys.exit("corpus: nothing selected")

    korsai = args.korsai or shutil.which("korsai") or str(REPO_ROOT / "target" / "release" / "korsai")
    if not Path(korsai).exists() and not shutil.which(korsai):
        sys.exit(f"corpus: korsai not found ({korsai}); pass --korsai")
    version = subprocess.run([korsai, "--version"], capture_output=True, text=True, check=False).stdout.strip()
    flags = korsai_flags(korsai)
    log(f"using {korsai} ({version}) with {' '.join(flags)}")

    cache = args.cache.expanduser().resolve()
    out_dir = args.out.expanduser().resolve()
    (out_dir / "raw").mkdir(parents=True, exist_ok=True)

    results = []
    findings = []
    seen_rules: set[str] = set()
    slop_rules: set[str] = set()
    for row in rows:
        name = row["name"]
        if name in locals_:
            tree = copy_local(name, locals_[name], cache)
            commit = "local"
        else:
            tree = checkout(row, cache)
            commit = row["commit"]
        root = workspace_root(tree, row.get("workspace", ""))
        kloc, kloc_method = rust_kloc(root)
        packages, unpublished = workspace_packages(root, args.offline)
        log(f"{name}: korsai check ({kloc:.1f} KLOC)")
        status, seconds, stdout, stderr = run_korsai(korsai, flags, root, args.offline, args.timeout)
        (out_dir / "raw" / f"{name}.json").write_text(stdout, encoding="utf-8")
        (out_dir / "raw" / f"{name}.stderr").write_text(stderr, encoding="utf-8")
        counts: Counter[str] = Counter()
        if status in ("ok", "findings"):
            try:
                diagnostics = diagnostics_of(json.loads(stdout or "{}"))
            except ValueError:
                status, diagnostics = "bad-json", []
            for diagnostic in diagnostics:
                rule = rule_of(diagnostic)
                counts[rule] += 1
                profile = diagnostic.get("profile")
                if profile == "slop" or (profile is None and rule in LEGACY_SLOP):
                    slop_rules.add(rule)
                file, line = location_of(diagnostic)
                findings.append({
                    "fingerprint": fingerprint(name, diagnostic),
                    "repo": name,
                    "corpus": row["corpus"],
                    "rule": rule,
                    "location": f"{file}:{line}" if file else "",
                    "key": str(diagnostic.get("key") or diagnostic.get("fingerprint") or ""),
                    "message": str(diagnostic.get("message") or ""),
                    "label": "",
                    "annotator": "",
                    "note": "",
                })
        else:
            log(f"{name}: {status}: {stderr.strip().splitlines()[-1] if stderr.strip() else 'no stderr'}")
        seen_rules.update(counts)
        results.append({
            "name": name, "corpus": row["corpus"], "kind": row["kind"], "commit": commit,
            "status": status, "seconds": f"{seconds:.1f}", "kloc": f"{kloc:.2f}",
            "kloc_method": kloc_method, "packages": packages, "unpublished": unpublished,
            "total": sum(counts.values()), "counts": counts,
        })

    # Slop rules first, then architecture, each in name order.
    rules = sorted(seen_rules, key=lambda rule: (rule not in slop_rules, rule))
    write_results_csv(out_dir / "results.csv", results, rules)
    findings.sort(key=lambda f: (f["corpus"], f["repo"], f["rule"], f["location"], f["fingerprint"]))
    with (out_dir / "findings.csv").open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=LABEL_COLUMNS, lineterminator="\n")
        writer.writeheader()
        writer.writerows(findings)
    (out_dir / "summary.md").write_text(summary_markdown(results, rules, slop_rules, version, flags), encoding="utf-8")
    log(f"wrote {out_dir}/results.csv, summary.md, findings.csv (labeling sheet) and raw/")
    print((out_dir / "summary.md").read_text(encoding="utf-8"))
    return 0 if all(r["status"] in ("ok", "findings") for r in results) else 1


def write_results_csv(path: Path, results: list[dict], rules: list[str]) -> None:
    base = ["name", "corpus", "kind", "commit", "status", "seconds", "kloc", "kloc_method",
            "packages", "unpublished", "total"]
    with path.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.writer(handle, lineterminator="\n")
        writer.writerow(base + rules)
        for r in results:
            writer.writerow([r[c] for c in base] + [r["counts"].get(rule, 0) for rule in rules])


def summary_markdown(results: list[dict], rules: list[str], slop_rules: set[str], version: str,
                     flags: list[str]) -> str:
    anti = [r for r in rules if r in slop_rules]
    arch = [r for r in rules if r not in slop_rules]
    lines = [
        f"Measured with `{version}` (`korsai check <workspace> {' '.join(flags)}`).",
        "",
        "Counts are findings, not defects: precision needs labels (`corpus.py precision`).",
        "",
        "| Repo | Corpus | Kind | Status | KLOC | Packages (publish=false) | Total | Slop | Architecture | "
        + " | ".join(f"`{r}`" for r in rules) + " |",
        "|---|---|---|---|---:|---:|---:|---:|---:|" + "---:|" * len(rules),
    ]
    for r in results:
        c = r["counts"]
        pk = f"{r['packages']} ({r['unpublished']})" if r["packages"] else "n/a"
        lines.append(
            f"| {r['name']} | {r['corpus']} | {r['kind'] or '-'} | {r['status']} | {r['kloc']} | {pk} | {r['total']} | "
            f"{sum(c.get(x, 0) for x in anti)} | {sum(c.get(x, 0) for x in arch)} | "
            + " | ".join(str(c.get(rule, 0)) for rule in rules) + " |"
        )
    lines += ["", "Per corpus, over repos that completed (findings per KLOC in parentheses):", "",
              "| Corpus | Repos | KLOC | Slop | Architecture | " + " | ".join(f"`{r}`" for r in rules) + " |",
              "|---|---:|---:|---:|---:|" + "---:|" * len(rules)]
    by_corpus: dict[str, list[dict]] = defaultdict(list)
    for r in results:
        if r["status"] in ("ok", "findings"):
            by_corpus[r["corpus"]].append(r)
    for corpus in sorted(by_corpus):
        group = by_corpus[corpus]
        kloc = sum(float(r["kloc"]) for r in group)
        total: Counter[str] = Counter()
        for r in group:
            total.update(r["counts"])

        def cell(n: int) -> str:
            return f"{n} ({n / kloc:.3f})" if kloc else str(n)

        lines.append(
            f"| {corpus} | {len(group)} | {kloc:.1f} | {cell(sum(total[x] for x in anti))} | "
            f"{cell(sum(total[x] for x in arch))} | " + " | ".join(cell(total[rule]) for rule in rules) + " |"
        )
    failed = [r for r in results if r["status"] not in ("ok", "findings")]
    if failed:
        lines += ["", "Not measured: " + ", ".join(f"{r['name']} ({r['status']})" for r in failed)
                  + ". See raw/<name>.stderr."]
    return "\n".join(lines) + "\n"


# --------------------------------------------------------------------------- precision

def wilson(successes: int, n: int, z: float = Z95) -> tuple[float, float]:
    if n == 0:
        return 0.0, 1.0
    p = successes / n
    denom = 1 + z * z / n
    centre = (p + z * z / (2 * n)) / denom
    half = z * math.sqrt(p * (1 - p) / n + z * z / (4 * n * n)) / denom
    return max(0.0, centre - half), min(1.0, centre + half)


def cmd_precision(args: argparse.Namespace) -> int:
    votes: dict[str, list[str]] = defaultdict(list)
    meta: dict[str, dict[str, str]] = {}
    bad = 0
    for path in args.labels:
        with Path(path).open(newline="", encoding="utf-8") as handle:
            for row in csv.DictReader(handle):
                label = LABELS.get((row.get("label") or "").strip().lower())
                if not label:
                    if (row.get("label") or "").strip():
                        bad += 1
                    continue
                if args.corpus and row.get("corpus") and row["corpus"] != args.corpus:
                    continue
                fp = row["fingerprint"]
                votes[fp].append(label)
                meta.setdefault(fp, row)
    if bad:
        log(f"ignored {bad} rows whose label is not TP, FP or unsure")

    totals: Counter[str] = Counter()
    if args.findings:
        with Path(args.findings).open(newline="", encoding="utf-8") as handle:
            for row in csv.DictReader(handle):
                if not args.corpus or row.get("corpus") == args.corpus:
                    totals[row["rule"]] += 1

    per_rule: dict[str, Counter[str]] = defaultdict(Counter)
    multi = agree = 0
    for fp, labels in votes.items():
        decided = [label for label in labels if label != "unsure"]
        tally = Counter(decided)
        if len(labels) > 1:
            multi += 1
            agree += len(set(decided)) <= 1
        if tally["TP"] > tally["FP"]:
            final = "TP"
        elif tally["FP"] > tally["TP"]:
            final = "FP"
        else:
            final = "unsure"
        per_rule[meta[fp]["rule"]][final] += 1

    rules = sorted(set(per_rule) | set(totals))
    lines = [
        "| Rule | Labeled | TP | FP | Unsure | Precision | 95% Wilson interval |"
        + (" Findings | Labeled share |" if args.findings else ""),
        "|---|---:|---:|---:|---:|---:|---|" + ("---:|---:|" if args.findings else ""),
    ]
    for rule in rules:
        c = per_rule[rule]
        n = c["TP"] + c["FP"]
        labeled = n + c["unsure"]
        if n:
            low, high = wilson(c["TP"], n)
            prec, interval = f"{c['TP'] / n:.3f}", f"[{low:.3f}, {high:.3f}]"
        else:
            prec, interval = "n/a", "n/a"
        row = f"| `{rule}` | {labeled} | {c['TP']} | {c['FP']} | {c['unsure']} | {prec} | {interval} |"
        if args.findings:
            share = f"{labeled / totals[rule]:.0%}" if totals[rule] else "n/a"
            row += f" {totals[rule]} | {share} |"
        lines.append(row)
    lines.append("")
    lines.append("Precision = TP / (TP + FP); unsure labels are excluded from it and listed separately. "
                 "Findings labeled by several annotators take the majority of their TP/FP votes (a tie is unsure).")
    if multi:
        lines.append(f"Inter-annotator agreement: {agree}/{multi} multiply-labeled findings ({agree / multi:.0%}).")
    print("\n".join(lines))
    return 0


# --------------------------------------------------------------------------- pin

def cmd_pin(args: argparse.Namespace) -> int:
    rows = read_manifest(args.manifest)
    with args.manifest.open(newline="", encoding="utf-8") as handle:
        fieldnames = next(csv.reader(handle))
    only = {name for name in (args.only or "").split(",") if name}
    for row in rows:
        if only and row["name"] not in only:
            continue
        ref = row["ref"] or "HEAD"
        query = ref if ref == "HEAD" else f"refs/tags/{ref}"
        listing = git("ls-remote", row["url"], query, f"{query}^{{}}")
        refs = {name: sha for sha, name in (line.split("\t", 1) for line in listing.splitlines() if "\t" in line)}
        commit = refs.get(f"{query}^{{}}") or refs.get(query)
        if not commit:
            sys.exit(f"corpus: {row['url']} has no {ref}")
        if commit != row["commit"]:
            log(f"{row['name']}: {ref} -> {commit}")
        row["commit"] = commit
    with args.manifest.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=fieldnames, lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
    return 0


# --------------------------------------------------------------------------- main

def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)

    run = sub.add_parser("run", help="measure the corpus")
    run.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST)
    run.add_argument("--cache", type=Path, default=Path(os.environ.get("KORSAI_CORPUS_CACHE", "~/.cache/korsai-corpus")),
                     help="checkouts and copies live here (default: $KORSAI_CORPUS_CACHE or ~/.cache/korsai-corpus)")
    run.add_argument("--out", type=Path, default=REPO_ROOT / "target" / "corpus")
    run.add_argument("--korsai", help="korsai binary (default: korsai on PATH, else target/release/korsai)")
    run.add_argument("--only", help="comma-separated manifest names")
    run.add_argument("--corpus", choices=["gold", "slop"])
    run.add_argument("--subset", help="only rows whose subset column matches (e.g. nightly)")
    run.add_argument("--local", action="append", metavar="[gold:|slop:]NAME=PATH",
                     help="measure a local tree (copied into the cache first) instead of cloning")
    run.add_argument("--local-only", action="store_true", help="measure only the --local trees")
    run.add_argument("--offline", action="store_true", help="CARGO_NET_OFFLINE=true for cargo")
    run.add_argument("--timeout", type=int, default=3600, help="seconds per repo (default 3600)")
    run.set_defaults(func=cmd_run)

    precision = sub.add_parser("precision", help="precision per rule from labeled findings")
    precision.add_argument("labels", nargs="+", help="labeled CSVs in the findings.csv layout")
    precision.add_argument("--findings", help="findings.csv of the run, to report how much is labeled")
    precision.add_argument("--corpus", choices=["gold", "slop"])
    precision.set_defaults(func=cmd_precision)

    pin = sub.add_parser("pin", help="resolve refs to commits in the manifest")
    pin.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST)
    pin.add_argument("--only", help="comma-separated manifest names")
    pin.set_defaults(func=cmd_pin)

    args = parser.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
