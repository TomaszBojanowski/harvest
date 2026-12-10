#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Every function of an `impl` block that is not of a trait is called, named
# or written in a .ui file somewhere outside of itself and of the code of
# the tests; the compiler does not tell of a public one that is not. The
# check goes by the name alone, so one that shares its name with another
# in use is not found. Nothing in src/ is plain `pub`: the program is no
# library, and the compiler tells of an item of `pub(crate)` that nothing
# uses; `unreachable_pub` does not ask it of fields and of the modules at
# the root.
#
# Usage: unused_methods.py SOURCE_ROOT

import pathlib
import re
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from rust_code import end_of_item, program  # noqa: E402

IMPL = re.compile(r"^[ \t]*(?:unsafe\s+)?impl\b(?P<head>[^{;]*)\{", re.MULTILINE)
METHOD = re.compile(r"\bfn\s+(?P<name>\w+)")


def methods(code):
    """The functions of the `impl` blocks that are not of a trait: the
    name, where it is written, and where the function starts and ends."""
    for block in IMPL.finditer(code):
        if re.search(r"\bfor\b", re.sub(r"\bfor\s*<", "<", block["head"])):
            continue
        start = block.end() - 1
        end = end_of_item(code, start)
        position = block.end()
        while match := METHOD.search(code, position, end):
            position = end_of_item(code, match.end())
            yield match["name"], match.start("name"), match.start(), position


def main():
    root = pathlib.Path(sys.argv[1])
    _, code, ui = program(root)
    words = {}
    for path, text in code.items():
        for match in re.finditer(r"\w+", text):
            # A definition is no use.
            if not re.search(r"\bfn\s+$", text[max(0, match.start() - 8) : match.start()]):
                words.setdefault(match.group(), []).append((path, match.start()))
    in_ui = set(re.findall(r"\w+", ui))
    checked = 0
    problems = []
    for path, text in code.items():
        for name, at, start, end in methods(text):
            checked += 1
            used = any(
                other != path or not start <= position < end
                for other, position in words.get(name, [])
            )
            if not used and name not in in_ui:
                line = text.count("\n", 0, at) + 1
                problems.append(f"{path.relative_to(root)}:{line}: {name} is not used")
    for path in sorted((root / "src").rglob("*.rs")):
        text = path.read_text(encoding="utf-8")
        for match in re.finditer(r"(?m)^\s*pub (?!\()", text):
            line = text.count("\n", 0, match.start()) + 1
            problems.append(f"{path.relative_to(root)}:{line}: pub, not pub(crate)")
    for problem in problems:
        print(problem)
    if problems or not checked:
        return 1
    print(f"each of the {checked} functions of the types is used")
    return 0


if __name__ == "__main__":
    sys.exit(main())
