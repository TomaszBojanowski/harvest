#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A trial rename in the development profile, on a copy: FOLDER (in
# ~/Obrazy, say) is copied into ~/.cache/harvest/robocze, read without
# changing a time of access. The program has a database and thumbnails of
# its own and its settings in memory, so nothing of the person running it
# changes; a debug build renames nowhere but in that copy (src/guard.rs).
#
# By hand, the window opens on the Rename view of the copy, on a session
# bus of its own with the accessibility bus on it, and with the cards of
# the computer hidden as in the tour. When it closes, every file of the
# copy is compared
# with the one taken before by SHA-1, size and time of modification,
# whatever its name, and counted when its name or folder is another. A
# rename that was undone ends with no file of another name.
#
# With --auto nobody clicks: on an invisible X server, with a home and a
# session bus of their own and the cards of the computer hidden, the tour
# (src/ui/window/tour/renaming.rs) picks the preset "Date and Time",
# renames, undoes it with "Undo Last Rename" and renames again; during the
# first rename it is asked to open a photo of another folder, which must
# leave the folder of the rename shown. After each of the three the copy
# is read. The report says how many files have new names after each, that
# the undo gave back every name, that the contents
# never changed, that the files of a photo (its RAW file and sidecar) have
# the same new name, how photos of the same second were told apart, and
# that each comment of gThumb moved with its photo.
#
# FOLDER is listed again at the end (names, sizes, times of modification
# and access) and compared with its listing before. The result is printed
# and saved in ~/.cache/harvest/raporty/proba-zmiany-nazw-*.txt. The copy is
# removed then, unless KEEP=1. FOLDER is only read, as a whole, before and
# after: no du, ls or find touch it.
#
# Usage: build-aux/proba-zmiany-nazw.sh [--auto] FOLDER
set -eu
cd "$(dirname "$0")/.."

auto=
if [ "${1:-}" = --auto ]; then
    auto=1
    shift
fi
folder=${1:-}
if [ -z "$folder" ] || ! [ -d "$folder" ]; then
    echo "użycie: build-aux/proba-zmiany-nazw.sh [--auto] KATALOG" >&2
    exit 2
fi
folder=$(realpath "$folder")

ninja -C build > /dev/null
base=${XDG_CACHE_HOME:-$HOME/.cache}/harvest
mkdir -p "$base/robocze" "$base/raporty"
work=$(mktemp -d -p "$base/robocze" proba-zmiany-nazw.XXXXXX)
xvfb=
trap '[ -z "$xvfb" ] || kill "$xvfb" 2> /dev/null; [ "${KEEP:-}" = 1 ] || rm -rf "$work"' EXIT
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
import re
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


def many(n, one, few, other):
    """n with the Polish form of its noun."""
    if n == 1:
        return f"{n} {one}"
    if n % 10 in (2, 3, 4) and n % 100 not in (12, 13, 14):
        return f"{n} {few}"
    return f"{n} {other}"


def by_contents(files):
    """The paths of the files by their contents, sizes and times."""
    found = {}
    for digest, size, mtime, path in files:
        found.setdefault((digest, size, mtime), set()).add(path)
    return found


def same_contents(old, new):
    key = lambda files: sorted(tuple(f[:3]) for f in files)
    return key(old) == key(new)


def renamed(old, new):
    """How many files of old have another name or folder in new, file by
    file: two names that swapped places count as two."""
    before, after = by_contents(old), by_contents(new)
    return sum(len(paths - after.get(key, set())) for key, paths in before.items())


def new_paths(old, new):
    """Each path of old and the path its file has in new, when its contents
    are of one file only."""
    before, after = by_contents(old), by_contents(new)
    return {next(iter(paths)): next(iter(after[key]))
            for key, paths in before.items()
            if len(paths) == 1 and len(after.get(key, ())) == 1}


def stem(path):
    """The folder of a path and its name up to the first dot: the files of a
    photo have the same."""
    folder, name = os.path.split(path)
    return folder, name.split(".", 1)[0]


def source_lines(source, state):
    before = json.load(open(state + ".source"))["listing"]
    now = listing(source)
    changed = [p for p in sorted(before.keys() | now.keys()) if before.get(p) != now.get(p)]
    if not changed:
        return True, [f"katalog źródłowy bez zmian: {many(len(now), 'pozycja', 'pozycje', 'pozycji')}, "
                      "także czasy dostępu"]
    return False, [f"KATALOG ŹRÓDŁOWY ZMIENIONY ({len(changed)}):"] + [
        f"  {p}: {before.get(p)} -> {now.get(p)}" for p in changed]


