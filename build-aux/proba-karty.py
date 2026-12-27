#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The checks of build-aux/proba-karty.sh, which runs this script in its
# namespace of mounts, where the card is read-only. It believes the app
# nothing it can check on its own: it counts the files of DCIM, reads the
# times of the camera with ExifTool, compares the copies with the files of
# the card by SHA-256 and reads the names on the disk.
#
#   proba-karty.py stan KARTA PLIK
#       the files and folders of the card, with sizes and times, and the
#       sums of a few of them, into PLIK (JSON)
#   proba-karty.py kopie KARTA KATALOG SHOTS
#       copies of a few files of the card in KATALOG, as if another program
#       had made them, with the list of the shots in KATALOG.json; the path
#       of the smallest video of H.265 in SHOTS/h265
#   proba-karty.py druga KARTA_TESTOWA KATALOG
#       the second card, in memory in KATALOG: three photos of the test card
#       with dates of their own
#   proba-karty.py czuwaj PRACA LOG MIEJSCE
#       while the app runs: a line for each scenario as it ends, and the
#       files of the destination with their sums each time the app asks
#       for a look (PRACA/shots/wait-NAME), into PRACA/migawki/NAME.json;
#       with the name zmien-kopie it changes the time of one copy after that,
#       with druga-karta it mounts the second card, of PRACA/druga-karta, in
#       MIEJSCE;
#       ends when PRACA/koniec is there or its parent is gone
#   proba-karty.py ocen PRACA KARTA ETYKIETA LOG WYNIK START
#       the table of the scenarios, WYNIK.md, WYNIK.tsv and the picture of
#       the windows to look at, WYNIK.png
import datetime
import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import time

CAMERA = "DC-S5M2"
SHIFT = 3600
# How many times the app starts with copies on the disk, as in proba-karty.sh.
STARTS = 5
PHOTO = {"jpg", "jpeg", "heic", "heif", "hif", "hsp", "avif", "png", "tif", "tiff", "webp"}
RAW = {"rw2", "raw", "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2",
       "orf", "raf", "pef", "srw", "rwl", "3fr", "iiq", "x3f", "erf", "kdc", "mrw"}
VIDEO = {"mp4", "mov", "m4v"}
TITLES = {
    "0": "Karta", "1": "Skan", "2": "Pierwsze otwarcie", "3": "Import z weryfikacją",
    "4": "Już zaimportowane", "5": "Korekta zegara DC-S5M2", "6": "Zmiana nazw i cofnięcie",
    "7": "Bramka usuwania", "8": "Miejsce niedostępne dla piaskownicy", "9": "Wygląd",
    "10": "Miniatury", "11": "Duży podgląd", "12": "Ukrywanie już zaimportowanych",
    "13": "Cofnięcie nazw w części", "14": "Rozpoznanie przy starcie",
    "15": "Podpowiedzi nazw i wzorców", "16": "Druga karta w trakcie importu",
    "U": "Usuwanie i wysuwanie odrzucone",
    "K": "Karta nietknięta",
}
ORDER = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14",
         "15", "16", "U", "K"]
# What the app writes to the log that is not its own: the X server, the
# graphics, the sound and the buses of the trial.
NOISE = re.compile(r"DRI3|radv|MESA|libEGL|accessibility bus|a11y|ALSOFT|PipeWire|"
                   r"dbus-daemon|^F: |Fontconfig|xkbcomp|keysym")
WARNING = re.compile(r"Gtk-CRITICAL|Gtk-WARNING|GLib-CRITICAL|GLib-WARNING|GLib-GObject-"
                     r"|GLib-GIO-CRITICAL|GLib-GIO-WARNING|Adwaita-CRITICAL|Adwaita-WARNING|"
                     r"harvest-CRITICAL|harvest-WARNING|panicked at| exceeds |"
                     r"without a current allocation|harvest: tour: FAILED")
# The windows to look at, in the order of the scenarios.
SHOTS = [
    ("lista", "2 · pierwsze otwarcie"), ("import", "3 · podsumowanie importu"),
    ("znowu", "4 · ponowny skan"), ("zegar", "5 · import samego filmu"),
    ("nazwy", "6 · tabela zmiany nazw"), ("niedostepne", "8 · miejsce niedostępne"),
    ("import-360", "9 · Import 360 px"), ("import-999", "9 · Import 999 px"),
    ("import-1000", "9 · Import 1000 px"), ("import-ciemny", "9 · Import, ciemny"),
    ("rename-ciemny", "9 · Zmień nazwy, ciemny"), ("log-ciemny", "9 · Dziennik, ciemny"),
    ("duzy", "11 · duży podgląd: zdjęcie"), ("duzy-film", "11 · duży podgląd: film"),
    ("ukryte", "12 · ukryte już zaimportowane"), ("cofniete", "13 · cofnięte w części"),
    ("nazwy-sesji", "15 · podpowiedzi nazw sesji"), ("zapisane", "15 · zapisane wzorce"),
]
MANUAL = [
    "wyjęcie karty w trakcie importu i „Dokończ import”",
    "druga prawdziwa karta, w drugim czytniku, w trakcie importu (kolejka)",
    "wysyłka do Immicha: build-aux/proba-immich.sh, na konto testowe",
    "usuwanie z karty, na zapasowej karcie; z „Usuwaj dopiero po wysłaniu do Immicha” raz "
    "z jednym zdjęciem w koszu Immicha: nic nie może zniknąć z karty",
    "ukrywanie na co dzień: czy liczba pod listą wystarcza, żeby o nim pamiętać",
]


