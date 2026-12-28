#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The repository has the text of its licence, and every source file names
# its licence in an SPDX line among its first three lines: GPL-3.0-or-later
# for the code, the build files and the data, CC0-1.0 for the metainfo,
# CC-BY-SA-4.0 for the application icons, also on the website. Documents
# (Markdown, the HTML of the mockups, pictures), the files of the test card,
# Cargo.lock, the licence itself and the CNAME of the website, which GitHub
# Pages reads as the domain alone, have none. The Immich logo of the
# website is a copy of its file as Immich has it: its licence (AGPL-3.0-only)
# is in immich-logo.svg.license next to it.
#
# Usage: spdx.py SOURCE_ROOT

import fnmatch
import pathlib
import re
import subprocess
import sys

WITHOUT = ["*.md", "*.png", "*.webp", "*.ico", "docs/makiety/*.html", "tests/fixtures/*",
           "Cargo.lock", "LICENSE", "website/CNAME", "website/immich-logo.svg"]
# Copies of the files of others, each with its licence in a file next to it.
OF_OTHERS = ["website/immich-logo.svg"]
LICENCES = [
    ("data/*.metainfo.xml.in", "CC0-1.0"),
    ("data/icons/*.svg", "CC-BY-SA-4.0"),
    ("website/icon.svg", "CC-BY-SA-4.0"),
    ("website/immich-logo.svg.license", "AGPL-3.0-only"),
    ("*", "GPL-3.0-or-later"),
]
SPDX = re.compile(r"SPDX-License-Identifier: ([\w.+-]+)")


def main():
    root = pathlib.Path(sys.argv[1])
    problems = []
    if not (root / "LICENSE").is_file():
        problems.append("LICENSE is missing")
    files = subprocess.run(
        ["git", "ls-files"], cwd=root, capture_output=True, text=True, check=True
    ).stdout.split()
    for rel in OF_OTHERS:
        if f"{rel}.license" not in files:
            problems.append(f"{rel}: no {rel}.license next to it")
    for rel in files:
        if any(fnmatch.fnmatch(rel, pattern) for pattern in WITHOUT):
            continue
        path = root / rel
        if not path.is_file():
            continue
        expected = next(lic for pattern, lic in LICENCES if fnmatch.fnmatch(rel, pattern))
        head = "\n".join(path.read_text(errors="replace").splitlines()[:3])
        found = SPDX.search(head)
        if not found:
            problems.append(f"{rel}: no SPDX line among the first three lines")
        elif found.group(1) != expected:
            problems.append(f"{rel}: {found.group(1)}, not {expected}")

    for problem in problems:
        print(problem)
    if problems:
        return 1
    print("every source file names its licence")
    return 0


if __name__ == "__main__":
    sys.exit(main())
