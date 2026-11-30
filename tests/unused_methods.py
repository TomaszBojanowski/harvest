#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Every function of an `impl` block that is not of a trait is called, named
# or written in a .ui file somewhere outside of itself and of the code of
# the tests; the compiler does not tell of a public one that is not. The
# check goes by the name alone, so one that shares its name with another
# in use is not found.
#
# Usage: unused_methods.py SOURCE_ROOT

import pathlib
import re
import sys

# Comments, strings and characters, so that only code is left.
NOT_CODE = re.compile(
    r"//[^\n]*|/\*.*?\*/"
    r'|b?r(?P<hashes>#*)".*?"(?P=hashes)'
    r'|b?"(?:\\.|[^"\\])*"'
    r"|b?'(?:\\(?:u\{[0-9a-fA-F]+\}|x[0-9a-fA-F]{2}|.)|[^'\\\n])'",
    re.DOTALL,
)
TEST_ONLY = re.compile(r"#\[cfg\(test\)\]")
TEST_FILE = re.compile(r"#\[cfg\(test\)\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;")
IMPL = re.compile(r"^[ \t]*(?:unsafe\s+)?impl\b(?P<head>[^{;]*)\{", re.MULTILINE)
METHOD = re.compile(r"\bfn\s+(?P<name>\w+)")


def blank(match):
    """Spaces for what is taken out, with its lines kept."""
    return re.sub(r"[^\n]", " ", match.group())


def end_of_item(code, start):
    """Where the item that starts at `start` ends: its `;` or its braces."""
    depth = 0
    for position in range(start, len(code)):
        letter = code[position]
        if letter == "{":
            depth += 1
        elif letter == "}":
            depth -= 1
            if depth <= 0:
                return position + 1
        elif letter == ";" and depth == 0:
            return position + 1
    return len(code)


def without_tests(code):
    """The code with its `#[cfg(test)]` items taken out."""
    while match := TEST_ONLY.search(code):
        end = end_of_item(code, match.end())
        code = code[: match.start()] + blank(re.match(r"(?s).*", code[match.start() : end])) + code[end:]
    return code


def sources(root):
    """The code of the program, by path, and what its .ui files say."""
    raw = {path: path.read_text(encoding="utf-8") for path in sorted((root / "src").rglob("*.rs"))}
    code = {path: NOT_CODE.sub(blank, text) for path, text in raw.items()}
    tests = set()
    for path, text in code.items():
        # The modules of main.rs, lib.rs and mod.rs are next to them.
        folder = path.parent if path.stem in ("main", "lib", "mod") else path.with_suffix("")
        for match in TEST_FILE.finditer(text):
            tests.add(folder / f"{match.group(1)}.rs")
    ui = "\n".join(p.read_text(encoding="utf-8") for p in sorted((root / "src").rglob("*.ui")))
    return {path: without_tests(text) for path, text in code.items() if path not in tests}, ui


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
    code, ui = sources(root)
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
    for problem in problems:
        print(problem)
    if problems or not checked:
        return 1
    print(f"each of the {checked} functions of the types is used")
    return 0


if __name__ == "__main__":
    sys.exit(main())
