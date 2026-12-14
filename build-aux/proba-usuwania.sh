#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A trial deletion by hand from a spare card with copies of photos: never
# from a card with the only originals. The author runs it; nothing else lets
# a debug build delete from a real card (src/deletion/guard.rs).
#
# The card needs a file HARVEST-PROBA.TXT at its root, put there by proby.sh, and
# its label typed at the start; no other card or disk may be mounted next to
# it. The development build opens on that mounted
# card with settings, a database, thumbnails and a destination of its own in
# ~/.cache/harvest/robocze/proba-usuwania.*, and on a session bus of its own
# with only the volume monitor of the system and the accessibility bus.
#
# Every file of the card is read before and after, without changing a time
# of access, and what the program wrote down as deleted is compared with
# what is gone: each of those files has its copy with the sum it had on the
# card, no other file is gone or changed, and no folder is. The result is in
# ~/.cache/harvest/raporty/proba-usuwania-*.txt. At the end it asks whether
# the working folder with the copies may go; with anything but "tak" it stays.
#
# Usage: build-aux/proba-usuwania.sh CARD
set -eu
cd "$(dirname "$0")/.."

card=${1:-}
card=${card%/}
if [ -z "$card" ] || ! [ -d "$card/DCIM" ] || ! findmnt -n --mountpoint "$card" > /dev/null; then
    echo "podaj zamontowaną kartę z katalogiem DCIM, na przykład /run/media/$(id -un)/PROBA" >&2
    exit 2
fi
if ! [ -f "$card/HARVEST-PROBA.TXT" ]; then
    echo "na karcie nie ma pliku HARVEST-PROBA.TXT: to nie jest karta do tej próby" >&2
    exit 2
fi
if pgrep -x harvest > /dev/null; then
    echo "Harvest już działa: zamknij go przed próbą" >&2
    exit 2
fi
others=$(findmnt -rn -o TARGET | grep -E "^(/run/media|/media)/" | grep -vxF "$card" || true)
if [ -n "$others" ]; then
    echo "wyjmij inne nośniki, żeby w oknie była tylko ta karta: $others" >&2
    exit 2
fi
label=$(basename "$card")
echo "karta: $card ($(findmnt -n -o FSTYPE,SIZE --mountpoint "$card" | tr -s ' '))"
echo "Pliki zaimportowane w tej próbie będzie można z niej usunąć, bezpowrotnie."
printf 'Na karcie mają być tylko kopie zdjęć. Wpisz etykietę karty (%s), żeby zacząć: ' "$label"
read -r typed || typed=
if [ "$typed" != "$label" ]; then
    echo "etykieta się nie zgadza, nic nie uruchamiam" >&2
    exit 2
fi

ninja -C build > /dev/null
base=${XDG_CACHE_HOME:-$HOME/.cache}/harvest
mkdir -p "$base/robocze" "$base/raporty"
work=$(mktemp -d -p "$base/robocze" proba-usuwania.XXXXXX)
report=$base/raporty/proba-usuwania-$(date +%Y%m%d-%H%M%S).txt
mkdir -p "$work/config/glib-2.0/settings" "$work/config/gtk-4.0" "$work/data" "$work/cache" \
    "$work/import" "$work/services"
used=$(df --output=used -B1 "$card" | tail -n 1 | tr -d ' ')
free=$(df --output=avail -B1 "$work" | tail -n 1 | tr -d ' ')
if [ "$free" -lt $((used + used / 100 + 200000000)) ]; then
    echo "za mało miejsca w $work: karta ma $used bajtów, wolne $free" >&2
    exit 2
fi
printf '[me/bojanowski/Harvest]\ndestination-folder=%s\n' "'$work/import'" \
    > "$work/config/glib-2.0/settings/keyfile"
# What the program looks through as the photos on disk.
printf 'XDG_PICTURES_DIR="%s"\n' "$work/import" > "$work/config/user-dirs.dirs"
font=$(gsettings get org.gnome.desktop.interface font-name 2> /dev/null | tr -d "'") || font=
printf '[Settings]\ngtk-font-name=%s\n' "${font:-Adwaita Sans 11}" \
    > "$work/config/gtk-4.0/settings.ini"
case $(gsettings get org.gnome.desktop.interface color-scheme 2> /dev/null) in
    *dark*) scheme=prefer-dark ;;
    *) scheme=prefer-light ;;
esac
cp /usr/share/dbus-1/services/org.gtk.vfs.UDisks2VolumeMonitor.service "$work/services/"
printf '%s\n' '<busconfig>' '  <type>session</type>' '  <listen>unix:tmpdir=/tmp</listen>' \
    "  <servicedir>$work/services</servicedir>" '  <auth>EXTERNAL</auth>' \
    '  <policy context="default">' '    <allow send_destination="*" eavesdrop="true"/>' \
    '    <allow eavesdrop="true"/>' '    <allow own="*"/>' '  </policy>' '</busconfig>' \
    > "$work/bus.conf"
cat > "$work/run.sh" << 'RUN'
#!/bin/sh
/usr/libexec/at-spi-bus-launcher --launch-immediately &
launcher=$!
sleep 0.5
/usr/libexec/at-spi2-registryd &
registry=$!
sleep 0.5
status=0
./src/harvest || status=$?
kill "$registry" "$launcher" 2> /dev/null
exit "$status"
RUN
chmod +x "$work/run.sh"

cat > "$work/porownanie.py" << 'PY'
import hashlib
import json
import os
import pathlib
import sqlite3
import stat
import sys

NO_ATIME = os.O_RDONLY | os.O_CLOEXEC | os.O_NOATIME
CHUNK = 4 * 1024 * 1024


