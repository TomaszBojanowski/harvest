#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The description of the app in the metainfo is on the website word for word:
# each of its paragraphs is one of the section "What it does" of
# website/index.html, and its translation in po/pl.po one of that of
# website/pl/index.html, with a typographic apostrophe on the pages.
# README.md has a shorter one of its own.
#
# Usage: description.py SOURCE_ROOT

import ast
import html
import pathlib
import re
import sys
import xml.etree.ElementTree as ElementTree

METAINFO = "data/me.bojanowski.Harvest.metainfo.xml.in"


def catalog(text):
    """The translations of a catalog without plural forms, by their text."""
    found = {}
    key = part = None
    for line in text.splitlines():
        if line.startswith(("msgid ", "msgstr ")):
            if part == "msgstr":
                found[key[0]] = key[1]
            part = line.split(" ", 1)[0]
            if part == "msgid":
                key = ["", ""]
            line = line[line.index('"') :]
        elif not line.startswith('"'):
            if part == "msgstr":
                found[key[0]] = key[1]
            part = None
            continue
        if part:
            key[part == "msgstr"] += ast.literal_eval(line)
    if part == "msgstr":
        found[key[0]] = key[1]
    return found


def what_it_does(page):
    """The paragraphs of the section "What it does" of `page`."""
    start = page.index('<section id="what"')
    section = page[start : page.index("</section>", start)]
    return [html.unescape(p) for p in re.findall(r"<p>(.*?)</p>", section, re.S)]


def main():
    root = pathlib.Path(sys.argv[1])
    description = ElementTree.parse(root / METAINFO).find("description")
    paragraphs = [p.text for p in description.findall("p")]
    translations = catalog((root / "po" / "pl.po").read_text(encoding="utf-8"))
    problems = []
    for page, texts in [
        ("website/index.html", paragraphs),
        ("website/pl/index.html", [translations.get(p, "") for p in paragraphs]),
    ]:
        shown = what_it_does((root / page).read_text(encoding="utf-8"))
        for text in texts:
            if not text or text.replace("'", "’") not in shown:
                problems.append(f"{page} lacks a paragraph of the description: {text[:60]!r}")
    for problem in problems:
        print(problem)
    if problems or not paragraphs:
        return 1
    print(f"the {len(paragraphs)} paragraphs of the description are on both pages")
    return 0


if __name__ == "__main__":
    sys.exit(main())
