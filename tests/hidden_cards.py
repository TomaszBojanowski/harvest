#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The cards of the computer are hidden in one place, build-aux/hide-cards.sh,
# which every script that runs the app in a namespace of mounts reads: no
# other file mounts over /run/media, /media or /run/mount, so that no copy
# can lack one of them.
#
# Usage: hidden_cards.py SOURCE_ROOT

import pathlib
import re
import subprocess
import sys

root = pathlib.Path(sys.argv[1])
HELPER = "build-aux/hide-cards.sh"
MOUNT = re.compile(r"mount -t tmpfs tmpfs /(run/media|media|run/mount)\b")

listed = subprocess.run(
    ["git", "-C", root, "ls-files", "--cached", "--others", "--exclude-standard"],
    capture_output=True, text=True, check=True,
).stdout.splitlines()
problems = []
for name in listed:
    if name == HELPER or name == "tests/hidden_cards.py":
        continue
    try:
        text = (root / name).read_text(encoding="utf-8")
    except (UnicodeDecodeError, IsADirectoryError, FileNotFoundError):
        continue
    for number, line in enumerate(text.splitlines(), 1):
        if MOUNT.search(line):
            problems.append(f"{name}:{number}: hides cards itself; read {HELPER} instead")
helper = (root / HELPER).read_text(encoding="utf-8")
for folder in ["run/media", "media", "run/mount"]:
    if not re.search(rf"mount -t tmpfs tmpfs /{folder}\b", helper):
        problems.append(f"{HELPER}: /{folder} is not hidden")
if problems:
    print("\n".join(problems))
    sys.exit(1)
print(f"the cards are hidden only by {HELPER}, which hides all three folders")
