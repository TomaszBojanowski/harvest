#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A trial rename by hand, in the development profile, on a copy: FOLDER (in
# ~/Obrazy, say) is copied into ~/.cache/harvest/robocze, read without
# changing a time of access, and the window opens on the Rename view of the
# copy. The program has a database and thumbnails of its own and its
# settings in memory, so nothing of the person running it changes; a debug
# build renames nowhere but in that copy (src/guard.rs).
#
# When the window closes, every file of the copy is compared with the one
# taken before by SHA-1, size and time of modification, whatever its name;
# FOLDER is listed again (names, sizes, times of modification and access)
# and compared with its listing before. The result is printed and saved in
# ~/.cache/harvest/raporty/proba-zmiany-nazw-*.txt. The copy is removed
# then, unless KEEP=1. FOLDER is only read, as a whole, before and after:
# no du, ls or find touch it.
#
# The program runs on a session bus of its own, with the accessibility bus
# on it and no volume monitor: no card takes part.
#
# Usage: build-aux/proba-zmiany-nazw.sh FOLDER
set -eu
cd "$(dirname "$0")/.."

folder=${1:-}
if [ -z "$folder" ] || ! [ -d "$folder" ]; then
    echo "użycie: build-aux/proba-zmiany-nazw.sh KATALOG" >&2
    exit 2
fi
folder=$(realpath "$folder")

ninja -C build > /dev/null
base=${XDG_CACHE_HOME:-$HOME/.cache}/harvest
mkdir -p "$base/robocze" "$base/raporty"
work=$(mktemp -d -p "$base/robocze" proba-zmiany-nazw.XXXXXX)
trap '[ "${KEEP:-}" = 1 ] || rm -rf "$work"' EXIT
trap 'exit 130' INT TERM HUP
report=$base/raporty/proba-zmiany-nazw-$(date +%Y%m%d-%H%M%S).txt
# The cache of the program is in the work folder: its guard lets it rename
# only there.
copy=$work/cache/harvest/$(basename "$folder")
mkdir -p "$work/config/gtk-4.0" "$work/data" "$copy"

font=$(gsettings get org.gnome.desktop.interface font-name 2> /dev/null | tr -d "'") || font=
printf '[Settings]\ngtk-font-name=%s\n' "${font:-Adwaita Sans 11}" \
    > "$work/config/gtk-4.0/settings.ini"
case $(gsettings get org.gnome.desktop.interface color-scheme 2> /dev/null) in
    *dark*) scheme=prefer-dark ;;
    *) scheme=prefer-light ;;
esac
printf '%s\n' '<busconfig>' '  <type>session</type>' '  <listen>unix:tmpdir=/tmp</listen>' \
    '  <auth>EXTERNAL</auth>' '  <policy context="default">' \
    '    <allow send_destination="*" eavesdrop="true"/>' '    <allow eavesdrop="true"/>' \
    '    <allow own="*"/>' '  </policy>' '</busconfig>' > "$work/bus.conf"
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

cat > "$work/proba.py" << 'PY'
import hashlib
import json
import os
import stat
import sys

NO_ATIME = os.O_RDONLY | os.O_CLOEXEC | os.O_NOATIME
CHUNK = 4 * 1024 * 1024


def walk(root, visit):
    """Every entry under root, read without changing a time of access."""
    def inside(folder, prefix):
        with os.scandir(folder) as it:
            entries = sorted(it, key=lambda e: e.name)
        for entry in entries:
            info = entry.stat(follow_symlinks=False)
            path = prefix + entry.name
            visit(folder, entry.name, path, info)
            if stat.S_ISDIR(info.st_mode):
                inner = os.open(entry.name, NO_ATIME | os.O_DIRECTORY, dir_fd=folder)
                try:
                    inside(inner, path + "/")
                finally:
                    os.close(inner)
    top = os.open(root, NO_ATIME | os.O_DIRECTORY)
    try:
        inside(top, "")
    finally:
        os.close(top)


def listing(root):
    found = {}
    def visit(folder, name, path, info):
        kind = "katalog" if stat.S_ISDIR(info.st_mode) else "plik"
        found[path] = [kind, info.st_size, info.st_mtime_ns, info.st_atime_ns]
    walk(root, visit)
    return found


