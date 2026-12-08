#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The description of the app in the metainfo is in README.md word for word:
# each of its paragraphs is one of the README, whatever its line breaks. The
# website says what the app does in its own words.
#
# Usage: description.py SOURCE_ROOT

import pathlib
import re
import sys
import xml.etree.ElementTree as ElementTree

METAINFO = "data/me.bojanowski.Harvest.metainfo.xml.in"


def words(text):
    """`text` with each run of white space as one space."""
    return " ".join(text.split())


def main():
    root = pathlib.Path(sys.argv[1])
    description = ElementTree.parse(root / METAINFO).find("description")
    paragraphs = [words(p.text) for p in description.findall("p")]
    readme = (root / "README.md").read_text(encoding="utf-8")
    shown = {words(p) for p in re.split(r"\n\s*\n", readme)}
    problems = [
        f"README.md lacks a paragraph of the description: {text[:60]!r}"
        for text in paragraphs
        if text not in shown
    ]
    for problem in problems:
        print(problem)
    if problems or not paragraphs:
        return 1
    print(f"the {len(paragraphs)} paragraphs of the description are in README.md")
    return 0


if __name__ == "__main__":
    sys.exit(main())
