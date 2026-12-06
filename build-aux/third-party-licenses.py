#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The crates of Cargo.lock that Harvest is built with on Linux, each with
# its license as its crate says it, in THIRD-PARTY-LICENSES.md: those in the
# program and those used only to build it. Run it again when Cargo.lock
# changes; with --check it says whether the file is as it would write it,
# and nothing else is written (`meson test`). It reads `cargo metadata`
# without the network, so the crates must have been fetched.
#
# Usage: build-aux/third-party-licenses.py [--check] [SOURCE_ROOT]

import json
import pathlib
import subprocess
import sys

TARGET = "x86_64-unknown-linux-gnu"
# Licenses a GPL-3.0-or-later program can take code under.
FITTING = {
    "0BSD", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause",
    "BSD-3-Clause", "ISC", "MIT", "Unicode-3.0", "Unlicense", "Zlib",
}
HEAD = """\
# Licenses of the dependencies

Harvest is licensed under GPL-3.0-or-later (see `LICENSE`). It is built with
these Rust crates from `Cargo.lock`, each under its own license, as the
crate states it; every one of them can be used in a GPL-3.0-or-later program.
`build-aux/third-party-licenses.py` writes this file.

The Flatpak also has exiv2 and gexiv2, both GPL-2.0-or-later
(`build-aux/flatpak/`). GTK, libadwaita, GLib, GStreamer and the other
libraries come from the GNOME runtime.
"""


def crates(root):
    metadata = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--offline", "--format-version", "1",
             "--filter-platform", TARGET],
            cwd=root, check=True, capture_output=True, text=True,
        ).stdout
    )
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    start = metadata["resolve"]["root"]

    def reached(kinds):
        seen, todo = set(), [start]
        while todo:
            node = todo.pop()
            if node in seen:
                continue
            seen.add(node)
            for dep in nodes[node]["deps"]:
                if any(k["kind"] in kinds for k in dep["dep_kinds"]):
                    todo.append(dep["pkg"])
        seen.discard(start)
        return seen

    inside = reached({None})
    building = reached({None, "build"}) - inside
    row = lambda i: (packages[i]["name"], packages[i]["version"],
                     packages[i].get("license") or "see its files")
    return sorted(map(row, inside)), sorted(map(row, building))


def fits(expression):
    """One of the choices of each part of `expression` is in FITTING."""
    parts = expression.replace("/", " OR ").split(" AND ")
    return all(
        any(choice.strip("() ") in FITTING for choice in part.split(" OR "))
        for part in parts
    )


def table(rows):
    lines = ["| Crate | Version | License |", "|---|---|---|"]
    lines += [f"| {name} | {version} | {license} |" for name, version, license in rows]
    return "\n".join(lines)


def main():
    args = [a for a in sys.argv[1:] if a != "--check"]
    root = pathlib.Path(args[0] if args else pathlib.Path(__file__).parent / "..").resolve()
    inside, building = crates(root)
    unfit = [f"{n} {v}: {l}" for n, v, l in inside + building if not fits(l)]
    if unfit:
        print("Licenses not known to fit GPL-3.0-or-later:", *unfit, sep="\n  ")
        sys.exit(1)
    text = (f"{HEAD}\n## In the program\n\n{table(inside)}\n\n"
            f"## Used only to build it\n\n{table(building)}\n")
    out = root / "THIRD-PARTY-LICENSES.md"
    if "--check" in sys.argv:
        if not out.exists() or out.read_text() != text:
            print(f"{out.name} is not as Cargo.lock: run build-aux/third-party-licenses.py")
            sys.exit(1)
        return
    out.write_text(text)


if __name__ == "__main__":
    main()
