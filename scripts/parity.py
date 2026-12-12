#!/usr/bin/env python3
"""Compare the finding keys of onemorelint and deslop-please on every fixture.

Each fixture in tests/fixtures, and each variant in tests/variants/<fixture>/<variant>
copied over it, is linted by both tools. The script prints the keys that only one
tool reports and exits 1 when a difference is not listed in DELIBERATE.
DESLOP_PLEASE names the deslop binary, ONEMORELINT the onemorelint one.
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

# Differences that onemorelint makes on purpose: (keys only deslop reports, keys only onemorelint reports).
DELIBERATE = {
    # A setter that only stores a parameter does not lend the field, unless a getter also reads it.
    "setter": ({"field-leak setter::guard::MoveGuard::pending_teleport"}, set()),
    # Macro bodies of the same package are expanded and read.
    "macros": (set(), {"field-leak macros::queue::Queue::spare"}),
    # Methods called through a generic bound resolve to the trait.
    "generic_bound": (set(), {"shallow-module rng"}),
    # A clock reached through a renamed re-export is still the real clock.
    "clock": (set(), {"time-in-test clock::reads_a_renamed_clock"}),
}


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
        expected = DELIBERATE.get(name, (set(), set()))
        found = (theirs - ours, ours - theirs)
        status = "same" if theirs == ours else "chosen" if found == expected else "DIFFER"
        differ |= found != expected
        print(f"{status:6} {name}: {len(ours)} findings")
        for key in sorted(theirs - ours):
            print(f"         only deslop:      {key}")
        for key in sorted(ours - theirs):
            print(f"         only onemorelint: {key}")
    sys.exit(1 if differ else 0)


if __name__ == "__main__":
    main()
