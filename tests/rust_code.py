# SPDX-License-Identifier: GPL-3.0-or-later
#
# The code of the program for the checks of tests/: each Rust file of src/
# without the code of the tests (the items under `#[cfg(test)]` and the
# files of the test modules they declare), and what the .ui files say.

import re

# Comments, strings and characters, so that only code is left.
NOT_CODE = re.compile(
    r"//[^\n]*|/\*.*?\*/"
    r'|b?r(?P<hashes>#*)".*?"(?P=hashes)'
    r'|b?"(?:\\.|[^"\\])*"'
    r"|b?'(?:\\(?:u\{[0-9a-fA-F]+\}|x[0-9a-fA-F]{2}|.)|[^'\\\n])'",
    re.DOTALL,
)
TEST_ONLY = re.compile(r"#\[cfg\(test\)\]")
TEST_FILE = re.compile(
    r"#\[cfg\(test\)\]\s*(?:#\[path\s*=\s*\"(?P<path>[^\"]+)\"\]\s*)?"
    r"(?:pub(?:\([^)]*\))?\s+)?mod\s+(?P<name>\w+)\s*;"
)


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


def without(text, spans):
    """`text` with spaces in `spans`."""
    for start, end in spans:
        text = text[:start] + re.sub(r"[^\n]", " ", text[start:end]) + text[end:]
    return text


def program(root):
    """By path, the text of each Rust file of the program and its code
    alone (without comments, strings and characters), both without the
    tests; and the text of the .ui files."""
    raw = {path: path.read_text(encoding="utf-8") for path in sorted((root / "src").rglob("*.rs"))}
    code = {path: NOT_CODE.sub(blank, text) for path, text in raw.items()}
    tests = set()
    for path, text in raw.items():
        for match in TEST_FILE.finditer(text):
            if match["path"]:
                # A path given is next to the file that names it.
                tests.add(path.parent / match["path"])
            else:
                # The modules of main.rs, lib.rs and mod.rs are next to them.
                own = path.stem in ("main", "lib", "mod")
                folder = path.parent if own else path.with_suffix("")
                tests.add(folder / f"{match['name']}.rs")
    texts, codes = {}, {}
    for path, text in code.items():
        if path in tests:
            continue
        spans = [(m.start(), end_of_item(text, m.end())) for m in TEST_ONLY.finditer(text)]
        texts[path] = without(raw[path], spans)
        codes[path] = without(text, spans)
    ui = "\n".join(p.read_text(encoding="utf-8") for p in sorted((root / "src").rglob("*.ui")))
    return texts, codes, ui
