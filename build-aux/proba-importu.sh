#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A trial import by hand, in the development profile, with nothing of the
# person running it involved: its settings, database, thumbnails and
# pictures folder stay as they are. The import goes to a temporary folder.
#
# Without arguments the window opens on a copy of the test card, with the
# cards in the computer out of sight. With CARD it opens on that mounted
# card as the system sees it, so that it can be pulled out and put back;
# of its shots only the first LIMIT_GB gigabytes are selected.
#
# When the window closes, the listing of the card (names, sizes, times of
# modification and access) is compared with the one taken before, each
# verified copy with its file on the card, by SHA-1 and time, and the
# temporary folder is removed. The result is also saved in
# ~/.cache/harvest/raporty/proba-importu-*.txt; after an error the database
# and the log of the program are kept next to it.
#
# The program runs on a session bus of its own, with only the volume
# monitor of the system and the accessibility bus on it.
#
# Usage: build-aux/proba-importu.sh [CARD [LIMIT_GB]]
set -eu
cd "$(dirname "$0")/.."

card=${1:-}
limit_gb=${2:-}
limit=
if [ -n "$card" ]; then
    if ! [ -d "$card/DCIM" ] || ! findmnt -n --mountpoint "$card" > /dev/null; then
        echo "$card nie jest zamontowaną kartą z katalogiem DCIM" >&2
        exit 2
    fi
fi
if [ -n "$limit_gb" ]; then
    case $limit_gb in
        *[!0-9.]* | .* | *.*.*)
            echo "limit w GB, na przykład 4 albo 0.5, a nie: $limit_gb" >&2
            exit 2
            ;;
    esac
    limit=$(awk -v gb="$limit_gb" 'BEGIN { printf "%.0f", gb * 1000000000 }')
fi

ninja -C build > /dev/null
base=${XDG_CACHE_HOME:-$HOME/.cache}/harvest
mkdir -p "$base/robocze" "$base/raporty"
work=$(mktemp -d -p "$base/robocze" proba-importu.XXXXXX)
trap 'rm -rf "$work"' EXIT
trap 'exit 130' INT TERM HUP
report=$base/raporty/proba-importu-$(date +%Y%m%d-%H%M%S).txt

mkdir -p "$work/config/glib-2.0/settings" "$work/config/gtk-4.0" \
    "$work/data" "$work/cache" "$work/import"
if [ -n "$card" ]; then
    source=$card
    used=$(df --output=used -B1 "$card" | tail -n 1 | tr -d ' ')
    wanted=${limit:-$used}
    [ "$wanted" -gt "$used" ] && wanted=$used
    # What the import asks for, and room for the sidecars and the database.
    needed=$((wanted + wanted / 100 + 200000000))
    free=$(df --output=avail -B1 "$work" | tail -n 1 | tr -d ' ')
    if [ "$free" -lt "$needed" ]; then
        echo "za mało miejsca w $work: potrzeba $needed bajtów, wolne $free" >&2
        exit 2
    fi
else
    source=$work/karta
    mkdir -p "$source/DCIM"
    cp -r tests/fixtures/karta/DCIM/100TEST "$source/DCIM/"
    chmod -R u+w "$source"
fi
printf '[me/bojanowski/Harvest]\ndestination-folder=%s\n' "'$work/import'" \
    > "$work/config/glib-2.0/settings/keyfile"
font=$(gsettings get org.gnome.desktop.interface font-name 2> /dev/null | tr -d "'") || font=
printf '[Settings]\ngtk-font-name=%s\n' "${font:-Adwaita Sans 11}" \
    > "$work/config/gtk-4.0/settings.ini"
case $(gsettings get org.gnome.desktop.interface color-scheme 2> /dev/null) in
    *dark*) scheme=prefer-dark ;;
    *) scheme=prefer-light ;;
esac
# A bus of its own: another Harvest may be running on the one of the session.
# With a real card the volume monitor of the system starts on it, and no
# other service of the session.
services=
if [ -n "$card" ]; then
    mkdir -p "$work/services"
    cp /usr/share/dbus-1/services/org.gtk.vfs.UDisks2VolumeMonitor.service "$work/services/"
    services="  <servicedir>$work/services</servicedir>"
fi
printf '%s\n' '<busconfig>' '  <type>session</type>' '  <listen>unix:tmpdir=/tmp</listen>' \
    "$services" '  <auth>EXTERNAL</auth>' '  <policy context="default">' \
    '    <allow send_destination="*" eavesdrop="true"/>' '    <allow eavesdrop="true"/>' \
    '    <allow own="*"/>' '  </policy>' '</busconfig>' > "$work/bus.conf"

