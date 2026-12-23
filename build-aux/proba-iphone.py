#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The checks of build-aux/proba-iphone.sh. It believes the app nothing it can
# check on its own: it lists DCIM of the phone before and after the trial,
# compares the copies with the files of the phone by SHA-256, and asks the
# Immich server of the trial for the sums of the copies. The phone is read
# where gvfs-fuse keeps its files; nothing is written there.
#
#   proba-iphone.py stan DCIM PLIK
#       the files and folders of DCIM, with sizes and times, into PLIK (JSON)
#   proba-iphone.py ocen PRACA DCIM WYNIK START SERWER
#       the table of the scenarios, WYNIK.md and WYNIK.tsv; PRACA has the
#       states before and after (przed.json, po.json), what the app printed
#       (program.log), what is left out (ukryj), what the script found of the
#       phone (telefon), and zamontowane when its files were mounted already
#   proba-iphone.py filtr LOG UKRYJ [SUROWY]
#       its input into LOG and on the screen, without the UDID, the serial
#       number and the name of the phone; the noise of GIO and Mesa only into
#       LOG. With SUROWY all of it goes only into LOG, and as it came into
#       SUROWY. It ends with its input or a line with the character EOT.
#
# The UDID, the serial number and the name of the phone, one in a line and in
# that order in the file UKRYJ, the name once it is known, are left out of
# what it writes: the numbers keep their last 4 characters, the name goes
# whole, but for "iPhone", which names nobody. So does the UDID of any other
# iPhone.
import datetime
import hashlib
import json
import os
import re
import signal
import stat
import sys
import time
import urllib.parse
import urllib.request

TITLES = {
    "1": "Telefon widoczny",
    "2": "Pliki telefonu montuje Harvest",
    "3": "Tylko DCIM",
    "4": "Import z weryfikacją",
    "5": "Live Photo",
    "6": "Bez plików .AAE",
    "7": "Bez bramki usuwania",
    "8": "Wysyłka do atrapy Immicha",
    "9": "Drugie uruchomienie: już zaimportowane",
    "10": "„Wysuń”",
    "11": "DCIM telefonu bez zmian",
    "12": "Obraz HEIC i PNG",
    "13": "Drugie uruchomienie: pliki bez daty",
}
ORDER = ["1", "2", "3", "4", "12", "5", "6", "7", "8", "9", "13", "10", "11"]
MANUAL = [
    "Flatpak, który masz zainstalowany: iPhone w oknie, Live Photo, import i „Wysuń”",
    "telefon zablokowany albo odłączony w trakcie importu, potem „Dokończ import”",
    "telefon, który nie ufa komputerowi: wpis w panelu bocznym i jego zdanie",
]


NOISE = re.compile(r"IsSupported\(\)|\bMESA\b|\bMesa\b|libEGL|peer-to-peer connection failed"
                   r"|accessibility bus")
UDID = re.compile(r"(?<![0-9A-Fa-f])[0-9A-Fa-f]{8}-?[0-9A-Fa-f]{12}([0-9A-Fa-f]{4})(?![0-9A-Fa-f])")


