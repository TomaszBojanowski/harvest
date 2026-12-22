#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# What build-aux/proba-iphone.py lets through on the screen and into the log
# of the trial on an iPhone: neither its UDID, nor its serial number, nor its
# name, however they are written; and the noise of GIO and Mesa only into the
# log. The phone is made up.
#
# Usage: phone_mask.py SOURCE_ROOT

import pathlib
import subprocess
import sys
import tempfile

UDID, SERIAL, NAME = "00008110-0011AA22BB33C44D", "000081100011AA22BB33C44D", "Telefon\u00a0Ani"
OTHER = "00008030-0099887766554433"
SAID = f"""activating (comm="gio mount afc://{UDID}:3/")
gphoto2://Apple_Inc._iPhone_{SERIAL}/ {UDID.lower()}
mount added: {NAME} and Telefon\\u{{a0}}Ani and Telefon%C2%A0Ani
another phone {OTHER}
invoking IsSupported() failed for {UDID}
MESA: error: of {NAME}
sum 0123456789abcdef0123456789abcdef01234567
"""
SEEN = """activating (comm="gio mount afc://***C44D:3/")
gphoto2://Apple_Inc._iPhone_***C44D/ ***C44D
mount added: <nazwa> and <nazwa> and <nazwa>
another phone ***4433
sum 0123456789abcdef0123456789abcdef01234567
"""


def main():
    script = pathlib.Path(sys.argv[1]) / "build-aux" / "proba-iphone.py"
    with tempfile.TemporaryDirectory() as folder:
        folder = pathlib.Path(folder)
        log, secrets, raw = folder / "log", folder / "ukryj", folder / "raw"
        secrets.write_text(f"{UDID}\n{SERIAL}\n{NAME}\n", encoding="utf-8")

        def run(*more):
            log.unlink(missing_ok=True)
            out = subprocess.run([sys.executable, "-I", script, "filtr", log, secrets, *more],
                                 input=SAID.encode(), capture_output=True, check=True)
            return out.stdout.decode(), log.read_text(encoding="utf-8")

        screen, logged = run()
        silent, logged_too = run(raw)
        kept = raw.read_text(encoding="utf-8")
    problems = []
    if screen != SEEN:
        problems.append(f"on the screen:\n{screen}")
    for text in (logged, logged_too):
        hidden = [s for s in (UDID, SERIAL, OTHER, NAME) if s.lower() in text.lower()]
        if hidden or "IsSupported" not in text or "MESA" not in text:
            problems.append(f"in the log, with {hidden}:\n{text}")
    if silent or kept != SAID:
        problems.append("what the app prints is not kept as it came, away from the screen")
    for problem in problems:
        print(problem)
    if problems:
        return 1
    print("the trial on an iPhone shows neither its numbers nor its name")
    return 0


if __name__ == "__main__":
    sys.exit(main())