# The program, with the accessibility bus and its registry, which this bus
# cannot start by itself.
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
import re
import sqlite3
import stat
import sys

NO_ATIME = os.O_RDONLY | os.O_CLOEXEC | os.O_NOATIME
CHUNK = 4 * 1024 * 1024


def listing(root):
    """Every entry under root, read without changing a time of access."""
    found = {}

    def walk(folder, prefix):
        with os.scandir(folder) as it:
            entries = sorted(it, key=lambda e: e.name)
        for entry in entries:
            info = entry.stat(follow_symlinks=False)
            is_dir = stat.S_ISDIR(info.st_mode)
            path = prefix + entry.name
            found[path] = [
                "katalog" if is_dir else "plik",
                0 if is_dir else info.st_size,
                info.st_mtime_ns,
                info.st_atime_ns,
            ]
            if is_dir:
                inner = os.open(entry.name, NO_ATIME | os.O_DIRECTORY, dir_fd=folder)
                try:
                    walk(inner, path + "/")
                finally:
                    os.close(inner)

    top = os.open(root, NO_ATIME | os.O_DIRECTORY)
    try:
        walk(top, "")
    finally:
        os.close(top)
    return found


def sha1_of(path):
    """The sum of the bytes on the medium, not of the page cache."""
    fd = os.open(path, NO_ATIME)
    try:
        os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
        digest = hashlib.sha1()
        while chunk := os.read(fd, CHUNK):
            digest.update(chunk)
        os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
        return digest.hexdigest()
    finally:
        os.close(fd)


def differences(before, now):
    lines = [f"  nowe: {p}" for p in sorted(now.keys() - before.keys())]
    lines += [f"  zniknęło: {p}" for p in sorted(before.keys() - now.keys())]
    fields = ("rodzaj", "rozmiar", "czas modyfikacji", "czas dostępu")
    for path in sorted(before.keys() & now.keys()):
        for field, old, new in zip(fields, before[path], now[path]):
            if old != new:
                lines.append(f"  {path}: {field} {old} -> {new}")
    return lines


def records(data):
    databases = list(pathlib.Path(data).glob("*/harvest.sqlite3"))
    if not databases:
        return []
    uri = databases[0].as_uri() + "?mode=ro"
    connection = sqlite3.connect(uri, uri=True)
    try:
        return connection.execute(
            "SELECT f.source_path, f.target_path, f.sha1, f.state, f.duplicate, f.error,"
            " i.destination FROM files f JOIN imports i ON i.id = f.import_id"
            " ORDER BY f.import_id, f.position"
        ).fetchall()
    finally:
        connection.close()


def compare(root, before_file, data, copies, log, report):
    out = []

    def say(line=""):
        print(line, flush=True)
        out.append(line)

    failed = False
    say("== wynik próby importu")
    with open(before_file, encoding="utf8") as f:
        before = json.load(f)
    if not os.path.isdir(root):
        say(f"karta: nie ma jej pod {root}, nie da się porównać")
        failed = True
        rows = []
    else:
        changes = differences(before, listing(root))
        if changes:
            failed = True
            say(f"karta: {len(changes)} RÓŻNIC względem listy sprzed importu")
            for line in changes[:20]:
                say(line)
        else:
            say(
                f"karta: {len(before)} pozycji przed i po, bez różnic "
                "(nazwy, rozmiary, czasy modyfikacji i dostępu)"
            )
        rows = records(data)

    done = [r for r in rows if r[3] == "verified"]
    states = {}
    for row in rows:
        states[row[3]] = states.get(row[3], 0) + 1
    unfinished = states.get("pending", 0) + states.get("copied", 0)
    errors = states.get("error", 0)
    duplicates = sum(1 for r in done if r[4])
    say(
        f"plan: {len(rows)} plików, zweryfikowane {len(done)} "
        f"(w tym już na dysku {duplicates}), niedokończone {unfinished}, błędy {errors}"
    )
    if not rows:
        say("nic nie zostało zaimportowane")
        failed = True
    if unfinished or errors:
        failed = True
        for row in [r for r in rows if r[3] != "verified"][:10]:
            say(f"  {row[0]}: {row[3]} {row[5] or ''}".rstrip())

    good = 0
    known = set()
    if os.path.isdir(root):
        print("porównuję kopie z kartą, trwa tyle, co odczyt tych plików…", flush=True)
        for source, target, sha1, _, _, _, destination in done:
            on_card = os.path.join(root, source)
            copy = os.path.join(destination, target)
            known.add(copy)
            problem = None
            try:
                if os.stat(copy).st_mtime_ns != os.stat(on_card).st_mtime_ns:
                    problem = "inny czas modyfikacji"
                elif not sha1_of(on_card) == sha1_of(copy) == sha1:
                    problem = "inna suma SHA-1"
            except OSError as e:
                problem = str(e)
            if problem:
                failed = True
                say(f"  {source}: {problem}")
            else:
                good += 1
        say(f"kopie: {good} z {len(done)} mają tę samą sumę SHA-1 i czas co plik na karcie")

    left = []
    for folder, _, names in os.walk(copies):
        for name in names:
            path = os.path.join(folder, name)
            if path in known or (name.lower().endswith(".xmp") and path[:-4] in known):
                continue
            left.append(os.path.relpath(path, copies))
    say(f"inne pliki w katalogu importu (.part i podobne): {len(left)}")
    for path in sorted(left)[:10]:
        say(f"  {path}")
    if left and os.path.isdir(root):
        failed = True

    # Of this program: the services on its bus write to the same log.
    warning = re.compile(r"^\(harvest:\d+\): \S*-?(WARNING|CRITICAL) \*\*: [0-9:.]+: (.*)")
    with open(log, encoding="utf8", errors="replace") as f:
        messages = [m.group(1) + ": " + m.group(2) for m in map(warning.search, f) if m]
    say(f"ostrzeżenia programu: {len(messages)}")
    for line in sorted(set(messages))[:5]:
        say(f"  {line[:160]}")

    say("WYNIK: " + ("BŁĄD" if failed else "POWODZENIE"))
    with open(report, "w", encoding="utf8") as f:
        f.write("\n".join(out) + "\n")
    print(f"zapisane w {report}")
    return 1 if failed else 0


