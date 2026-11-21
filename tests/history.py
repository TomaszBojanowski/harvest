#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The files of the repository say how things are, not how they came to be:
# - no mention of the tools the code was written with, outside the one
#   section of README.md that says how the program is made;
# - comments without history ("previously", "no longer", steps of the
#   plan); the history is in git;
# - in the documents, dates only in the tables of decisions.
#
# Usage: history.py SOURCE_ROOT

import pathlib
import re
import subprocess
import sys

# The section of README.md that says how the program is made.
MAKING_OF = "## How Harvest is made"

TOOL_WORDS = re.compile(
    r"\bclaude\b|\banthropic\b|\bllm\b|co-authored-by|claude-session|\bchatgpt\b|\bcopilot\b",
    re.IGNORECASE,
)
TOOL_ABBREVIATION = re.compile(r"\bAI\b")
HISTORY = re.compile(
    r"\bpreviously\b|\bno longer\b|\bused to (?:be|have|show|read|go)\b|\bM\d+ step \d+\b"
    r"|\buntil M\d+\b|\bsince (?:version )?\d+\.\d+\b",
    re.IGNORECASE,
)
DATE = re.compile(r"\b20\d\d-\d\d-\d\d\b")
BINARY = {".png", ".jpg", ".svg", ".lock", ".mp4"}
# Mock data of the mockups (folder names with dates, the history of
# imports) is content, not history.
MOCKUPS = "docs/makiety/"


def tracked(root):
    files = subprocess.run(
        ["git", "ls-files"], cwd=root, capture_output=True, text=True, check=True
    ).stdout.split()
    return [f for f in files if pathlib.PurePath(f).suffix not in BINARY and f != "tests/history.py"]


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


def without_making_of(text):
    """README.md without the section that says how the program is made."""
    lines, kept, skipping = text.splitlines(), [], False
    for line in lines:
        if line.startswith("## "):
            skipping = line.strip() == MAKING_OF
        kept.append("" if skipping else line)
    return "\n".join(kept)


def main():
    root = pathlib.Path(sys.argv[1])
    problems = []
    for rel in tracked(root):
        path = root / rel
        if not path.is_file():
            continue
        text = path.read_text(errors="replace")
        if rel == "README.md":
            text = without_making_of(text)
        lines = text.splitlines()
        for number, line in enumerate(lines, 1):
            if TOOL_WORDS.search(line) or TOOL_ABBREVIATION.search(line):
                problems.append(f"{rel}:{number}: names a tool the code was written with")
        if rel.endswith(".md"):
            for number, line in enumerate(lines, 1):
                if DATE.search(line) and not line.startswith("| D"):
                    problems.append(f"{rel}:{number}: a date outside the table of decisions")
        elif not (rel.startswith(MOCKUPS) and rel.endswith(".html")):
            for number, comment in comments(rel, text):
                if HISTORY.search(comment):
                    problems.append(f"{rel}:{number}: history in a comment")

    for problem in problems:
        print(problem)
    if problems:
        return 1
    print("no history and no mention of the tools in the repository")
    return 0


if __name__ == "__main__":
    sys.exit(main())