def is_comment(path):
    """A comment of gThumb: .comments/NAME.xml of the file NAME."""
    folder, name = os.path.split(path)
    return os.path.basename(folder) == ".comments" and name.endswith(".xml")


def comments_line(first, files):
    """Whether each comment of gThumb of a photo is next to it in files:
    in .comments of the folder of the photo, under its name and .xml, with
    the contents it had; one of no photo stays where it was. Gives how many
    have a new name, how many there are and the problems."""
    before = {f[3]: tuple(f[:3]) for f in first}
    now = {f[3]: tuple(f[:3]) for f in files}
    moved = new_paths(first, files)
    renamed, problems = 0, []
    comments = sorted(p for p in before if is_comment(p))
    for comment in comments:
        folder = os.path.dirname(os.path.dirname(comment))
        photo = os.path.join(folder, os.path.basename(comment)[:-4])
        if photo not in before:
            if now.get(comment) != before[comment]:
                problems.append(f"{comment} (bez zdjęcia) nie stoi na miejscu")
            continue
        if photo not in moved:
            problems.append(f"{photo}: nie wiadomo, gdzie jest (ta sama zawartość w kilku plikach)")
            continue
        new = moved[photo]
        place = os.path.join(os.path.dirname(new), ".comments", os.path.basename(new) + ".xml")
        if now.get(place) != before[comment]:
            problems.append(f"{comment} nie stoi przy {new}")
        elif place != comment:
            renamed += 1
    return renamed, len(comments), problems


def kinds(paths):
    count = {}
    for path in paths:
        ext = os.path.splitext(path)[1].lower().lstrip(".") or "bez rozszerzenia"
        count[ext] = count.get(ext, 0) + 1
    return ", ".join(f"{ext} {n}" for ext, n in sorted(count.items()))


