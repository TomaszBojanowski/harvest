#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The resources have no orphans and the look comes from GTK and libadwaita
# alone (PLAN.md 5.1):
# - every file of src/harvest.gresource.xml is used: a .ui file by its
#   path, an icon by its name;
# - there is no style sheet: no .css file and no CssProvider;
# - every style class set in the code or in a .ui file is a class of GTK
#   or libadwaita;
# - the code and the .ui files name no colours.
# Code under `#[cfg(test)]` does not count.
#
# Usage: resources.py SOURCE_ROOT

import pathlib
import re
import sys

# Loaded by AdwApplication from the resource base path, never named.
LOADED_BY_ADWAITA = {"shortcuts-dialog.ui"}

# Style classes of GTK and libadwaita the app may set. A class joins the
# list only when it is in the style sheet of libadwaita.
TOOLKIT_CLASSES = {
    "accent", "boxed-list", "caption", "card", "data-table", "destructive-action", "devel",
    "dimmed", "error", "flat", "heading", "inline", "monospace", "navigation-sidebar",
    "numeric", "osd", "pill", "raised", "selection-mode", "success",
    "suggested-action", "title-1", "title-2", "title-3", "title-4", "toolbar",
    "warning",
}

SET_IN_CODE = [
    re.compile(r"css_classes\(\s*&?\[([^\]]*)\]"),
    re.compile(r"(?:add|remove|has)_css_class\(\s*(\"[^\"]+\")"),
]
SET_IN_UI = re.compile(r"<class name=\"([^\"]+)\"")
COLOUR = re.compile(r"#[0-9a-fA-F]{6}\b|#[0-9a-fA-F]{3}\b(?!\])|\brgba?\(")
TEST_MODULE = re.compile(r"^#\[cfg\(test\)\]\s*\n\s*(?:pub )?mod tests", re.MULTILINE)


def without_tests(text):
    """The text before the test module at the end of a file."""
    match = TEST_MODULE.search(text)
    return text[: match.start()] if match else text


def main():
    root = pathlib.Path(sys.argv[1])
    src = root / "src"
    rust = {p: without_tests(p.read_text()) for p in sorted(src.rglob("*.rs"))}
    ui = {p: p.read_text() for p in sorted(src.rglob("*.ui"))}
    code = "\n".join(rust.values())
    problems = []

    bundle = (src / "harvest.gresource.xml").read_text()
    for attributes, name in re.findall(r"<file([^>]*)>([^<]+)</file>", bundle):
        alias = re.search(r"alias=\"([^\"]+)\"", attributes)
        published = alias[1] if alias else name
        if published in LOADED_BY_ADWAITA:
            continue
        if published.startswith("icons/"):
            icon = pathlib.PurePath(published).stem
            # The application icon is found by the application ID.
            if not icon.startswith("me.bojanowski.Harvest") and f'"{icon}"' not in code:
                problems.append(f"the icon {icon} ({name}) is not used")
        elif f"/{published}" not in code and f'"{published}"' not in code:
            problems.append(f"the resource {published} is not used")
        if not (src / name).is_file() and not (root / "data" / name).is_file():
            problems.append(f"the resource {name} does not exist")

    for folder in (src, root / "data"):
        for css in folder.rglob("*.css"):
            problems.append(f"{css.relative_to(root)}: no style sheet of our own (PLAN.md 5.1)")
    if "CssProvider" in code:
        problems.append("the code loads a style sheet (CssProvider)")

    set_classes = {}
    for path, text in ui.items():
        for name in SET_IN_UI.findall(text):
            set_classes.setdefault(name, path)
    for path, text in rust.items():
        for pattern in SET_IN_CODE:
            for found in pattern.findall(text):
                for name in re.findall(r"\"([^\"]+)\"", found):
                    set_classes.setdefault(name, path)
    for name, path in sorted(set_classes.items()):
        if name not in TOOLKIT_CLASSES:
            problems.append(f"{path.relative_to(root)}: the class {name} is not one of GTK or libadwaita")

    for path, text in {**rust, **ui}.items():
        for number, line in enumerate(text.splitlines(), 1):
            if COLOUR.search(line) and not line.lstrip().startswith("#["):
                problems.append(f"{path.relative_to(root)}:{number}: a colour in the code")

    for problem in problems:
        print(problem)
    if problems:
        return 1
    print("every resource is used, no style sheet, only classes of GTK and libadwaita")
    return 0


if __name__ == "__main__":
    sys.exit(main())