def sum_of(fd):
    """The sum of the bytes on the medium, not of the page cache."""
    os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
    digest = hashlib.sha1()
    while chunk := os.read(fd, CHUNK):
        digest.update(chunk)
    return digest.hexdigest()


def listing(root):
    """Every entry under root, with the sum of a file."""
    found = {}

    def walk(folder, prefix):
        with os.scandir(folder) as it:
            entries = sorted(it, key=lambda e: e.name)
        for entry in entries:
            info = entry.stat(follow_symlinks=False)
            path = prefix + entry.name
            if stat.S_ISDIR(info.st_mode):
                found[path] = ["katalog", 0, 0, ""]
                inner = os.open(entry.name, NO_ATIME | os.O_DIRECTORY, dir_fd=folder)
                try:
                    walk(inner, path + "/")
                finally:
                    os.close(inner)
            else:
                fd = os.open(entry.name, NO_ATIME, dir_fd=folder)
                try:
                    found[path] = ["plik", info.st_size, info.st_mtime_ns, sum_of(fd)]
                finally:
                    os.close(fd)

    top = os.open(root, NO_ATIME | os.O_DIRECTORY)
    try:
        walk(top, "")
    finally:
        os.close(top)
    return found


def records(data):
    rows = []
    for database in pathlib.Path(data).glob("*/harvest.sqlite3"):
        connection = sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)
        rows += connection.execute(
            "SELECT f.source_path, i.destination || '/' || f.target_path, f.sha1, f.state"
            " FROM files f JOIN imports i ON i.id = f.import_id"
        ).fetchall()
        connection.close()
    return rows


def compare(root, before_file, data, report):
    with open(before_file, encoding="utf-8") as file:
        before = json.load(file)
    now = listing(root)
    rows = records(data)
    deleted = {r[0]: r for r in rows if r[3] == "deleted_from_card"}
    gone = before.keys() - now.keys()
    problems = []
    for path in sorted(gone - deleted.keys()):
        problems.append(f"zniknęło, a program tego nie zapisał: {path}")
    for path in sorted(deleted.keys() - gone):
        problems.append(f"zapisane jako usunięte, a jest na karcie: {path}")
    for path in sorted(now.keys() - before.keys()):
        problems.append(f"nowe na karcie: {path}")
    for path in sorted(now.keys() & before.keys()):
        if now[path] != before[path]:
            problems.append(f"zmienione na karcie: {path}")
    for path, (_, copy, sha1, _) in sorted(deleted.items()):
        was = before.get(path, ["", 0, 0, ""])[3]
        try:
            fd = os.open(copy, os.O_RDONLY)
            try:
                is_now = sum_of(fd)
            finally:
                os.close(fd)
        except OSError as e:
            problems.append(f"nie ma kopii {copy}: {e}")
            continue
        if not was == sha1 == is_now:
            problems.append(f"inna suma: {path} {was} {sha1} {is_now}")
    files = sum(1 for entry in now.values() if entry[0] == "plik")
    lines = [
        f"karta: {root}",
        f"przed: {sum(1 for e in before.values() if e[0] == 'plik')} plików, po: {files}",
        f"usunięte z karty: {len(deleted)}, każdy ma kopię z tą samą sumą"
        if not problems
        else f"usunięte z karty: {len(deleted)}",
        f"zaimportowane i pozostawione: {len([r for r in rows if r[3] != 'deleted_from_card'])}",
    ]
    lines += [f"BŁĄD: {p}" for p in problems] or ["wszystko się zgadza"]
    text = "\n".join(lines)
    print(text)
    with open(report, "w", encoding="utf-8") as file:
        file.write(text + "\n")
    return bool(problems)


if sys.argv[1] == "przed":
    with open(sys.argv[3], "w", encoding="utf-8") as file:
        json.dump(listing(sys.argv[2]), file)
else:
    sys.exit(compare(*sys.argv[2:6]))
PY

echo "czytam kartę przed próbą…"
python3 -I "$work/porownanie.py" przed "$card" "$work/before.json"
echo "kopie trafią do: $work/import"
echo "zaimportuj pliki, usuń je z karty przyciskiem i zamknij okno"
status=0
(
    cd build
    exec env HARVEST_DEBUG_REAL_CARD=1 ADW_DEBUG_COLOR_SCHEME="$scheme" ADW_DISABLE_PORTAL=1 \
        GDK_DEBUG=no-portals GSETTINGS_BACKEND=keyfile GSETTINGS_SCHEMA_DIR="$PWD/data" \
        HARVEST_LOCALEDIR="$PWD/po" XDG_CONFIG_HOME="$work/config" \
        XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache" \
        dbus-run-session --config-file="$work/bus.conf" -- "$work/run.sh"
) > "$work/harvest.log" 2>&1 || status=$?
[ "$status" -eq 0 ] || echo "program zakończył się kodem $status, dziennik: $work/harvest.log"
if ! [ -d "$card/DCIM" ]; then
    echo "Karty nie ma pod $card. Włóż ją i naciśnij Enter, żeby ją porównać."
    read -r _ || true
fi
sync
echo "czytam kartę po próbie…"
compared=0
python3 -I "$work/porownanie.py" po "$card" "$work/before.json" "$work/data" "$report" ||
    compared=$?
echo "raport: $report; kopie i baza: $work"
echo "W katalogu próby są kopie: $(find "$work/import" -type f 2> /dev/null | wc -l) plików, także tych usuniętych z karty."
printf 'Wpisz „tak”, żeby usunąć ten katalog (cokolwiek innego go zostawia): '
read -r answer || answer=
if [ "$answer" = tak ]; then
    rm -rf "$work"
    echo "usunięty"
else
    echo "zostaje: $work"
fi
[ "$compared" -eq 0 ] && [ "$status" -eq 0 ]