def sums(root):
    """The files by their contents, size and time, whatever their names."""
    found = []
    def visit(folder, name, path, info):
        if not stat.S_ISREG(info.st_mode):
            return
        fd = os.open(name, NO_ATIME, dir_fd=folder)
        try:
            digest = hashlib.sha1()
            while chunk := os.read(fd, CHUNK):
                digest.update(chunk)
        finally:
            os.close(fd)
        found.append([digest.hexdigest(), info.st_size, info.st_mtime_ns, path])
    walk(root, visit)
    return found


def copy(source, target):
    """The files of source in target, read without a time of access, with
    their times of modification."""
    def visit(folder, name, path, info):
        to = os.path.join(target, path)
        if stat.S_ISDIR(info.st_mode):
            os.makedirs(to, exist_ok=True)
            return
        if not stat.S_ISREG(info.st_mode):
            return
        fd = os.open(name, NO_ATIME, dir_fd=folder)
        try:
            with open(to, "wb") as out:
                while chunk := os.read(fd, CHUNK):
                    out.write(chunk)
        finally:
            os.close(fd)
        os.utime(to, ns=(info.st_mtime_ns, info.st_mtime_ns))
    walk(source, visit)


command, *args = sys.argv[1:]
if command == "copy":
    source, target, state = args
    before = listing(source)
    needed = sum(size for kind, size, *_ in before.values() if kind == "plik")
    disk = os.statvfs(target)
    free = disk.f_bavail * disk.f_frsize
    if free < needed + 200_000_000:
        sys.exit(f"za mało miejsca w {target}: potrzeba {needed} bajtów, wolne {free}")
    json.dump({"listing": before}, open(state + ".source", "w"))
    copy(source, target)
    json.dump({"sums": sums(target)}, open(state + ".copy", "w"))
elif command == "compare":
    source, target, state, report = args
    lines = []
    before = json.load(open(state + ".source"))["listing"]
    now = listing(source)
    changed = [p for p in sorted(before.keys() | now.keys()) if before.get(p) != now.get(p)]
    if changed:
        lines.append(f"KATALOG ŹRÓDŁOWY ZMIENIONY ({len(changed)}):")
        lines += [f"  {p}: {before.get(p)} -> {now.get(p)}" for p in changed]
    else:
        lines.append(f"katalog źródłowy bez zmian: {len(now)} pozycji, także czasy dostępu")
    old = json.load(open(state + ".copy"))["sums"]
    new = sums(target)
    key = lambda files: sorted(tuple(f[:3]) for f in files)
    if key(old) == key(new):
        moved = len({f[3] for f in old} - {f[3] for f in new})
        lines.append(f"kopia: {len(new)} plików, sumy, rozmiary i czasy jak przedtem; "
                     f"{moved} ma inną nazwę albo katalog")
    else:
        lines.append("KOPIA: SUMY SIĘ RÓŻNIĄ")
        lost = [f for f in old if tuple(f[:3]) not in {tuple(g[:3]) for g in new}]
        extra = [f for f in new if tuple(f[:3]) not in {tuple(g[:3]) for g in old}]
        lines += [f"  brak: {f[3]} {f[0]}" for f in lost]
        lines += [f"  nowy: {f[3]} {f[0]}" for f in extra]
    print("\n".join(lines))
    with open(report, "w") as out:
        out.write("\n".join(lines) + "\n")
    sys.exit(0 if not changed and key(old) == key(new) else 1)
PY

echo "kopiowanie $folder do $copy…"
python3 -I "$work/proba.py" copy "$folder" "$copy" "$work/stan"
echo "okno otwiera się na kopii; po zamknięciu porównanie"
status=0
env -u DBUS_SESSION_BUS_ADDRESS \
    XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache" \
    GSETTINGS_BACKEND=memory GSETTINGS_SCHEMA_DIR="$PWD/build/data" \
    HARVEST_LOCALEDIR="$PWD/build/po" ADW_DEBUG_COLOR_SCHEME="$scheme" \
    HARVEST_DEBUG_RENAME="$copy" \
    dbus-run-session --config-file="$work/bus.conf" -- sh -c "cd '$PWD/build' && '$work/run.sh'" \
    > "$work/log" 2>&1 || status=$?
python3 -I "$work/proba.py" compare "$folder" "$copy" "$work/stan" "$report" || status=1
echo "raport: $report"
[ "$status" -eq 0 ] || cp "$work/log" "$report.log"
[ "${KEEP:-}" = 1 ] && echo "kopia zostaje: $copy"
exit "$status"
