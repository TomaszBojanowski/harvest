#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The files of an iPhone are read through the file system, never through GIO
# (D101): gvfs turns a path of gvfs-fuse given to gio::File back into its
# address and asks its daemon, which the sandbox of the Flatpak may not, so
# that the phone would not even be found. gio::File is made of a path only
# for the folders on the disk of the files below, and of an address only to
# mount a phone.
#
# Usage: phone_paths.py SOURCE_ROOT

import pathlib
import re
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from rust_code import program  # noqa: E402

# By file, what it makes a gio::File of, and how many times.
KNOWN = {
    # Folders chosen, dropped or shown in the file manager.
    "src/ui/window/sidebar.rs": {"for_path": 2},
    "src/ui/window/journal.rs": {"for_path": 1},
    # The address of the phone, to mount it.
    "src/ui/window/phones.rs": {"for_uri": 1},
}
MADE = re.compile(r"\bFile::(for_path|for_uri|for_parse_name|for_commandline_arg)\b")


def main():
    root = pathlib.Path(sys.argv[1])
    _, codes, _ = program(root)
    problems = []
    for path, code in codes.items():
        name = path.relative_to(root).as_posix()
        # The tour looks at the window of a debug build.
        if name.startswith("src/ui/window/tour"):
            continue
        left = dict(KNOWN.get(name, {}))
        for match in MADE.finditer(code):
            left[match[1]] = left.get(match[1], 0) - 1
            if left[match[1]] < 0:
                line = code.count("\n", 0, match.start()) + 1
                problems.append(f"{name}:{line}: gio::File::{match[1]}: read it with std::fs")
    for problem in problems:
        print(problem)
    if problems:
        return 1
    print("no file of a source is read through GIO")
    return 0


if __name__ == "__main__":
    sys.exit(main())