def opened(path, flags=os.O_RDONLY, dir_fd=None):
    """A descriptor that leaves the time of access as it is, where it may."""
    try:
        return os.open(path, flags | os.O_NOATIME, dir_fd=dir_fd)
    except PermissionError:
        return os.open(path, flags, dir_fd=dir_fd)


def sha256(path):
    fd = opened(path)
    digest = hashlib.sha256()
    with os.fdopen(fd, "rb") as file:
        while chunk := file.read(1 << 20):
            digest.update(chunk)
    return digest.hexdigest()


def walk(root):
    """Each folder and file under ROOT: its path from ROOT, whether it is a
    folder, its size and time."""
    found = {}

    def inside(fd, prefix):
        with os.scandir(fd) as entries:
            for entry in sorted(entries, key=lambda e: e.name):
                info = entry.stat(follow_symlinks=False)
                path = prefix + entry.name
                if stat.S_ISDIR(info.st_mode):
                    found[path + "/"] = [0, info.st_mtime_ns]
                    inner = opened(entry.name, os.O_RDONLY | os.O_DIRECTORY, dir_fd=fd)
                    try:
                        inside(inner, path + "/")
                    finally:
                        os.close(inner)
                else:
                    found[path] = [info.st_size, info.st_mtime_ns]

    top = opened(root, os.O_RDONLY | os.O_DIRECTORY)
    try:
        inside(top, "")
    finally:
        os.close(top)
    return found


def extension(path):
    return path.rsplit(".", 1)[-1].lower() if "." in os.path.basename(path) else ""


def media(card):
    """The photos, RAW files and videos of DCIM, as a camera has them, and
    the pairs of a JPEG and a RAW file of the same name in a folder."""
    files = {}
    for path, (size, mtime) in walk(os.path.join(card, "DCIM")).items():
        name = os.path.basename(path)
        if path.endswith("/") or name.startswith(".") or "/." in path:
            continue
        kind = {**{e: "photo" for e in PHOTO}, **{e: "raw" for e in RAW},
                **{e: "video" for e in VIDEO}}.get(extension(path))
        if kind:
            files["DCIM/" + path] = (kind, size, mtime)
    jpegs, raws = {}, {}
    for path, (kind, _, _) in files.items():
        key = (os.path.dirname(path), os.path.splitext(os.path.basename(path))[0].lower())
        if kind == "raw":
            raws.setdefault(key, path)
        elif extension(path) in ("jpg", "jpeg"):
            jpegs[key] = path
    pairs = {jpegs[k]: raws[k] for k in jpegs if k in raws}
    return files, pairs


def card_state(card, out):
    """What `stan` writes: the card, and the sums of its smallest photo,
    RAW file and video, which no scenario needs to read."""
    listing = walk(card)
    files, _ = media(card)
    sums = {}
    for kind in ("photo", "raw", "video"):
        of_kind = sorted((size, path) for path, (k, size, _) in files.items() if k == kind)
        for _, path in of_kind[:1]:
            sums[path] = sha256(os.path.join(card, path))
    with open(out, "w") as file:
        json.dump({"listing": listing, "sums": sums}, file)


def copies_elsewhere(card, out, shots):
    """What `kopie` writes: copies in OUT, as if made by another program, of
    the two smallest photos alone, the smallest pair and the smallest video
    of up to 500 MB, each with a time of its own; in OUT.json which they
    are, and in SHOTS/h265 the smallest video of H.265, if there is one."""
    files, pairs = media(card)
    raws = set(pairs.values())
    by_size = sorted(files, key=lambda path: files[path][1])
    alone = [p for p in by_size if files[p][0] == "photo" and p not in pairs][:12]
    paired = [p for p in by_size if p in pairs][:3]
    videos = [p for p in by_size if files[p][0] == "video"]
    small = [p for p in videos if files[p][1] <= 500_000_000][:3]
    times = exif_times(card, alone + paired + small + [pairs[p] for p in paired])
    timed = [p for p in alone + paired + small if times.get(p, (None, ""))[0]]
    chosen = [p for p in timed if p in alone][:2]
    pair = next((p for p in timed if p in paired), None)
    if pair:
        chosen += [pair, pairs[pair]]
    chosen += [p for p in timed if p in small][:1]
    os.makedirs(out)
    for path in chosen:
        target = os.path.join(out, path.replace("/", "_"))
        with os.fdopen(opened(os.path.join(card, path)), "rb") as source:
            with open(target, "wb") as copy:
                shutil.copyfileobj(source, copy, 1 << 20)
        os.utime(target, ns=(files[path][2], files[path][2]))
    with open(out + ".json", "w") as file:
        json.dump([p for p in chosen if p not in raws], file)
    h265 = next((p for p in videos if is_h265(os.path.join(card, p))), None)
    if h265:
        with open(os.path.join(shots, "h265"), "w") as file:
            file.write(h265)


def is_h265(path):
    out = subprocess.run(["exiftool", "-s3", "-CompressorID", path],
                         capture_output=True, text=True, check=False)
    return out.stdout.strip() in ("hvc1", "hev1")