def auto(source, target, state, report):
    lines = [f"katalog: {source}"]
    ok = True
    first = json.load(open(state + ".copy"))["sums"]
    lines.append(f"kopia: {many(len(first), 'plik', 'pliki', 'plików')} ({kinds(f[3] for f in first)})")
    steps = []
    for n in (1, 2, 3):
        try:
            steps.append(json.load(open(f"{state}.{n}"))["sums"])
        except OSError:
            break
    titles = ["po pierwszej zmianie nazw", "po cofnięciu", "po drugiej zmianie nazw"]
    if len(steps) < 3:
        ok = False
        lines.append(f"PROGRAM NIE DOSZEDŁ DO KROKU {len(steps) + 1} ({titles[len(steps)]})")
    plain = [f for f in first if not is_comment(f[3])]
    for n, files in enumerate(steps):
        moved = new_paths(first, files)
        changed = sorted(p for p, q in moved.items() if p != q)
        if n == 1:
            count = renamed(first, files)
            good = count == 0
            text = ("wszystkie mają pierwotne nazwy i katalogi" if good
                    else f"{count} NADAL MA INNĄ NAZWĘ ALBO KATALOG")
        else:
            count = renamed(plain, [f for f in files if not is_comment(f[3])])
            good = count > 0
            text = (f"{count} z {len(plain)} plików ma nową nazwę "
                    f"({kinds(p for p in changed if not is_comment(p))})")
            kept = sorted({os.path.dirname(p) or "." for p in moved
                           if moved[p] == p and not is_comment(p)})
            if count < len(plain):
                text += f"; bez nowej nazwy {len(plain) - count}, w: {', '.join(kept)}"
        new, all_comments, problems = comments_line(first, files)
        if all_comments:
            text += (f"; komentarzy gThumb z nową nazwą {new} z {all_comments}, każdy przy "
                     "swoim zdjęciu: " + ("tak" if not problems else f"NIE ({len(problems)})"))
            good &= not problems
            text += "".join(f"\n  {p}" for p in problems[:10])
        if not same_contents(first, files):
            good = False
            text += "; SUMY, ROZMIARY ALBO CZASY SIĘ RÓŻNIĄ"
        ok &= good
        lines.append(f"{titles[n]}: {text}")
    if steps:
        contents = all(same_contents(first, files) for files in steps)
        lines.append("sumy, rozmiary i czasy zmiany wszystkich plików po każdym kroku jak przed: "
                     + ("tak" if contents else "NIE"))
    if len(steps) == 3:
        again = {f[3] for f in steps[2]} == {f[3] for f in steps[0]}
        ok &= again
        lines.append("druga zmiana nazw dała te same nazwy co pierwsza: " + ("tak" if again else "NIE"))
    if steps:
        moved = new_paths(first, steps[0])
        kits = {}
        for path in moved:
            if not is_comment(path):
                kits.setdefault(stem(path), []).append(path)
        sets = {k: v for k, v in kits.items() if len(v) > 1}
        apart = sorted(sorted(v) for v in sets.values() if len({stem(moved[p]) for p in v}) > 1)
        ok &= not apart
        if not sets:
            lines.append("zestawy plików jednego zdjęcia (JPG z RW2 albo .xmp): nie ma w tym katalogu")
        elif not apart:
            sample = sorted(sets.values())[0]
            lines.append(f"zestawy plików jednego zdjęcia (JPG z RW2 albo .xmp): {len(sets)}, "
                         f"każdy z jedną nową nazwą, np. "
                         + ", ".join(f"{p} -> {moved[p]}" for p in sorted(sample)))
        else:
            lines.append(f"ZESTAWY Z RÓŻNYMI NAZWAMI: {len(apart)}")
            lines += ["  " + ", ".join(f"{p} -> {moved[p]}" for p in kit) for kit in apart]
        # The new names of a second, told apart by a number at the end.
        seconds = {}
        for old_stem in kits:
            new_folder, new_stem = stem(moved[kits[old_stem][0]])
            if new_stem != old_stem[1]:
                base = re.sub(r"-[0-9]+$", "", new_stem)
                seconds.setdefault((new_folder, base), set()).add((new_stem, old_stem[1]))
        shared = sorted(sorted(v) for v in seconds.values() if len(v) > 1)
        if not shared:
            lines.append("zdjęcia z tej samej sekundy: nie ma w tym katalogu")
        else:
            lines.append(f"zdjęcia z tej samej sekundy (grup: {len(shared)}): rozstrzygnięte "
                         "numerem po nazwie, np.:")
            for group in shared[:5]:
                lines.append("  " + ", ".join(f"{old} -> {new}" for new, old in group))
    good, more = source_lines(source, state)
    ok &= good
    lines += more
    lines.append("wynik: " + ("udana" if ok else "NIEUDANA"))
    print("\n".join(lines))
    with open(report, "w") as out:
        out.write("\n".join(lines) + "\n")
    sys.exit(0 if ok else 1)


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
elif command == "state":
    target, state = args
    json.dump({"sums": sums(target)}, open(state, "w"))
elif command == "auto":
    auto(*args)
elif command == "compare":
    source, target, state, report = args
    unchanged, lines = source_lines(source, state)
    old = json.load(open(state + ".copy"))["sums"]
    new = sums(target)
    if same_contents(old, new):
        lines.append(f"kopia: {many(len(new), 'plik', 'pliki', 'plików')}, sumy, rozmiary i czasy jak przedtem; "
                     f"{renamed(old, new)} ma inną nazwę albo katalog")
    else:
        lines.append("KOPIA: SUMY SIĘ RÓŻNIĄ")
        lost = [f for f in old if tuple(f[:3]) not in {tuple(g[:3]) for g in new}]
        extra = [f for f in new if tuple(f[:3]) not in {tuple(g[:3]) for g in old}]
        lines += [f"  brak: {f[3]} {f[0]}" for f in lost]
        lines += [f"  nowy: {f[3]} {f[0]}" for f in extra]
    print("\n".join(lines))
    with open(report, "w") as out:
        out.write("\n".join(lines) + "\n")
    sys.exit(0 if unchanged and same_contents(old, new) else 1)
PY

