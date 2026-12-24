#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# When tests/tour.sh forgives gdb an error: only when it lost the app as the
# app quit, after the tour. The logs in tests/fixtures/gdb/ are those of two
# real runs, one for each message gdb has for it. Each is let through, and
# with any one thing changed it is not.
#
# Usage: gdb_lost_threads.py SOURCE_ROOT

import pathlib
import re
import subprocess
import sys
import tempfile

# What the log becomes, and why the run then fails.
CHANGES = {
    "without the end of the tour": lambda log: log.replace("harvest: tour done\n", ""),
    "with a signal": lambda log: log + "Program received signal SIGSEGV, Segmentation fault.\n",
    "with another error of gdb": lambda log: re.sub(
        r"(?m)^Couldn't .*: No such process\.$", "Cannot insert breakpoint 1.", log),
    "with two errors of gdb": lambda log: log + "gdb:12: Error in sourced command file:\n",
    "with a crash": lambda log: log + "harvest: the app crashed\n",
}


def main():
    root = pathlib.Path(sys.argv[1])
    script = (root / "tests" / "tour.sh").read_text(encoding="utf-8")
    function = re.search(r"(?ms)^gdb_lost_threads\(\) \{\n.*?^\}\n", script)[0]
    logs = sorted((root / "tests" / "fixtures" / "gdb").glob("*.log"))
    problems = [] if len(logs) == 2 else [f"there are {len(logs)} logs, not two"]
    with tempfile.TemporaryDirectory() as folder:
        path = pathlib.Path(folder) / "log"

        def forgiven(text):
            path.write_text(text, encoding="utf-8")
            run = subprocess.run(["sh", "-c", function + 'gdb_lost_threads "$1"', "sh", path])
            return run.returncode == 0

        for log in logs:
            text = log.read_text(encoding="utf-8")
            if not forgiven(text):
                problems.append(f"{log.name}: the run fails, though only gdb lost the app")
            for what, change in CHANGES.items():
                changed = change(text)
                if changed == text:
                    problems.append(f"{log.name} {what} is the same log")
                elif forgiven(changed):
                    problems.append(f"{log.name} {what}: the run passes")
    for problem in problems:
        print(problem)
    if problems:
        return 1
    print("the tour forgives gdb only for losing the app as it quits, in both of its words")
    return 0


if __name__ == "__main__":
    sys.exit(main())
