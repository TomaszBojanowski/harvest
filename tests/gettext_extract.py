#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Every text the code passes to gettext reaches the translations:
# - po/POTFILES.in lists every file with a translatable text, and nothing
#   else;
# - xgettext extracts every literal of `gettext(…)`, `ngettext(…)`,
#   `pgettext(…)` and `npgettext(…)` in the Rust code. xgettext (0.26, 1.0) does
#   not look into a macro called by a path (`glib::clone!(…)`,
#   `std::format!(…)`), nor at a call by a path (`gettextrs::gettext(…)`):
#   such a text would stay untranslated without any warning;
# - each language of po/LINGUAS has a translation of every text of the
#   files of POTFILES.in as they are now: a text changed in the code, a .ui
#   file or the metainfo is not translated by the entry of its old words.
#
# Usage: gettext_extract.py SOURCE_ROOT. Without xgettext the check is
# skipped (77), but not under HARVEST_TESTS_STRICT=1, which `meson test`
# sets.

import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

CALLS = {"gettext": ("msgid",), "ngettext": ("msgid", "plural"),
         "pgettext": ("ctxt", "msgid"), "npgettext": ("ctxt", "msgid", "plural")}
TRANSLATABLE_UI = re.compile(r'translatable="yes"')
RUST_ESCAPES = {"n": "\n", "t": "\t", "r": "\r", "0": "\0", "\\": "\\", '"': '"', "'": "'"}


def rust_string(text, i):
    """The value of the string literal at `text[i]` and the index after it,
    or None when there is no string literal there."""
    raw = re.match(r'r(#*)"', text[i:])
    if raw:
        hashes = raw.group(1)
        start = i + raw.end()
        end = text.index('"' + hashes, start)
        return text[start:end], end + 1 + len(hashes)
    if text[i] != '"':
        return None
    value, j = [], i + 1
    while text[j] != '"':
        if text[j] == "\\":
            nxt = text[j + 1]
            if nxt == "u":
                close = text.index("}", j)
                value.append(chr(int(text[j + 3 : close], 16)))
                j = close + 1
                continue
            if nxt == "\n":
                j += 2
                while text[j] in " \t\n":
                    j += 1
                continue
            value.append(RUST_ESCAPES.get(nxt, nxt))
            j += 2
            continue
        value.append(text[j])
        j += 1
    return "".join(value), j + 1


def skip_space(text, i):
    """The index after whitespace and comments at `text[i]`."""
    while True:
        while i < len(text) and text[i].isspace():
            i += 1
        if text.startswith("//", i):
            i = text.find("\n", i)
            i = len(text) if i < 0 else i
        elif text.startswith("/*", i):
            i = text.index("*/", i) + 2
        else:
            return i


def calls_in(text):
    """The gettext calls of a Rust file: (name, line, arguments or None when
    an argument is not a literal, called by a path)."""
    found = []
    i = 0
    while i < len(text):
        c = text[i]
        if text.startswith("//", i) or text.startswith("/*", i):
            i = skip_space(text, i)
            continue
        if c == '"' or (c == "r" and re.match(r'r#*"', text[i:]) and not text[i - 1].isalnum()):
            literal = rust_string(text, i)
            if literal:
                i = literal[1]
                continue
        if c == "'":
            # A character, not a lifetime.
            char = re.match(r"'(\\.|\\u\{[0-9a-fA-F]+\}|[^\\'])'", text[i:])
            i += char.end() if char else 1
            continue
        word = re.match(r"[A-Za-z_][A-Za-z0-9_]*", text[i:])
        if not word:
            i += 1
            continue
        name = word.group(0)
        start, i = i, i + word.end()
        if name not in CALLS or (start > 0 and (text[start - 1].isalnum() or text[start - 1] == "_")):
            continue
        j = skip_space(text, i)
        if j >= len(text) or text[j] != "(":
            continue
        by_path = text[:start].rstrip().endswith("::")
        args = []
        j += 1
        for _ in CALLS[name]:
            j = skip_space(text, j)
            literal = rust_string(text, j)
            if literal is None:
                args = None
                break
            args.append(literal[0])
            j = skip_space(text, literal[1])
            if text[j] == ",":
                j += 1
        found.append((name, text.count("\n", 0, start) + 1, args, by_path))
    return found


