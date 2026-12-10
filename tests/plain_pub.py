#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Nothing in src/ is plain `pub`: the program is no library, and the
# compiler tells of an item of `pub(crate)` that nothing uses, also of a
# function only the tests call; `unreachable_pub` does not ask it of fields
# and of the modules at the root.
#
# Usage: plain_pub.py SOURCE_ROOT

import pathlib
import re
import sys


def main():
    root = pathlib.Path(sys.argv[1])
    files = sorted((root / "src").rglob("*.rs"))
    problems = []
    for path in files:
        text = path.read_text(encoding="utf-8")
        for match in re.finditer(r"(?m)^\s*pub (?!\()", text):
            line = text.count("\n", 0, match.start()) + 1
            problems.append(f"{path.relative_to(root)}:{line}: pub, not pub(crate)")
    for problem in problems:
        print(problem)
    if problems or not files:
        return 1
    print(f"nothing in the {len(files)} files of the program is plain pub")
    return 0


if __name__ == "__main__":
    sys.exit(main())
