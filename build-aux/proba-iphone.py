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
#   proba-iphone.py ocen PRACA DCIM LOG WYNIK START SERWER
#       the table of the scenarios, WYNIK.md and WYNIK.tsv; PRACA has the
#       states before and after (przed.json, po.json) and what the script
#       found of the phone (telefon)
#   proba-iphone.py ukryj PLIK
#       PLIK without the UDID, the serial number and the name of the phone
#
# The UDID, the serial number and the name of the phone, in the variable
# PROBA_IPHONE_UKRYJ, one in a line and in that order, are left out of what
# it writes: the numbers keep their last 4 characters, the name goes whole.
import datetime
import hashlib
import json
import os
import stat
import sys
import time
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
    "10": "„Wysuń” odmontowuje afc",
    "11": "DCIM telefonu bez zmian",
}
ORDER = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11"]
MANUAL = [
    "Flatpak, który masz zainstalowany: iPhone w oknie, Live Photo, import i „Wysuń”",
    "telefon zablokowany albo odłączony w trakcie importu, potem „Dokończ import”",
    "telefon, który nie ufa komputerowi: wpis w panelu bocznym i jego zdanie",
]


def hidden():
    return [s for s in os.environ.get("PROBA_IPHONE_UKRYJ", "").splitlines() if s]


def masked(text):
    for number, secret in enumerate(hidden()):
        text = text.replace(secret, "***" + secret[-4:] if number < 2 else "<nazwa>")
    return text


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


def hide_in(path):
    with open(path, errors="replace") as file:
        text = file.read()
    with open(path, "w") as file:
        file.write(masked(text))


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
    def __init__(self, work, dcim, log, server):
        self.work, self.dcim, self.server = work, dcim, server
        self.root = os.path.dirname(dcim.rstrip("/"))
        self.results, self.facts = {}, []
        with open(log, errors="replace") as file:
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
            return ("NIE DZIAŁA", "za drugim razem afc zostało zamontowane")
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
            "1": self.seen(), "2": self.app("2"), "3": self.app("3"), "4": self.copies(),
            "5": self.app("5"), "6": self.without_aae(), "7": self.app("7"),
            "8": self.on_the_server(), "9": self.app("9"), "10": self.ejected(),
            "11": self.unchanged(),
        }
        return [(n, rows[n][0], masked(rows[n][1])) for n in ORDER]


def evaluate(work, dcim, log, out, started, server):
    rows = Trial(work, dcim, log, server).table()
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
    elif command == "ukryj":
        hide_in(*args)
    else:
        sys.exit(f"nie znam polecenia {command}")


main()
