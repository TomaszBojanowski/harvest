#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# build-aux/zrzuty.sh runs the app in a home of its own: the home, runtime,
# configuration, data, cache and state folders and the session bus it gives
# the app are none of those of the person who runs the script, so the app
# reads no pictures folder, database or settings of theirs. Of the folders
# of that person only the names under their home come along, and stand
# under the home of the app.
#
# The script runs here in a copy of its folder, as a person with a home in
# a temporary folder, with programs that stand for git, ninja, magick and
# gsettings; the one for meson writes down what the app would be given.
#
# Usage: own_home.py SOURCE_ROOT. Without Xvfb, dbus-run-session or unshare
# the check is skipped (77), but not under HARVEST_TESTS_STRICT=1.

import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

SCRIPT = "build-aux/zrzuty.sh"
OWN = ["HOME", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"]
STANDS_FOR = {
    "git": 'case "$1" in rev-parse) echo abc1234 ;; esac',
    "ninja": ":",
    "magick": ":",
    "gsettings": "echo \"':close'\"",
    # The app: what it is given, then the line the script waits for.
    "meson": '{ env; echo "== user-dirs"; cat "$XDG_CONFIG_HOME/user-dirs.dirs"; echo "== end"; }'
    ' >> "$OWN_HOME_SEEN"; echo "screenshot saved"',
}


def launches(seen):
    """What each start of the app was given: its variables and its user-dirs.dirs."""
    found = []
    for record in seen.split("== end\n")[:-1]:
        variables, _, dirs = record.partition("== user-dirs\n")
        found.append((dict(line.split("=", 1) for line in variables.splitlines() if "=" in line), dirs))
    return found


def main():
    root = pathlib.Path(sys.argv[1])
    missing = [tool for tool in ["Xvfb", "dbus-run-session", "unshare"] if not shutil.which(tool)]
    if missing:
        print(f"{', '.join(missing)} not found: {SCRIPT} cannot be run")
        return 1 if os.environ.get("HARVEST_TESTS_STRICT") == "1" else 77
    with tempfile.TemporaryDirectory() as work:
        work = pathlib.Path(work)
        tree, programs, person = work / "tree", work / "programs", work / "person"
        (tree / "build-aux").mkdir(parents=True)
        (tree / "build").mkdir()
        for name in [SCRIPT, "build-aux/hide-cards.sh"]:
            shutil.copy(root / name, tree / name)
        programs.mkdir()
        for name, body in STANDS_FOR.items():
            (programs / name).write_text(f"#!/bin/sh\n{body}\n", encoding="utf-8")
            (programs / name).chmod(0o755)
        (person / "config").mkdir(parents=True)
        (person / "config" / "user-dirs.dirs").write_text(
            f'XDG_PICTURES_DIR="$HOME/Obrazy"\nXDG_VIDEOS_DIR="{person}/Wideo"\n', encoding="utf-8"
        )
        theirs = {
            "HOME": str(person),
            "XDG_RUNTIME_DIR": str(person / "runtime"),
            "XDG_CONFIG_HOME": str(person / "config"),
            "XDG_DATA_HOME": str(person / "data"),
            "XDG_CACHE_HOME": str(person / "cache"),
            "XDG_STATE_HOME": str(person / "state"),
            "DBUS_SESSION_BUS_ADDRESS": f"unix:path={person}/bus",
        }
        seen = work / "seen"
        env = dict(os.environ, **theirs, OWN_HOME_SEEN=str(seen))
        env["PATH"] = f"{programs}{os.pathsep}{env['PATH']}"
        ran = subprocess.run(
            ["sh", str(tree / SCRIPT)], env=env, capture_output=True, text=True, timeout=300, check=False
        )
        given = launches(seen.read_text(encoding="utf-8")) if seen.exists() else []
        problems = []
        if ran.returncode != 0 or not given:
            problems.append(f"{SCRIPT} did not run the app: {ran.stdout[-300:]}{ran.stderr[-300:]}")
        for variables, dirs in given:
            for name in OWN:
                value = variables.get(name, "")
                if not value or pathlib.Path(value).is_relative_to(person):
                    problems.append(f"the app gets {name}={value!r} of the person who runs the script")
            if variables.get("DBUS_SESSION_BUS_ADDRESS") in (None, theirs["DBUS_SESSION_BUS_ADDRESS"]):
                problems.append("the app gets the session bus of the person who runs the script")
            if variables.get("GSETTINGS_BACKEND") != "memory":
                problems.append("the settings of the app are not kept in memory")
            if 'XDG_PICTURES_DIR="$HOME/Obrazy"' not in dirs or str(person) in dirs:
                problems.append(f"the folders of the app are not under its own home: {dirs!r}")
        problems = sorted(set(problems))
    if problems:
        print("\n".join(problems))
        return 1
    print(f"{SCRIPT} gives the app a home, folders and a bus of its own, {len(given)} times")
    return 0


if __name__ == "__main__":
    sys.exit(main())
