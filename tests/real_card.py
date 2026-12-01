#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The variable that lets a debug build delete from a real card is named only
# where it is read and in the script for the trial of the author, so that no
# test, script or other code sets it; and only the engine of the deletion
# takes files off a card.
#
# Usage: real_card.py SOURCE_ROOT

import pathlib
import subprocess
import sys

root = pathlib.Path(sys.argv[1])
ONLY = {
    "HARVEST_DEBUG_" + "REAL_CARD": {"src/deletion/guard.rs", "build-aux/proba-usuwania.sh"},
    "unlink" + "at": {"src/deletion/sys.rs"},
}

listed = subprocess.run(
    ["git", "-C", root, "ls-files", "--cached", "--others", "--exclude-standard"],
    capture_output=True, text=True, check=True,
).stdout.splitlines()
failed = False
for word, allowed in ONLY.items():
    found = set()
    for name in listed:
        try:
            text = (root / name).read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        if word in text:
            found.add(name)
    if found != allowed:
        print(f"{word}: expected in {sorted(allowed)}, found in {sorted(found)}")
        failed = True
sys.exit(failed)