echo "kopiowanie $folder do $copy…"
python3 -I "$work/proba.py" copy "$folder" "$copy" "$work/stan"
status=0
if [ -n "$auto" ]; then
    echo "program zmienia nazwy w kopii, cofa to i zmienia je znowu, bez okna na ekranie…"
    mkdir -p "$work/home/Pictures/other" "$work/runtime"
    # A photo of another folder, which the program is asked to open during
    # the first rename, as from Files.
    cp tests/fixtures/karta/DCIM/100TEST/P1000001.JPG "$work/home/Pictures/other/"
    chmod 700 "$work/runtime"
    Xvfb -displayfd 3 -screen 0 1920x1200x24 -nolisten tcp 3> "$work/display" 2> /dev/null &
    xvfb=$!
    while ! [ -s "$work/display" ]; do
        kill -0 "$xvfb" 2> /dev/null || { echo "Xvfb się nie uruchomił" >&2; exit 1; }
        sleep 0.1
    done
    # /run/media, /media and /run/mount are empty in a namespace of mounts
    # of its own, as in the tour: the program sees no card.
    # shellcheck disable=SC2016 # the variables of the inner shell
    env -u DBUS_SESSION_BUS_ADDRESS -u WAYLAND_DISPLAY \
        DISPLAY=":$(cat "$work/display")" GDK_BACKEND=x11 GTK_A11Y=none \
        ADW_DISABLE_PORTAL=1 GDK_DEBUG=no-portals HOME="$work/home" XDG_RUNTIME_DIR="$work/runtime" \
        XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache" \
        GSETTINGS_BACKEND=memory GSETTINGS_SCHEMA_DIR="$PWD/build/data" \
        HARVEST_LOCALEDIR="$PWD/build/po" HARVEST_DEBUG_RENAME="$copy" \
        HARVEST_DEBUG_TOUR=rename-trial HARVEST_TOUR_OPEN="$work/home/Pictures/other/P1000001.JPG" \
        timeout 3600 unshare --user --map-root-user --mount sh -c 'mount -t tmpfs tmpfs /run/media
            if [ -d /media ]; then mount -t tmpfs tmpfs /media; fi
            if [ -d /run/mount ]; then mount -t tmpfs tmpfs /run/mount; fi
            exec unshare --user --map-user="$1" --map-group="$2" dbus-run-session --config-file="$3" -- "$4"' \
        sh "$(id -u)" "$(id -g)" "$work/bus.conf" "$PWD/build/src/harvest" > "$work/log" 2>&1 &
    program=$!
    # After each step the program waits until the copy is read.
    for n in 1 2 3; do
        marker=$work/cache/rename-trial-$n
        while ! [ -e "$marker" ] && kill -0 "$program" 2> /dev/null; do
            sleep 0.2
        done
        [ -e "$marker" ] || break
        echo "krok $n: odczyt kopii"
        python3 -I "$work/proba.py" state "$copy" "$work/stan.$n"
        rm "$marker"
    done
    wait "$program" || status=$?
    grep -q "harvest: tour done" "$work/log" || status=1
    python3 -I "$work/proba.py" auto "$folder" "$copy" "$work/stan" "$report" || status=1
else
    echo "okno otwiera się na kopii; po zamknięciu porównanie"
    # The cards of the computer are hidden as in the automatic trial.
    # shellcheck disable=SC2016 # the variables of the inner shell
    env -u DBUS_SESSION_BUS_ADDRESS \
        XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache" \
        GSETTINGS_BACKEND=memory GSETTINGS_SCHEMA_DIR="$PWD/build/data" \
        HARVEST_LOCALEDIR="$PWD/build/po" ADW_DEBUG_COLOR_SCHEME="$scheme" \
        HARVEST_DEBUG_RENAME="$copy" \
        unshare --user --map-root-user --mount sh -c 'mount -t tmpfs tmpfs /run/media
            if [ -d /media ]; then mount -t tmpfs tmpfs /media; fi
            if [ -d /run/mount ]; then mount -t tmpfs tmpfs /run/mount; fi
            cd "$4" || exit 1
            exec unshare --user --map-user="$1" --map-group="$2" dbus-run-session --config-file="$3" -- "$5"' \
        sh "$(id -u)" "$(id -g)" "$work/bus.conf" "$PWD/build" "$work/run.sh" \
        > "$work/log" 2>&1 || status=$?
    python3 -I "$work/proba.py" compare "$folder" "$copy" "$work/stan" "$report" || status=1
fi
echo "raport: $report"
[ "$status" -eq 0 ] || cp "$work/log" "$report.log"
[ "${KEEP:-}" = 1 ] && echo "kopia zostaje: $copy"
exit "$status"