if sys.argv[1] == "before":
    with open(sys.argv[3], "w", encoding="utf8") as f:
        json.dump(listing(sys.argv[2]), f)
else:
    sys.exit(compare(*sys.argv[2:]))
PY

python3 -I "$work/porownanie.py" before "$source" "$work/before.json"
if [ -n "$card" ]; then
    echo "karta: $card ($(findmnt -n -o FSTYPE,SIZE --mountpoint "$card" | tr -s ' '))"
    [ -n "$limit" ] && echo "zaznaczone będą pierwsze ujęcia do $limit_gb GB"
else
    echo "karta testowa: $source"
fi
echo "import trafi do: $work/import"
echo "po imporcie zamknij okno; kopie zostaną porównane z kartą"

status=0
(
    cd build
    set -- env ADW_DEBUG_COLOR_SCHEME="$scheme" ADW_DISABLE_PORTAL=1 GDK_DEBUG=no-portals \
        GSETTINGS_BACKEND=keyfile GSETTINGS_SCHEMA_DIR="$PWD/data" \
        HARVEST_LOCALEDIR="$PWD/po" HARVEST_DEBUG_IMPORT_LIMIT="$limit" GIO_USE_VFS=local \
        XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache"
    if [ -n "$card" ]; then
        exec "$@" dbus-run-session --config-file="$work/bus.conf" -- "$work/run.sh"
    fi
    exec "$@" HARVEST_DEBUG_FOLDERS="$source" \
        unshare --user --map-root-user --mount sh -c '
            uid=$1 gid=$2
            shift 2
            mount -t tmpfs tmpfs /run/media
            if [ -d /media ]; then mount -t tmpfs tmpfs /media; fi
            if [ -d /run/mount ]; then mount -t tmpfs tmpfs /run/mount; fi
            exec unshare --user --map-user="$uid" --map-group="$gid" "$@"' \
        sh "$(id -u)" "$(id -g)" dbus-run-session --config-file="$work/bus.conf" -- "$work/run.sh"
) > "$work/harvest.log" 2>&1 || status=$?
[ "$status" -eq 0 ] || echo "program zakończył się kodem $status"

if [ -n "$card" ] && ! [ -d "$card/DCIM" ]; then
    echo "Karty nie ma pod $card. Włóż ją i naciśnij Enter, żeby porównać kopie."
    read -r _ || true
fi
compared=0
python3 -I "$work/porownanie.py" after "$source" "$work/before.json" "$work/data" \
    "$work/import" "$work/harvest.log" "$report" || compared=$?
if [ "$compared" -ne 0 ] || [ "$status" -ne 0 ]; then
    # What is needed to tell what happened stays; the copies go.
    cp "$work/harvest.log" "${report%.txt}.log"
    echo "dziennik programu: ${report%.txt}.log"
    for database in "$work"/data/*/harvest.sqlite3; do
        [ -f "$database" ] || continue
        python3 -I -c 'import sqlite3, sys
sqlite3.connect(sys.argv[1]).backup(sqlite3.connect(sys.argv[2]))' \
            "$database" "${report%.txt}.sqlite3"
        echo "baza programu: ${report%.txt}.sqlite3"
    done
    exit 1
fi
