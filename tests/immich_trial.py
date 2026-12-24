#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# What build-aux/proba-immich.py makes of the address typed in the trial of
# the upload to Immich, and how it counts files in Polish. No server is asked.
#
# Usage: immich_trial.py SOURCE_ROOT

import pathlib
import runpy
import subprocess
import sys

ADDRESSES = {
    "192.0.2.7:2283": "http://192.0.2.7:2283",
    "photos.example.org": "http://photos.example.org",
    "photos.example.org:2283/api/": "http://photos.example.org:2283",
    " http://192.0.2.7:2283/ ": "http://192.0.2.7:2283",
    "https://photos.example.org/api": "https://photos.example.org",
    "HTTPS://photos.example.org": "HTTPS://photos.example.org",
}
COUNTS = {
    0: "0 plików", 1: "1 plik", 2: "2 pliki", 4: "4 pliki", 5: "5 plików", 11: "11 plików",
    12: "12 plików", 14: "14 plików", 21: "21 plików", 22: "22 pliki", 25: "25 plików",
    112: "112 plików", 122: "122 pliki",
}


def main():
    script = pathlib.Path(sys.argv[1]) / "build-aux" / "proba-immich.py"
    problems = []
    for typed, expected in ADDRESSES.items():
        out = subprocess.run([sys.executable, "-I", script, "adres", typed],
                             stdin=subprocess.DEVNULL, capture_output=True, text=True)
        if out.stdout.rstrip("\n") != expected:
            problems.append(f"the address {typed!r} is {out.stdout!r}, not {expected!r}")
    counted = runpy.run_path(str(script)).get("counted")
    for number, expected in COUNTS.items():
        text = counted(number) if counted else None
        if text != expected:
            problems.append(f"{number} files are {text!r}, not {expected!r}")
    for problem in problems:
        print(problem)
    if problems:
        return 1
    print("the trial on Immich completes an address without http and counts files in Polish")
    return 0


if __name__ == "__main__":
    sys.exit(main())
