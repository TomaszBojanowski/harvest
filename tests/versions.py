#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# One version everywhere: the project of meson.build, the package of
# Cargo.toml (shown in About) and of Cargo.lock, the newest release of the
# metainfo and the badge of the website in English and Polish. Meson runs it
# when it sets up a build folder, and as a test.
#
# Usage: versions.py SOURCE_ROOT

import pathlib
import re
import sys
import tomllib


def main():
    root = pathlib.Path(sys.argv[1])
    meson = re.search(r"^  version: '([^']+)',$", (root / "meson.build").read_text(), re.M)
    metainfo = (root / "data" / "me.bojanowski.Harvest.metainfo.xml.in").read_text()
    release = re.search(r'<release version="([^"]+)"', metainfo)
    lock = tomllib.loads((root / "Cargo.lock").read_text())["package"]
    versions = {
        "meson.build": meson.group(1) if meson else None,
        "Cargo.toml": tomllib.loads((root / "Cargo.toml").read_text())["package"]["version"],
        "Cargo.lock": next((p["version"] for p in lock if p["name"] == "harvest"), None),
        "the newest release of the metainfo": release.group(1) if release else None,
    }
    for page, word in (("website/index.html", "Version"), ("website/pl/index.html", "Wersja")):
        text = (root / page).read_text(encoding="utf-8")
        badge = re.search(rf'<p class="badge">{word} ([^<]+)</p>', text)
        versions[f"the badge of {page}"] = badge.group(1) if badge else None
    if len(set(versions.values())) != 1:
        print("The versions differ:", *(f"{k}: {v}" for k, v in versions.items()), sep="\n  ")
        sys.exit(1)
    print(f"Every place says {versions['meson.build']}")


if __name__ == "__main__":
    main()