def second_card(test_card, card):
    """What `druga` makes."""
    os.makedirs(card)
    subprocess.run(["mount", "-t", "ramfs", "-o", "nosuid,nodev", "HARVEST2", card], check=True)
    folder = os.path.join(card, "DCIM", "100HARV")
    os.makedirs(folder)
    for n in (1, 2, 3):
        shutil.copy(os.path.join(test_card, "DCIM", "100TEST", "P1000001.JPG"),
                    os.path.join(folder, f"H000000{n}.JPG"))
        subprocess.run(["exiftool", "-q", "-overwrite_original", f"-AllDates=2020:02:0{n} 10:00:00",
                        os.path.join(folder, f"H000000{n}.JPG")], check=True)


def change_a_copy(destination, files):
    """The time of one photo of FILES moved by a minute, as an edit would:
    which one, and the files that go with it by their names."""
    photos = sorted(path for path in files if extension(path) in PHOTO)
    if not photos:
        return None
    path = os.path.join(destination, photos[0])
    info = os.stat(path)
    os.utime(path, ns=(info.st_atime_ns, info.st_mtime_ns + 60_000_000_000))
    stem = os.path.splitext(photos[0])[0].lower()
    return sorted(p for p in files if os.path.splitext(p)[0].lower() == stem)


def snapshot(destination):
    """The files of the destination with their sizes, times and sums."""
    found = {}
    if os.path.isdir(destination):
        for path, (size, mtime) in walk(destination).items():
            if not path.endswith("/"):
                found[path] = [size, mtime, sha256(os.path.join(destination, path))]
    return found


def watch(work, log, place):
    parent = os.getppid()
    shots = os.path.join(work, "shots")
    os.makedirs(os.path.join(work, "migawki"), exist_ok=True)
    started = {}
    read = 0
    while True:
        for name in sorted(os.listdir(shots)):
            if not name.startswith("wait-"):
                continue
            marker = os.path.join(shots, name)
            with open(marker) as file:
                destination = file.read().strip()
            taken = {"destination": destination, "files": snapshot(destination)}
            if name == "wait-zmien-kopie":
                taken["changed"] = change_a_copy(destination, taken["files"])
            if name == "wait-druga-karta":
                os.makedirs(place)
                subprocess.run(["mount", "--bind", os.path.join(work, "druga-karta"), place],
                               check=True)
            with open(os.path.join(work, "migawki", name[5:] + ".json"), "w") as file:
                json.dump(taken, file)
            os.remove(marker)
        if os.path.exists(log):
            with open(log, errors="replace") as file:
                file.seek(read)
                lines = file.readlines()
                if lines and not lines[-1].endswith("\n"):
                    lines.pop()
                read += sum(len(line.encode(errors="replace")) for line in lines)
            for line in lines:
                parts = line.rstrip("\n").split("\t")
                if line.startswith("harvest: trial: begin\t"):
                    started[parts[1]] = time.monotonic()
                elif line.startswith("harvest: trial: result\t"):
                    took = time.monotonic() - started.get(parts[1], time.monotonic())
                    print(f"  {parts[1]:>2}  {TITLES.get(parts[1], ''):<38}"
                          f" {took:5.0f} s   program: {parts[2]}", flush=True)
        if os.path.exists(os.path.join(work, "koniec")) or os.getppid() != parent:
            return
        time.sleep(0.2)


def exif_times(card, paths):
    """The time the camera wrote in each file, as a local time, and its
    model: DateTimeOriginal of a photo, CreateDate of a video in UTC."""
    if not paths:
        return {}
    out = subprocess.run(
        ["exiftool", "-j", "-api", "QuickTimeUTC=1", "-d", "%Y-%m-%d %H:%M:%S",
         "-DateTimeOriginal", "-CreateDate", "-Model", *[os.path.join(card, p) for p in paths]],
        capture_output=True, text=True, check=False)
    found = {}
    for item in json.loads(out.stdout or "[]"):
        path = os.path.relpath(item["SourceFile"], card)
        when = item.get("CreateDate") if extension(path) in VIDEO else item.get("DateTimeOriginal")
        when = when or item.get("DateTimeOriginal") or item.get("CreateDate")
        found[path] = (str(when)[:19] if when else None, str(item.get("Model", "")))
    return found


def shifted(when, model):
    """The time by the clock as corrected in the trial."""
    if not when:
        return None
    if model != CAMERA:
        return when
    moment = datetime.datetime.strptime(when, "%Y-%m-%d %H:%M:%S")
    return (moment + datetime.timedelta(seconds=SHIFT)).strftime("%Y-%m-%d %H:%M:%S")


def named_days(day):
    """The name of the trial with DAY, as the Log writes a day in Polish and
    in English."""
    polish = ["stycznia", "lutego", "marca", "kwietnia", "maja", "czerwca", "lipca", "sierpnia",
              "września", "października", "listopada", "grudnia"]
    english = ["January", "February", "March", "April", "May", "June", "July", "August",
               "September", "October", "November", "December"]
    year, month, number = (int(part) for part in day.split("-"))
    return [f"Próba {number} {polish[month - 1]} {year}",
            f"Próba {english[month - 1]} {number}, {year}"]


