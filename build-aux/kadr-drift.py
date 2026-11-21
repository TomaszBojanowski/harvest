#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The code taken from Kadr stays as Kadr has it, or differs for a reason.
# A file taken from Kadr says so on its second line:
#
#   // From Kadr: <path in Kadr> (<commit of Kadr>), unchanged.
#   // From Kadr: <path in Kadr> (<commit of Kadr>), adapted: <reason>.
#
# - an unchanged file is the same as the original at that commit, both
#   formatted by rustfmt (edition 2024), without these two header lines;
# - an adapted file reports how many lines differ;
# - any file fails when Kadr changed the original after that commit: the
#   change is to be taken over, or the commit moved on with a reason.
#
# Usage: kadr-drift.py SOURCE_ROOT KADR_DIR. Kadr is not part of this
# repository; without KADR_DIR the check does not apply.

import pathlib
import re
import subprocess
import sys

MARK = re.compile(r"^// From Kadr: (\S+) \(([0-9a-f]+)\), (unchanged|adapted: .+)\.$")


def rustfmt(text):
    return subprocess.run(
        ["rustfmt", "--edition", "2024"], input=text, capture_output=True, text=True, check=True
    ).stdout


def body(text):
    """`text` without its SPDX line and its line about Kadr."""
    lines = text.splitlines(keepends=True)
    while lines and (lines[0].startswith("// SPDX") or lines[0].startswith("// From Kadr")):
        lines.pop(0)
    while lines and not lines[0].strip():
        lines.pop(0)
    return "".join(lines)


def git(kadr, *args, check=True):
    return subprocess.run(["git", "-C", str(kadr), *args], capture_output=True, text=True, check=check)


def main():
    root = pathlib.Path(sys.argv[1])
    if len(sys.argv) < 3 or not sys.argv[2]:
        print("not applicable: no folder of Kadr given")
        return 0
    kadr = pathlib.Path(sys.argv[2])
    problems, report = [], []
    for path in sorted((root / "src").rglob("*.rs")):
        lines = path.read_text().splitlines()
        found = next((MARK.match(line) for line in lines[:3] if MARK.match(line)), None)
        if not found:
            continue
        rel = path.relative_to(root)
        original, commit, status = found.groups()
        shown = git(kadr, "show", f"{commit}:{original}", check=False)
        if shown.returncode != 0:
            problems.append(f"{rel}: Kadr has no {original} at {commit}")
            continue
        ours, theirs = rustfmt(body(path.read_text())), rustfmt(shown.stdout)
        # Lines in one and not in the other: a measure, not a diff.
        changed = len(set(ours.splitlines()) ^ set(theirs.splitlines()))
        if status == "unchanged" and ours != theirs:
            problems.append(f"{rel}: marked unchanged, but differs from {original} at {commit}")
        elif status != "unchanged":
            report.append(f"{rel}: adapted, about {changed} lines differ")
        since = git(kadr, "diff", "--quiet", commit, "HEAD", "--", original, check=False)
        if since.returncode != 0:
            head = git(kadr, "rev-parse", "--short", "HEAD").stdout.strip()
            problems.append(f"{rel}: Kadr changed {original} after {commit} (now {head})")

    for line in report:
        print(line)
    for problem in problems:
        print(problem)
    if problems:
        return 1
    print("the code taken from Kadr matches its marks")
    return 0


if __name__ == "__main__":
    sys.exit(main())
