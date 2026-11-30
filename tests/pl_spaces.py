#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# In po/pl.po a conjunction or a preposition of one letter (a, i, o, u, w,
# z) is followed by a no-break space (U+00A0), so that it does not end a
# line.
#
# Usage: pl_spaces.py SOURCE_ROOT

import ast
import pathlib
import re
import sys

ORDINARY_SPACE = re.compile(r"(?<!\w)[aiouwz] (?=\S)", re.IGNORECASE)


def translations(text):
    """The translations of a catalog, each with the line it starts on."""
    found = []
    inside = False
    for number, line in enumerate(text.splitlines(), 1):
        if line.startswith("msgstr"):
            inside = True
            found.append([number, ""])
            line = line[line.index('"') :]
        elif not line.startswith('"'):
            inside = False
        if inside:
            found[-1][1] += ast.literal_eval(line)
    # The first one is the header of the catalog.
    return found[1:]


def main():
    catalog = pathlib.Path(sys.argv[1]) / "po" / "pl.po"
    checked = translations(catalog.read_text(encoding="utf-8"))
    problems = [
        f"po/pl.po:{number}: an ordinary space after a word of one letter: {text}"
        for number, text in checked
        if ORDINARY_SPACE.search(text)
    ]
    for problem in problems:
        print(problem)
    if problems or not checked:
        return 1
    print("every word of one letter in po/pl.po is kept on the line of the next word")
    return 0


if __name__ == "__main__":
    sys.exit(main())