def parse_size(text):
    """The sizes in a text of GLib, in bytes: “63,9 GB · wolne: 42,1 GB”."""
    units = {"kb": 1e3, "mb": 1e6, "gb": 1e9, "tb": 1e12, "pb": 1e15}
    sizes = []
    for number, unit in re.findall(r"(\d+(?:[.,]\d+)?)\s*(bajt\w*|bytes?|[kKMGTP]B)", text):
        value = float(number.replace(",", "."))
        sizes.append(value * units.get(unit.lower(), 1))
    return sizes


def close_to(shown, real):
    """A size as GLib rounds it, to a tenth of its unit, is that of REAL."""
    for unit in (1e15, 1e12, 1e9, 1e6, 1e3, 1):
        if real >= unit or unit == 1:
            return abs(shown - real) <= 0.051 * unit + 1
    return False


def counted(number, one, few, many):
    """NUMBER with the form of the words Polish has for it: 1 plik, 2 pliki,
    5 plików, 12 plików, 22 pliki."""
    if number == 1:
        form = one
    elif number % 10 in (2, 3, 4) and number % 100 not in (12, 13, 14):
        form = few
    else:
        form = many
    return f"{number} {form}"


def files_counted(number):
    return counted(number, "plik", "pliki", "plików")


def media_counted(photos, videos, pairs):
    return ", ".join([counted(photos, "zdjęcie", "zdjęcia", "zdjęć"),
                      counted(videos, "film", "filmy", "filmów"),
                      counted(pairs, "para RAW+JPG", "pary RAW+JPG", "par RAW+JPG")])