def unescape_po(s):
    return re.sub(r'\\(.)', lambda m: {"n": "\n", "t": "\t", "r": "\r"}.get(m.group(1), m.group(1)), s)


def pot_entries(path):
    """The (context, msgid) pairs of a .pot file."""
    entries, current, key = set(), {}, None
    for line in path.read_text().splitlines() + [""]:
        match = re.match(r'(msgctxt|msgid|msgid_plural|msgstr(?:\[\d\])?) "(.*)"$', line)
        if match:
            key = match.group(1)
            current[key] = current.get(key, "") + unescape_po(match.group(2))
        elif line.startswith('"') and key:
            current[key] += unescape_po(line[1:-1])
        elif not line.strip():
            if current.get("msgid"):
                entries.add((current.get("msgctxt"), current["msgid"]))
            current, key = {}, None
    return entries


def untranslated(root, pot):
    """What msgcmp says of each language of po/LINGUAS against `pot`,
    made from all of POTFILES.in."""
    subprocess.run(
        ["xgettext", "--no-git", "--from-code=UTF-8", "--files-from=po/POTFILES.in", "-o", str(pot)],
        check=True,
        cwd=root,
    )
    problems = []
    lines = (root / "po" / "LINGUAS").read_text().splitlines()
    languages = [word for line in lines if not line.startswith("#") for word in line.split()]
    for language in languages:
        compared = subprocess.run(
            ["msgcmp", f"po/{language}.po", str(pot)], cwd=root, capture_output=True, text=True
        )
        if compared.returncode != 0:
            told = [line for line in compared.stderr.splitlines() if "msgcmp:" not in line][:6]
            problems.append(f"po/{language}.po does not translate the texts as they are now:")
            problems += [f"  {line}" for line in told]
    return problems


def main():
    root = pathlib.Path(sys.argv[1])
    if not shutil.which("xgettext"):
        print("xgettext not found: the extraction cannot be checked")
        return 1 if os.environ.get("HARVEST_TESTS_STRICT") == "1" else 77
    listed = [line.strip() for line in (root / "po" / "POTFILES.in").read_text().splitlines()
              if line.strip() and not line.startswith("#")]
    problems = []

    candidates = sorted(p for p in (root / "src").rglob("*") if p.suffix in (".rs", ".ui"))
    candidates += sorted((root / "data").glob("*.in")) + sorted((root / "data").glob("*.gschema.xml"))
    for path in candidates:
        rel = str(path.relative_to(root))
        text = path.read_text()
        translatable = (
            any(calls_in(text)) if path.suffix == ".rs"
            else path.parent.name == "data" or bool(TRANSLATABLE_UI.search(text))
        )
        if translatable and rel not in listed:
            problems.append(f"{rel} has translatable texts, but is not in POTFILES.in")
        if not translatable and rel in listed:
            problems.append(f"{rel} is in POTFILES.in, but has no translatable text")
    for rel in listed:
        if not (root / rel).is_file():
            problems.append(f"POTFILES.in lists {rel}, which does not exist")

    rust = [rel for rel in listed if rel.endswith(".rs")]
    with tempfile.TemporaryDirectory() as tmp:
        pot = pathlib.Path(tmp) / "harvest.pot"
        subprocess.run(
            ["xgettext", "--no-git", "--from-code=UTF-8", "--add-comments", "-o", str(pot), *rust],
            check=True,
            cwd=root,
        )
        extracted = pot_entries(pot) if pot.exists() else set()
        problems += untranslated(root, pathlib.Path(tmp) / "all.pot")
    for rel in rust:
        for name, line, args, by_path in calls_in((root / rel).read_text()):
            where = f"{rel}:{line}"
            if by_path:
                problems.append(f"{where}: {name}(…) called by a path is not extracted")
                continue
            if args is None:
                problems.append(f"{where}: {name}(…) has an argument that is not a literal")
                continue
            fields = dict(zip(CALLS[name], args))
            if (fields.get("ctxt"), fields["msgid"]) not in extracted:
                problems.append(f"{where}: xgettext misses {fields['msgid']!r} (inside a macro called by a path?)")

    for problem in problems:
        print(problem)
    if problems:
        return 1
    print("POTFILES.in is complete, xgettext extracts every text of the code, and each language translates it")
    return 0


if __name__ == "__main__":
    sys.exit(main())
