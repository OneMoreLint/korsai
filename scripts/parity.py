#!/usr/bin/env python3
"""Compare the finding keys of onemorelint and deslop-please on every fixture.

Each fixture in tests/fixtures, and each variant in tests/variants/<fixture>/<variant>
copied over it, is linted by both tools. The script prints the keys that only one
tool reports and exits 1 when any differ. DESLOP_PLEASE names the deslop binary,
ONEMORELINT the onemorelint one.
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DESLOP = os.environ.get("DESLOP_PLEASE", "deslop-please")
ONEMORELINT = os.environ.get("ONEMORELINT", os.path.join(ROOT, "target", "release", "onemorelint"))


def keys(command, workspace):
    run = subprocess.run(command + ["--json"], cwd=workspace, capture_output=True, text=True)
    if run.returncode not in (0, 1):
        return {"error " + run.stderr.strip()[:200]}
    return {d["lint"] + " " + d["key"] for d in json.loads(run.stdout)["diagnostics"]}


def cases():
    fixtures = os.path.join(ROOT, "tests", "fixtures")
    variants = os.path.join(ROOT, "tests", "variants")
    for fixture in sorted(os.listdir(fixtures)):
        yield fixture, None
        family = os.path.join(variants, fixture)
        if os.path.isdir(family):
            for variant in sorted(os.listdir(family)):
                yield fixture, variant


def main():
    filters = sys.argv[1:]
    differ = False
    for fixture, variant in cases():
        name = fixture if variant is None else f"{fixture}/{variant}"
        if filters and not any(name.startswith(f) for f in filters):
            continue
        with tempfile.TemporaryDirectory() as scratch:
            workspace = os.path.join(scratch, fixture)
            shutil.copytree(os.path.join(ROOT, "tests", "fixtures", fixture), workspace)
            if variant is not None:
                shutil.copytree(os.path.join(ROOT, "tests", "variants", fixture, variant), workspace, dirs_exist_ok=True)
            theirs = keys([DESLOP, "--lang", "rust"], workspace)
            ours = keys([ONEMORELINT], workspace)
        status = "same" if theirs == ours else "DIFFER"
        differ |= theirs != ours
        print(f"{status:6} {name}: {len(ours)} findings")
        for key in sorted(theirs - ours):
            print(f"         only deslop:      {key}")
        for key in sorted(ours - theirs):
            print(f"         only onemorelint: {key}")
    sys.exit(1 if differ else 0)


if __name__ == "__main__":
    main()