class Trial:
    def __init__(self, work, card, label, log):
        self.work, self.card, self.label = work, card, label
        self.lines = open(log, errors="replace").read().splitlines()
        self.facts, self.results, self.warnings, self.noise = {}, {}, {}, 0
        scenario = "0"
        for line in self.lines:
            parts = line.split("\t")
            if line.startswith("harvest: trial: begin\t"):
                scenario = parts[1]
            elif line.startswith("harvest: trial: fact\t"):
                self.facts.setdefault(parts[1], []).append(parts[2:])
            elif line.startswith("harvest: trial: result\t"):
                # A scenario of several starts works when each of them does.
                if self.results.get(parts[1], ("",))[0] != "NIE DZIAŁA":
                    self.results[parts[1]] = (parts[2], parts[3] if len(parts) > 3 else "")
            elif NOISE.search(line):
                self.noise += 1
            elif WARNING.search(line):
                self.warnings.setdefault(scenario, []).append(line.strip())
        self.files, self.pairs = media(card)
        self.snaps = {}
        for name in os.listdir(os.path.join(work, "migawki")):
            with open(os.path.join(work, "migawki", name)) as file:
                self.snaps[name[:-5]] = json.load(file)
        self.card_sums = {}

    def fact(self, scenario, kind):
        return [f[1:] for f in self.facts.get(scenario, []) if f and f[0] == kind]

    def card_sum(self, path):
        if path not in self.card_sums:
            self.card_sums[path] = sha256(os.path.join(self.card, path))
        return self.card_sums[path]

    def sources_of(self, snap):
        """The file of the card each file of a snapshot is a copy of, by its
        sum, among the files of the same size."""
        sizes = {}
        for path, (_, size, _) in self.files.items():
            sizes.setdefault(size, []).append(path)
        found = {}
        for copy, (size, _, digest) in snap["files"].items():
            for path in sizes.get(size, []):
                if self.card_sum(path) == digest:
                    found[copy] = path
                    break
        return found

    # The checks of each scenario: a list of what is wrong, and what was
    # seen, for the table.

    def check_0(self):
        wrong, seen = [], []
        df = subprocess.run(["df", "-B1", "--output=size,avail", self.card],
                            capture_output=True, text=True, check=True).stdout.split()
        size, free = int(df[-2]), int(df[-1])
        for title, subtitle in self.fact("0", "card")[:1]:
            if title != self.label:
                wrong.append(f"w panelu „{title}”, a karta to {self.label}")
            sizes = parse_size(subtitle)
            if len(sizes) < 2 or not close_to(sizes[0], size) or not close_to(sizes[1], free):
                wrong.append(f"panel: „{subtitle}”, df: {size} B, wolne {free} B")
            seen.append(f"df: {size / 1e9:.1f} GB, wolne {free / 1e9:.1f} GB")
        return wrong, seen

    def check_1(self):
        wrong, seen = [], []
        photos = sum(1 for p, (k, _, _) in self.files.items()
                     if k in ("photo", "raw") and p not in self.pairs.values())
        videos = sum(1 for k, _, _ in self.files.values() if k == "video")
        pairs = len(self.pairs)
        for told in self.fact("1", "counts")[:1]:
            app = tuple(int(n) for n in told[:3])
            if app != (photos, videos, pairs):
                wrong.append(f"program: {media_counted(*app)}; "
                             f"w DCIM: {media_counted(photos, videos, pairs)}")
        seen.append(f"w DCIM: {media_counted(photos, videos, pairs)}")
        samples = self.fact("1", "sample")
        exif = exif_times(self.card, [s[0] for s in samples])
        for path, camera, _, model in samples:
            when, exif_model = exif.get(path, (None, ""))
            if when != camera[:19]:
                wrong.append(f"{path}: program {camera[:19]}, ExifTool {when}")
            if model and exif_model and model != exif_model:
                wrong.append(f"{path}: model {model}, ExifTool {exif_model}")
        seen.append(counted(len(samples), "próbka z czasem zgodnym", "próbki z czasem zgodnym",
                            "próbek z czasem zgodnym") + " z ExifTool")
        return wrong, seen

    def shots_on_card(self):
        return len(self.files) - len(self.pairs)

    def check_2(self):
        wrong = []
        for selected, total in self.fact("2", "selected")[:1]:
            if int(total) != self.shots_on_card() or selected != total:
                wrong.append(f"zaznaczone ujęcia: {selected} z {total}, a na karcie jest ich "
                             f"{self.shots_on_card()}")
        return wrong, []

    def check_copies(self, scenario, snap_name, wanted):
        """The copies told in SCENARIO are in the snapshot, byte for byte,
        with the times of their files and where the pattern puts them."""
        wrong, seen = [], []
        snap = self.snaps.get(snap_name)
        if not snap:
            return [f"nie ma migawki {snap_name}"], seen
        copies = self.fact(scenario, "copy")
        told = {source for source, _ in copies}
        if wanted is not None and told != wanted:
            wrong.append(f"skopiowane {sorted(told)}, a powinny {sorted(wanted)}")
        mains = {raw: jpeg for jpeg, raw in self.pairs.items()}
        exif = exif_times(self.card, sorted({mains.get(s, s) for s in told}))
        for source, target in copies:
            got = snap["files"].get(target)
            if not got:
                wrong.append(f"{target}: nie ma kopii na dysku")
                continue
            size, mtime, digest = got
            if digest != self.card_sum(source):
                wrong.append(f"{target}: inna suma niż {source}")
            card_mtime = self.files.get(source, (None, 0, 0))[2]
            if abs(mtime - card_mtime) >= 1_000_000_000:
                wrong.append(f"{target}: czas pliku {mtime} zamiast {card_mtime}")
            when, model = exif.get(mains.get(source, source), (None, ""))
            when = shifted(when, model)
            if when:
                day = when[:10]
                path = f"{day[:4]}/{day}/{os.path.basename(source)}"
                if target != path:
                    wrong.append(f"{target}: według wzorca {path}")
        seen.append(counted(len(copies), "kopia", "kopie", "kopii")
                    + " bajt w bajt, z czasem pliku i według wzorca")
        return wrong, seen

    def check_3(self):
        chosen = {c[0] for c in self.fact("3", "chosen")}
        wanted = chosen | {self.pairs[c] for c in chosen if c in self.pairs}
        wrong, seen = self.check_copies("3", "po-imporcie", wanted)
        snap = self.snaps.get("po-imporcie", {"files": {}})
        if len(snap["files"]) != len(wanted):
            wrong.append(f"w miejscu docelowym: {files_counted(len(snap['files']))}, "
                         f"a do skopiowania: {files_counted(len(wanted))}")
        for (headline,) in self.fact("3", "headline")[:1]:
            numbers = [int(n) for n in re.findall(r"\d+", headline)]
            if len(wanted) not in numbers:
                wrong.append(f"podsumowanie „{headline}”, a do skopiowania: "
                             f"{files_counted(len(wanted))}")
        # What DCIM has is imported too: the app may not leave a kind out.
        raws = set(self.pairs.values())
        kinds = [
            ("zdjęcie", [p for p, (k, _, _) in self.files.items()
                         if k in ("photo", "raw") and p not in raws and p not in self.pairs]),
            ("para RAW+JPG", list(self.pairs)),
            ("film", [p for p, (k, _, _) in self.files.items() if k == "video"]),
        ]
        for kind, on_card in kinds:
            if on_card and not chosen & set(on_card):
                wrong.append(f"{kind}: w DCIM jest ({len(on_card)}), a import nie ma żadnego pliku")
        seen.append("sprawdzone: " + ", ".join(k for k, on_card in kinds if chosen & set(on_card)))
        return wrong, seen

    def copied(self):
        """The files of the card with a copy in the destination at the end of
        the first start."""
        final = next((self.snaps[n] for n in ("po-czesciowym", "po-cofnieciu", "po-filmie")
                      if n in self.snaps), None)
        return None if final is None else set(self.sources_of(final).values())

    def is_copied(self, path, copied):
        """The shot of PATH, with its RAW file, is among COPIED."""
        return path in copied and self.pairs.get(path, path) in copied

    def check_4(self):
        wrong, seen = [], []
        copied = self.copied()
        if copied is None:
            return ["nie ma migawki miejsca docelowego"], seen
        shots = self.fact("4", "shot")
        if not shots:
            return ["program nie podał ujęć"], seen
        marked = 0
        for path, mark, selected in shots:
            imported = self.is_copied(path, copied)
            marked += imported
            if (mark == "oznaczone") != imported:
                wrong.append(f"{path}: {mark}, a kopie na dysku: {imported}")
            if (selected == "zaznaczone") == imported:
                wrong.append(f"{path}: {mark} i {selected}")
        seen.append(counted(marked, "ujęcie z kopią oznaczone i odznaczone",
                            "ujęcia z kopiami oznaczone i odznaczone",
                            "ujęć z kopiami oznaczonych i odznaczonych"))
        seen.append(counted(len(shots) - marked, "nowe zaznaczone", "nowe zaznaczone",
                            "nowych zaznaczonych"))
        return wrong, seen

    def check_5(self):
        wrong, seen = [], []
        samples = self.fact("5", "sample")
        exif = exif_times(self.card, [s[0] for s in samples])
        for path, camera, shown in samples:
            when, model = exif.get(path, (None, ""))
            if when != camera[:19] or shifted(when, model) != shown[:19]:
                wrong.append(f"{path}: aparat {when}, program {camera[:19]} → {shown[:19]}")
        names = {"photo": "zdjęcia", "raw": "RAW", "video": "filmy"}
        kinds = sorted({names.get(self.files.get(s[0], ("",))[0], "?") for s in samples})
        seen.append(counted(len(samples), "próbka przesunięta", "próbki przesunięte",
                            "próbek przesuniętych")
                    + f" o +01:00:00 według ExifTool ({', '.join(kinds)})")
        if self.fact("5", "copy"):
            more, also = self.check_copies("5", "po-filmie", None)
            wrong += more
            seen += also
        return wrong, seen

    def check_6(self):
        wrong, seen = [], []
        before, after, undone = (self.snaps.get(n) for n in
                                 ("przed-zmiana", "po-zmianie", "po-cofnieciu"))
        if not (before and after and undone):
            return ["nie ma migawek zmiany nazw"], seen
        rows = self.fact("6", "row")
        sources = self.sources_of(before)
        mains = {raw: jpeg for jpeg, raw in self.pairs.items()}
        exif = exif_times(self.card, sorted({mains.get(s, s) for s in sources.values()}))
        expected = {}
        order = []
        for old, new, kind, _ in rows:
            folder = os.path.dirname(old)
            stem = os.path.splitext(new)[0]
            for path in before["files"]:
                same = (os.path.dirname(path) == folder and
                        os.path.splitext(os.path.basename(path))[0].lower()
                        == os.path.splitext(os.path.basename(old))[0].lower())
                if path == old:
                    expected[path] = os.path.join(folder, new)
                elif same:
                    # The extension as the pattern gives that of the row.
                    ext = os.path.splitext(path)[1]
                    if os.path.splitext(new)[1].islower():
                        ext = ext.lower()
                    expected[path] = os.path.join(folder, stem + ext)
            source = sources.get(old)
            when, model = exif.get(mains.get(source, source), (None, "")) if source else (None, "")
            stamp = shifted(when, model)
            if stamp:
                stamp = stamp.replace(" ", "_").replace(":", "")
                if not new.startswith(stamp):
                    wrong.append(f"{old}: nowa nazwa {new}, a czas po korekcie {stamp}")
            order.append((new, "F" if kind == "film" else "Z"))
        for path, (_, _, digest) in before["files"].items():
            target = expected.get(path, path)
            if after["files"].get(target, [0, 0, None])[2] != digest:
                wrong.append(f"{path}: po zmianie nie ma {target}")
        if len(after["files"]) != len(before["files"]):
            wrong.append(f"przed zmianą: {files_counted(len(before['files']))}, "
                         f"po zmianie: {files_counted(len(after['files']))}")
        restored = {p: f[2] for p, f in undone["files"].items()}
        if restored != {p: f[2] for p, f in before["files"].items()}:
            wrong.append("cofnięcie nie przywraca dokładnie starych nazw")
        order = "".join(kind for _, kind in sorted(order))
        seen.append(f"{files_counted(len(expected))} na dysku jak w tabeli, kolejność {order} "
                    "(Z zdjęcie, F film), cofnięcie przywraca nazwy")
        return wrong, seen

    def check_10(self):
        wrong = []
        marker = os.path.join(self.work, "shots", "h265")
        if not os.path.exists(marker):
            return wrong, ["na karcie nie ma filmu H.265"]
        with open(marker) as file:
            wanted = file.read().strip()
        if [f[0] for f in self.fact("10", "h265")] != [wanted]:
            wrong.append(f"film H.265 {wanted}: bez miniatury")
        return wrong, []

    def check_12(self):
        wrong, seen = [], []
        copied = self.copied()
        shown, back = self.fact("12", "shown"), self.fact("12", "back")
        if copied is None or not back:
            return ["nie ma czego porównać"], seen
        mains = set(self.files) - set(self.pairs.values())
        imported = {p for p in mains if self.is_copied(p, copied)}
        visible = {path for path, _, _ in shown}
        for path in sorted(visible & imported):
            wrong.append(f"{path}: widoczne, a ma kopię na dysku")
        for path in sorted(mains - imported - visible):
            wrong.append(f"{path}: ukryte, a nie ma kopii na dysku")
        for path, _, selected in shown:
            if selected != "zaznaczone":
                wrong.append(f"{path}: nowe i {selected}")
        for note, where in self.fact("12", "note")[:1]:
            if where == "linia" and str(len(imported)) not in re.findall(r"\d+", note):
                wrong.append(f"„{note}”, a ukrytych powinno być {len(imported)}")
        if {path for path, _, _ in back} != mains:
            wrong.append(f"po wyłączeniu widać {len(back)} z {len(mains)} ujęć")
        for path, _, selected in back:
            if (selected == "zaznaczone") == (path in imported):
                wrong.append(f"{path}: po wyłączeniu {selected}")
        seen.append(counted(len(visible), "widoczne ujęcie nie ma", "widoczne ujęcia nie mają",
                            "widocznych ujęć nie ma") + " kopii na dysku, każde ukryte ma")
        return wrong, seen

    def check_13(self):
        wrong, seen = [], []
        before, renamed, after = (self.snaps.get(n) for n in
                                  ("przed-zmiana", "zmien-kopie", "po-czesciowym"))
        if not (before and renamed and after) or not renamed.get("changed"):
            return ["nie ma migawek cofnięcia w części"], seen
        stay = renamed["changed"]
        told = sorted(title for title, _ in self.fact("13", "left"))
        if told != sorted(os.path.basename(path) for path in stay):
            wrong.append(f"szczegóły: {told}, a zostały {stay}")
        # A copy is told by its sum: two of one sum may take each other's place.
        sums = {path: digest for path, (_, _, digest) in renamed["files"].items()}
        old = {path: digest for path, (_, _, digest) in before["files"].items()}
        now = {path: digest for path, (_, _, digest) in after["files"].items()}
        for path in stay:
            if now.pop(path, None) != sums[path]:
                wrong.append(f"{path}: nie ma go pod nową nazwą")
        rest = {path: digest for path, digest in now.items() if old.get(path) == digest}
        if len(rest) != len(now) or len(now) + len(stay) != len(old):
            wrong.append(f"stare nazwy ma {files_counted(len(rest))} z "
                         f"{len(old) - len(stay)}")
        seen.append(f"skrypt zmienił {os.path.basename(stay[0])}; z nową nazwą "
                    f"{files_counted(len(stay))}, ze starą {files_counted(len(rest))}")
        return wrong, seen

    def check_14(self):
        wrong, seen = [], []
        with open(os.path.join(self.work, "kopie.json")) as file:
            chosen = json.load(file)
        if not chosen:
            return [], ["na karcie nie ma ujęć z datą do skopiowania"]
        # Shots of the same bytes are known by the same copy.
        sums = {(self.files[p][1], self.card_sum(p)) for p in chosen}
        sizes = {size for size, _ in sums}
        runs, current = [], []
        for fact in self.facts.get("14", []):
            if fact[0] == "run":
                current = []
                runs.append(current)
            else:
                current.append(fact[1:])
        if len(runs) != STARTS:
            wrong.append(f"uruchomień: {len(runs)} z {STARTS}")
        for number, shots in enumerate(runs, 1):
            if len(shots) != self.shots_on_card():
                wrong.append(f"start {number}: {len(shots)} ujęć")
            for path, mark, selected in shots:
                size = self.files[path][1]
                known = path in chosen or (path not in self.pairs and size in sizes
                                           and (size, self.card_sum(path)) in sums)
                if (mark == "oznaczone") != known or (selected == "zaznaczone") == known:
                    wrong.append(f"start {number}, {path}: {mark} i {selected}, "
                                 f"a kopia na dysku: {known}")
        seen.append(f"{counted(len(chosen), 'ujęcie skopiowane', 'ujęcia skopiowane', 'ujęć skopiowanych')}"
                    f" poza Harvestem; {counted(len(runs), 'start', 'starty', 'startów')} pod rząd, "
                    "w dwóch koniec skanu i przeglądania dysku spotykają się na pewno")
        return wrong, seen

    def check_15(self):
        wrong, seen = [], []
        given = [g[0] for g in self.fact("15", "given")]
        offered, taken = self.fact("15", "offered"), self.fact("15", "taken")
        if not given or not offered or not taken:
            return ["program nie podał nazw"], seen
        exif = exif_times(self.card, [o[0] for o in offered])
        days = []
        for path, name in taken:
            when = shifted(*exif.get(path, (None, "")))
            # Without a time of the camera the time of the file counts.
            when = when or datetime.datetime.fromtimestamp(
                self.files[path][2] / 1e9).strftime("%Y-%m-%d")
            day = when[:10]
            days.append(day)
            if name not in named_days(day):
                wrong.append(f"sesja {path} z {day} dostała nazwę „{name}”")
            buttons = next((o[1:] for o in offered if o[0] == path), [])
            mine = [b for b in buttons if b.startswith("Próba")]
            if len(mine) != 1 or mine[0] not in named_days(day):
                wrong.append(f"dla sesji z {day} przyciski {buttons}")
        seen.append(f"nazwy z pierwszego importu: {', '.join(sorted(set(given)))}; "
                    f"propozycje z dniem sesji według ExifTool: {', '.join(days)}")
        # The buttons are under their title, each line from its edge; those of
        # the saved patterns are more than fit on one.
        rows = {r[0]: [tuple(map(float, at.split())) for at in r[1:]]
                for r in self.fact("15", "lines")}
        for name, least in (("Ostatnie", 1), ("Zapisane", 2)):
            title, *lines = rows.get(name) or [None]
            if len(lines) < least:
                wrong.append(f"„{name}:”: wierszy przycisków {len(lines)}, a powinno być co "
                             f"najmniej {least}")
            elif any(abs(left - title[0]) >= 1 or top < title[1] for left, top in lines):
                wrong.append(f"„{name}:”: podpis {title}, a wiersze przycisków {lines}")
        seen.append("„Ostatnie:” i „Zapisane:” nad przyciskami, każdy wiersz od tej samej krawędzi")
        return wrong, seen

    def check_8(self):
        wrong = []
        for (body,) in self.fact("8", "alert")[:1]:
            if "/no-access/" not in body:
                wrong.append(f"komunikat bez katalogu: „{body}”")
        return wrong, []

    def check_16(self):
        wrong, seen = self.check_copies("16", "po-drugiej", None)
        sums = {got[2] for got in self.snaps.get("po-drugiej", {"files": {}})["files"].values()}
        second = os.path.join(self.work, "druga-karta")
        photos = [path for path in walk(second) if not path.endswith("/")]
        lost = [path for path in photos if sha256(os.path.join(second, path)) not in sums]
        if lost or not photos:
            wrong.append(f"z drugiej karty nieskopiowane: {', '.join(lost) or 'wszystko'}")
        seen.append(f"z drugiej karty {files_counted(len(photos))}")
        return wrong, seen

    def check_K(self):
        wrong, seen = [], []
        with open(os.path.join(self.work, "przed.json")) as file:
            before = json.load(file)
        with open(os.path.join(self.work, "po.json")) as file:
            after = json.load(file)
        if before["listing"] != after["listing"]:
            old, new = before["listing"], after["listing"]
            changed = sorted(p for p in set(old) | set(new) if old.get(p) != new.get(p))
            wrong.append(f"zmienione: {', '.join(changed[:5])} ({len(changed)})")
        if before["sums"] != after["sums"]:
            wrong.append("inne sumy próbek")
        files = sum(1 for p in before["listing"] if not p.endswith("/"))
        folders = len(before["listing"]) - files
        seen.append(f"{files_counted(files)} i "
                    f"{counted(folders, 'katalog', 'katalogi', 'katalogów')} bez zmian; "
                    + counted(len(before["sums"]), "próbka", "próbki", "próbek")
                    + " z tą samą sumą SHA-256")
        return wrong, seen

    def table(self):
        rows = []
        for scenario in ORDER:
            check = getattr(self, f"check_{scenario}", None)
            state, why = self.results.get(scenario, (None, ""))
            if scenario == "K":
                state, why = "DZIAŁA", ""
            elif state is None:
                if scenario == "U" and not any(r == "U" for r in self.results):
                    continue
                last = next((l for l in reversed(self.lines) if l.strip()), "")
                rows.append((scenario, "NIE DZIAŁA",
                             f"program nie doszedł do scenariusza; ostatnia linia: {last}"))
                continue
            wrong, seen = [], []
            if check and state != "POMINIĘTY":
                try:
                    wrong, seen = check()
                except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
                    wrong = [f"sprawdzenie skryptu: {error!r}"]
            warnings = self.warnings.get(scenario, [])
            if warnings:
                wrong.append(f"ostrzeżenia w logu ({len(warnings)}): „{warnings[0]}”")
            if wrong and state != "NIE DZIAŁA":
                state, why = "NIE DZIAŁA", "; ".join(wrong)
            elif wrong:
                why = why + "; " + "; ".join(wrong)
            elif seen:
                why = "; ".join(s for s in [why, *seen] if s)
            rows.append((scenario, state, why))
        return rows


