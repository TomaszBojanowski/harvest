#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The two manifests of Flatpak in build-aux/flatpak/ are the same app: they
# differ only in the comment and the id at the top and in the type of build
# and the profile, so that a permission, a module or what is cleaned up is
# never in one of them alone. The tour in the sandbox runs the Devel one.
#
# Usage: flatpak_manifests.py SOURCE_ROOT

import pathlib
import sys

APP = "me.bojanowski.Harvest"
# What the app has, and what the Devel one has instead.
OPTIONS = [
    ("-Dbuildtype=release", "-Dbuildtype=debug"),
    ("-Dprofile=default", "-Dprofile=development"),
]


def body(path, app):
    """The SPDX line of the manifest at `path` and its lines after the id
    `app`, without the comment between them."""
    lines = path.read_text(encoding="utf-8").splitlines()
    start = lines.index(f"id: {app}")
    if not all(line.startswith("#") for line in lines[1:start]):
        raise ValueError(f"{path.name}: only a comment comes before the id")
    return "\n".join([lines[0], *lines[start + 1 :]])


def main():
    folder = pathlib.Path(sys.argv[1]) / "build-aux" / "flatpak"
    try:
        app = body(folder / f"{APP}.yml", APP)
        devel = body(folder / f"{APP}.Devel.yml", f"{APP}.Devel")
    except (OSError, ValueError) as e:
        print(e)
        return 1
    for release, debug in OPTIONS:
        if app.count(release) != 1 or devel.count(debug) != 1:
            print(f"the app has {release} once, the Devel one {debug} once")
            return 1
        app = app.replace(release, debug)
    if app != devel:
        print(f"{APP}.yml and {APP}.Devel.yml differ beyond the id, the build and the profile")
        return 1
    print("the two manifests of Flatpak are the same app")
    return 0


if __name__ == "__main__":
    sys.exit(main())
