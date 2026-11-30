#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The files of the repository say how things are, not how they came to be;
# the history is in git:
# - comments without history: "previously", "no longer", "used to", the
#   steps of the plan;
# - in the documents, dates only in the tables of decisions; a date in
#   inline code (an example path) is data, not history.
#
# Usage: history.py SOURCE_ROOT

import pathlib
import re
import subprocess
import sys

HISTORY = re.compile(
    r"\bpreviously\b|\bno longer\b|\bused to (?:be|have|show|read|go)\b|\bM\d+ step \d+\b"
    r"|\buntil M\d+\b|\bsince (?:version )?\d+\.\d+\b",
    re.IGNORECASE,
)
DATE = re.compile(r"\b20\d\d-\d\d-\d\d\b")
INLINE_CODE = re.compile(r"`[^`]*`")
BINARY = {".png", ".jpg", ".svg", ".lock", ".mp4", ".rw2", ".heic"}
# The decisions are dated; mock data of the mockups is content.
DECISIONS = "docs/DECYZJE.md"
MOCKUPS = "docs/makiety/"


def tracked(root):
    files = subprocess.run(
        ["git", "ls-files"], cwd=root, capture_output=True, text=True, check=True
    ).stdout.split()
    # This file names what it looks for.
    return [
        f
        for f in files
        if pathlib.PurePath(f).suffix.lower() not in BINARY and f != "tests/history.py"
    ]


def comments(rel, text):
    """The comments of a file, by line number."""
    found = []
    for number, line in enumerate(text.splitlines(), 1):
        if rel.endswith(".rs"):
            index = line.find("//")
            if index >= 0:
                found.append((number, line[index:]))
        elif line.lstrip().startswith(("#", "<!--", "-->")) or "<!--" in line:
            found.append((number, line))
    return found


def main():
    root = pathlib.Path(sys.argv[1])
    problems = []
    for rel in tracked(root):
        path = root / rel
        if not path.is_file() or rel == DECISIONS:
            continue
        text = path.read_text(errors="replace")
        if rel.endswith(".md"):
            for number, line in enumerate(text.splitlines(), 1):
                if DATE.search(INLINE_CODE.sub("", line)) and not line.startswith("| D"):
                    problems.append(f"{rel}:{number}: a date outside the table of decisions")
        elif not (rel.startswith(MOCKUPS) and rel.endswith(".html")):
            for number, comment in comments(rel, text):
                if HISTORY.search(comment):
                    problems.append(f"{rel}:{number}: history in a comment")

    for problem in problems:
        print(problem)
    if problems:
        return 1
    print("no history in the comments, dates only in the tables of decisions")
    return 0


if __name__ == "__main__":
    sys.exit(main())