def montage(shots, out):
    pairs = []
    for name, caption in SHOTS:
        path = os.path.join(shots, name + ".png")
        if os.path.getsize(path) if os.path.exists(path) else 0:
            pairs += ["-label", caption, path]
    if not pairs:
        return False
    subprocess.run(["magick", "montage", "-font", "Adwaita-Sans", "-pointsize", "22",
                    *pairs, "-tile", "4x", "-geometry", "640x480>+10+10",
                    "-background", "#8a8a8a", "-fill", "white", out], check=True)
    return True


def evaluate(work, card, label, log, out, started):
    trial = Trial(work, card, label, log)
    rows = trial.table()
    took = int(time.time() - float(started))
    noise = ("Szum środowiska w logu, odfiltrowany: "
             + counted(trial.noise, "linia", "linie", "linii") + ".")
    with open(out + ".tsv", "w") as file:
        for row in rows:
            file.write("\t".join(row) + "\n")
    with open(out + ".md", "w") as file:
        file.write(f"# Próba karty {label}, {datetime.datetime.now():%F %T}, {took} s\n\n")
        file.write("| # | Wynik | Scenariusz | Przyczyna |\n|---|---|---|---|\n")
        for scenario, state, why in rows:
            why = why.replace("|", "\\|")
            file.write(f"| {scenario} | {state} | {TITLES[scenario]} | {why} |\n")
        file.write(f"\n{noise}\n")
        file.write("\nDo sprawdzenia ręcznie:\n\n" + "".join(f"- {m}\n" for m in MANUAL))
    print()
    print(f"{'#':>2}  {'Wynik':<11} {'Scenariusz':<36} Przyczyna")
    for scenario, state, why in rows:
        print(f"{scenario:>2}  {state:<11} {TITLES[scenario]:<36} {why}")
    print()
    print(f"Czas: {took} s. {noise}")
    print("Do sprawdzenia ręcznie:")
    for item in MANUAL:
        print(f"  - {item}")
    montage(os.path.join(work, "shots"), out + ".png")


def main():
    command, args = sys.argv[1], sys.argv[2:]
    if command == "stan":
        card_state(*args)
    elif command == "kopie":
        copies_elsewhere(*args)
    elif command == "druga":
        second_card(*args)
    elif command == "czuwaj":
        watch(*args)
    elif command == "ocen":
        evaluate(*args)
    else:
        sys.exit(f"nie znam polecenia {command}")


main()