def hidden(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as file:
            return file.read().split("\n")
    except FileNotFoundError:
        return []


def masked(text, secrets):
    for secret in filter(None, secrets[:2]):
        text = re.sub(re.escape(secret), "***" + secret[-4:], text, flags=re.IGNORECASE)
    for name in filter(None, secrets[2:]):
        if name.lower() == "iphone":
            continue
        # As it is, and as Rust and the addresses of gvfs write it.
        for written in (name, name.replace("\u00a0", "\\u{a0}"), urllib.parse.quote(name)):
            text = text.replace(written, "<nazwa>")
    return UDID.sub(r"***\1", text)


def filtered(log, secrets, raw=None):
    # Ctrl+C is for the script, which still has something to say.
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    as_it_came = open(raw, "a", encoding="utf-8") if raw else None
    source = open(0, encoding="utf-8", errors="replace", newline="\n")
    with open(log, "a", encoding="utf-8") as file:
        for line in source:
            if line == "\x04\n":
                break
            out = masked(line, hidden(secrets))
            file.write(out)
            file.flush()
            if as_it_came:
                as_it_came.write(line)
            elif not NOISE.search(line):
                sys.stdout.write(out)
                sys.stdout.flush()


def walk(root):
    """Each folder and file under ROOT: its path from ROOT, its size and
    time."""
    found = {}

    def inside(folder, prefix):
        with os.scandir(folder) as entries:
            for entry in sorted(entries, key=lambda e: e.name):
                info = entry.stat(follow_symlinks=False)
                path = prefix + entry.name
                if stat.S_ISDIR(info.st_mode):
                    found[path + "/"] = [0, info.st_mtime_ns]
                    inside(entry.path, path + "/")
                else:
                    found[path] = [info.st_size, info.st_mtime_ns]

    inside(root, "")
    return found


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as file:
        while chunk := file.read(1 << 20):
            digest.update(chunk)
    return digest.hexdigest()


def phone_state(dcim, out):
    with open(out, "w") as file:
        json.dump(walk(dcim), file)


def counted(number, one, few, many):
    if number == 1:
        return f"1 {one}"
    if number % 10 in (2, 3, 4) and number % 100 not in (12, 13, 14):
        return f"{number} {few}"
    return f"{number} {many}"


class Trial:
    def __init__(self, work, dcim, server):
        self.work, self.dcim, self.server = work, dcim, server
        self.root = os.path.dirname(dcim.rstrip("/"))
        self.results, self.facts = {}, []
        self.secrets = hidden(os.path.join(work, "ukryj"))
        with open(os.path.join(work, "program.log"), errors="replace") as file:
            for line in file:
                parts = line.rstrip("\n").split("\t")
                if parts[0] == "harvest: trial: result" and len(parts) >= 4:
                    self.results[parts[1]] = (parts[2], parts[3])
                elif parts[0] == "harvest: trial: fact" and len(parts) >= 3:
                    self.facts.append(parts[1:])

    def facts_of(self, number, kind):
        return [f[2:] for f in self.facts if f[0] == number and f[1] == kind]

    def app(self, number):
        return self.results.get(number, ("NIE DZIAŁA", "program nie doszedł do tego scenariusza"))

    def seen(self):
        try:
            with open(os.path.join(self.work, "telefon")) as file:
                return ("DZIAŁA", file.read().strip())
        except FileNotFoundError:
            return ("NIE DZIAŁA", "skrypt nie znalazł telefonu")

    def mounted(self):
        """2: the app shows the files of the phone, which it mounted unless
        they were mounted before the trial."""
        state, why = self.app("2")
        if state == "DZIAŁA" and os.path.exists(os.path.join(self.work, "zamontowane")):
            return ("POMINIĘTY", "pliki telefonu były zamontowane przed próbą: program je "
                    "pokazuje, ale ich nie montował")
        return (state, why)

    def copies(self):
        """4: each file chosen has its copy, with the sum of the file."""
        if self.results.get("4", ("",))[0] == "NIE DZIAŁA":
            return self.results["4"]
        chosen = [f[0] for f in self.facts_of("4", "chosen")]
        copies = {f[0]: f[1] for f in self.facts_of("4", "copy") if len(f) >= 2}
        destination = (self.facts_of("4", "destination") or [[""]])[0][0]
        if not chosen:
            return ("NIE DZIAŁA", "program nie wybrał żadnego ujęcia")
        lacking = [c for c in chosen if c not in copies]
        if lacking:
            return ("NIE DZIAŁA", f"bez kopii: {', '.join(lacking[:5])}")
        different = []
        for source, target in copies.items():
            copy = os.path.join(destination, target)
            if not os.path.isfile(copy) or sha256(os.path.join(self.root, source)) != sha256(copy):
                different.append(source)
        if different:
            return ("NIE DZIAŁA", f"kopie inne niż pliki telefonu: {', '.join(different[:5])}")
        return ("DZIAŁA", f"{counted(len(copies), 'plik', 'pliki', 'plików')}, sumy SHA-256 "
                f"zgodne z plikami telefonu")

    def without_aae(self):
        """6: no .AAE file was chosen or copied, whatever the phone has."""
        before = self.state("przed.json")
        on_phone = sum(1 for path in before if path.lower().endswith(".aae"))
        copied = [f[1] for f in self.facts_of("4", "copy") if len(f) >= 2
                  and f[1].lower().endswith(".aae")]
        if copied:
            return ("NIE DZIAŁA", f"skopiowane: {', '.join(copied[:5])}")
        return ("DZIAŁA", f"żadnego, na telefonie w DCIM: {on_phone}")

    def on_the_server(self):
        """8: the app uploaded every file, and the server has each sum."""
        state, why = self.app("8")
        if state != "DZIAŁA":
            return (state, why)
        sums = [f[0] for f in self.facts_of("8", "sum") if f and f[0]]
        if not sums:
            return ("NIE DZIAŁA", "program nie podał sum")
        body = json.dumps({"assets": [{"id": str(i), "checksum": s}
                                      for i, s in enumerate(sums)]}).encode()
        request = urllib.request.Request(
            self.server.rstrip("/") + "/api/assets/bulk-upload-check", data=body,
            headers={"x-api-key": "good-key", "content-type": "application/json"})
        with urllib.request.urlopen(request, timeout=30) as answer:
            results = json.load(answer)["results"]
        missing = [r["id"] for r in results if r.get("action") != "reject"]
        if missing:
            return ("NIE DZIAŁA", f"serwer nie ma {len(missing)} z {len(sums)} plików")
        return ("DZIAŁA", f"{why}; serwer ma wszystkie {len(sums)}")

    def ejected(self):
        state, why = self.app("10")
        again = self.facts_of("10", "again")
        if state == "DZIAŁA" and again and again[0][0] != "true":
            return ("NIE DZIAŁA", "za drugim razem telefon się nie wysunął")
        return (state, why)

    def state(self, name):
        try:
            with open(os.path.join(self.work, name)) as file:
                return json.load(file)
        except FileNotFoundError:
            return {}

    def unchanged(self):
        """11: DCIM of the phone as it was: the same files, sizes and times."""
        before, after = self.state("przed.json"), self.state("po.json")
        if not before or not after:
            return ("NIE DZIAŁA", "brak stanu DCIM przed albo po próbie")
        changed = sorted(p for p in before.keys() | after.keys() if before.get(p) != after.get(p))
        files = sum(1 for path in before if not path.endswith("/"))
        if changed:
            return ("NIE DZIAŁA", f"zmienione: {', '.join(changed[:5])}")
        folders = len(before) - files
        return ("DZIAŁA", f"{counted(files, 'plik', 'pliki', 'plików')} i "
                f"{counted(folders, 'katalog', 'katalogi', 'katalogów')} bez zmian")

    def table(self):
        rows = {
            "1": self.seen(), "2": self.mounted(), "3": self.app("3"), "4": self.copies(),
            "5": self.app("5"), "6": self.without_aae(), "7": self.app("7"),
            "8": self.on_the_server(), "9": self.app("9"), "10": self.ejected(),
            "11": self.unchanged(), "12": self.app("12"), "13": self.app("13"),
        }
        return [(n, rows[n][0], masked(rows[n][1], self.secrets)) for n in ORDER]


def evaluate(work, dcim, out, started, server):
    rows = Trial(work, dcim, server).table()
    took = int(time.time() - float(started))
    with open(out + ".tsv", "w") as file:
        for row in rows:
            file.write("\t".join(row) + "\n")
    with open(out + ".md", "w") as file:
        file.write(f"# Próba iPhone'a, {datetime.datetime.now():%F %T}, {took} s\n\n")
        file.write("| # | Wynik | Scenariusz | Przyczyna |\n|---|---|---|---|\n")
        for number, state, why in rows:
            why = why.replace("|", "\\|")
            file.write(f"| {number} | {state} | {TITLES[number]} | {why} |\n")
        file.write("\nDo sprawdzenia ręcznie:\n\n" + "".join(f"- {m}\n" for m in MANUAL))
    print()
    print(f"{'#':>2}  {'Wynik':<11} {'Scenariusz':<40} Przyczyna")
    for number, state, why in rows:
        print(f"{number:>2}  {state:<11} {TITLES[number]:<40} {why}")
    print()
    print(f"Czas: {took} s.")
    print("Do sprawdzenia ręcznie:")
    for item in MANUAL:
        print(f"  - {item}")


def main():
    command, args = sys.argv[1], sys.argv[2:]
    if command == "stan":
        phone_state(*args)
    elif command == "ocen":
        evaluate(*args)
    elif command == "filtr":
        filtered(*args)
    else:
        sys.exit(f"nie znam polecenia {command}")


main()
