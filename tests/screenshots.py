#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The screenshots of a release are in data/screenshots/ and, for the
# addresses the metainfo gives them on the website, in website/screenshots/:
# every PNG of one has the same bytes as its copy in the other, and none is
# missing from either. The pictures of the website alone (WebP) do not count.
# The copy in data/ belongs to the source of the release, with the metainfo
# that names it, so that it stays when the website changes.
#
# Usage: screenshots.py SOURCE_ROOT

import pathlib
import sys


def pictures(folder):
    return {p.relative_to(folder): p.read_bytes() for p in folder.rglob("*.png")}


def main():
    root = pathlib.Path(sys.argv[1])
    data = pictures(root / "data" / "screenshots")
    website = pictures(root / "website" / "screenshots")
    problems = [f"website/screenshots/{p} is missing" for p in sorted(data.keys() - website.keys())]
    problems += [f"data/screenshots/{p} is missing" for p in sorted(website.keys() - data.keys())]
    problems += [f"{p} differs between data/ and website/"
                 for p in sorted(data.keys() & website.keys()) if data[p] != website[p]]
    for problem in problems:
        print(problem)
    if problems:
        return 1
    print(f"the {len(data)} screenshots in data/ and website/ are the same")
    return 0


if __name__ == "__main__":
    sys.exit(main())
