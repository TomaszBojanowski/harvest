#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The cleaning up after the trials on hardware (build-aux/proby.sh), run by the
# person who made them, never with sudo, and not while a harvest process
# runs.
#
# First every file of the copies the trials left, in PROBA
# (Harvest-proba-VERSION in the folder of pictures, as proby.sh makes it)
# and in the import folders of the trials of deletion
# (~/.cache/harvest/robocze/proba-usuwania.*/import), has to have a copy
# with the same SHA-256 somewhere in ZACHOWANE (Harvest-zachowane in the
# folder of pictures). A file without one is copied there, under the name
# of its folder and its path, never over another file (a name
# that is taken gets " (2)", " (3)"… before its extension), and everything
# is checked again; when anything still has no copy, the script stops and
# deletes nothing. The sources are read with O_NOATIME.
#
# Then it says what it will do, with the numbers of files, and waits for
# "tak": it uninstalls the release variant me.bojanowski.Harvest//test with
# its data, removes the remote harvest-proba and the folder PROBA. ZACHOWANE
# and the folders of robocze/ stay. Last it says what is left to do by
# hand: the photos, the albums "Harvest próba …" and the API key of the
# trials in Immich, and HARVEST-PROBA.TXT on the spare card, with the
# command for each card mounted in MEDIA (/run/media/$USER) that has it;
# it only looks the name up, and lists or reads nothing on a card.
#
# PROBA, ZACHOWANE and MEDIA can be set; the folders of robocze/ are under
# ${XDG_CACHE_HOME:-~/.cache}/harvest.
#
# Usage: build-aux/sprzatanie-po-probach.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
version=$(sed -n "s/^ *version: *'\([^']*\)'.*/\1/p" "$(dirname "$here")/meson.build" | head -n 1)
pictures=$(xdg-user-dir PICTURES 2> /dev/null || echo "$HOME")
proba=${PROBA:-$pictures/Harvest-proba-$version}
zachowane=${ZACHOWANE:-$pictures/Harvest-zachowane}
robocze=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/robocze
media=${MEDIA:-/run/media/$(id -un)}
app=me.bojanowski.Harvest//test
remote=harvest-proba

if [ "$(id -u)" = 0 ]; then
    echo "nie jako root: uruchom bez sudo" >&2
    exit 2
fi
if found=$(pgrep -a -x harvest); then
    echo "działa harvest, niczego nie ruszam:" >&2
    echo "$found" >&2
    exit 75
fi

script=$(mktemp)
trap 'rm -f "$script"' EXIT
cat > "$script" << 'PY'
import hashlib
import os
import stat
import sys

NO_ATIME = os.O_RDONLY | os.O_CLOEXEC | os.O_NOATIME
CHUNK = 4 * 1024 * 1024


def files(root):
    """(path relative to root, full path) of each file under root, listed
    without a change of the times of access."""
    found = []

    def inside(fd, prefix):
        with os.scandir(fd) as it:
            entries = sorted(it, key=lambda e: e.name)
        for entry in entries:
            info = entry.stat(follow_symlinks=False)
            path = prefix + entry.name
            if stat.S_ISDIR(info.st_mode):
                inner = os.open(entry.name, NO_ATIME | os.O_DIRECTORY, dir_fd=fd)
                try:
                    inside(inner, path + "/")
                finally:
                    os.close(inner)
            elif stat.S_ISREG(info.st_mode):
                found.append((path, os.path.join(root, path)))

    if not os.path.isdir(root):
        return found
    top = os.open(root, NO_ATIME | os.O_DIRECTORY)
    try:
        inside(top, "")
    finally:
        os.close(top)
    return found


def digest(path):
    fd = os.open(path, NO_ATIME)
    try:
        h = hashlib.sha256()
        while chunk := os.read(fd, CHUNK):
            h.update(chunk)
        return h.hexdigest()
    finally:
        os.close(fd)


def sources(proba, robocze):
    """(name of its folder, relative path, full path) of each file to keep."""
    found = [(os.path.basename(proba.rstrip("/")), rel, full) for rel, full in files(proba)]
    if os.path.isdir(robocze):
        for name in sorted(os.listdir(robocze)):
            if name.startswith("proba-usuwania.") and os.path.isdir(os.path.join(robocze, name, "import")):
                found += [(name, rel, full) for rel, full in files(os.path.join(robocze, name, "import"))]
    return found


def free_name(path):
    if not os.path.lexists(path):
        return path
    stem, ext = os.path.splitext(path)
    n = 2
    while os.path.lexists(f"{stem} ({n}){ext}"):
        n += 1
    return f"{stem} ({n}){ext}"


def copy(source, target):
    """source to target, which is not there yet; never over a file."""
    os.makedirs(os.path.dirname(target), exist_ok=True)
    fd = os.open(source, NO_ATIME)
    try:
        out = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_CLOEXEC, 0o644)
        try:
            while chunk := os.read(fd, CHUNK):
                os.write(out, chunk)
            os.fsync(out)
        finally:
            os.close(out)
        info = os.fstat(fd)
        os.utime(target, ns=(info.st_mtime_ns, info.st_mtime_ns))
    finally:
        os.close(fd)


def missing(keep, zachowane):
    kept = {digest(full) for _, full in files(zachowane)}
    return [(origin, rel, full, d) for origin, rel, full in keep if (d := digest(full)) not in kept]


command, proba, robocze, zachowane = sys.argv[1:]
keep = sources(proba, robocze)
if command == "count":
    print(len(files(proba)), len(keep), len(files(zachowane)))
    sys.exit(0)
size = sum(os.stat(full).st_size for _, _, full in keep)
print(f"plików do zachowania: {len(keep)}, {size / 1e6:.1f} MB "
      f"(z {proba} i {robocze}/proba-usuwania.*/import)")
lack = missing(keep, zachowane)
if not lack:
    print(f"każdy ma kopię o tej samej sumie SHA-256 w {zachowane}")
    sys.exit(0)
print(f"plików bez kopii w {zachowane}: {len(lack)}; kopiuję je tam")
for origin, rel, full, _ in lack:
    target = free_name(os.path.join(zachowane, origin, rel))
    try:
        copy(full, target)
    except OSError as e:
        print(f"  {origin}/{rel}: NIE DA SIĘ SKOPIOWAĆ: {e}", file=sys.stderr)
        continue
    print(f"  {origin}/{rel} -> {os.path.relpath(target, zachowane)}")
lack = missing(keep, zachowane)
if lack:
    print(f"PLIKÓW NADAL BEZ KOPII: {len(lack)}", file=sys.stderr)
    for origin, rel, _, d in lack:
        print(f"  {origin}/{rel} {d}", file=sys.stderr)
    sys.exit(1)
print(f"teraz każdy ma kopię o tej samej sumie SHA-256 w {zachowane}")
PY

echo "== kopie"
if ! python3 -I "$script" check "$proba" "$robocze" "$zachowane"; then
    echo "nie każdy plik ma kopię: niczego nie usuwam" >&2
    exit 1
fi

counts=$(python3 -I "$script" count "$proba" "$robocze" "$zachowane")
in_proba=${counts%% *} kept=${counts##* }
installed=no
flatpak --user info "$app" > /dev/null 2>&1 && installed=yes
has_remote=no
flatpak --user remotes --columns=name 2> /dev/null | grep -qx "$remote" && has_remote=yes

echo
echo "== do zrobienia"
if [ "$installed" = yes ]; then
    echo "- odinstalować $app razem z danymi (~/.var/app/me.bojanowski.Harvest)"
else
    echo "- $app nie jest zainstalowany: nic"
fi
if [ "$has_remote" = yes ]; then
    echo "- usunąć zdalne repozytorium $remote"
else
    echo "- zdalnego repozytorium $remote nie ma: nic"
fi
if [ -d "$proba" ]; then
    echo "- usunąć katalog $proba (plików: $in_proba)"
else
    echo "- katalogu $proba nie ma: nic"
fi
echo "Zostają: $zachowane (plików: $kept) i katalogi w $robocze."
printf 'Wpisz „tak”, żeby to zrobić: '
read -r answer || answer=
if [ "$answer" != tak ]; then
    echo "nic nie zrobione"
    exit 1
fi
if found=$(pgrep -a -x harvest); then
    echo "działa harvest, niczego nie ruszam: $found" >&2
    exit 75
fi

[ "$installed" = yes ] && flatpak --user uninstall -y --delete-data "$app"
[ "$has_remote" = yes ] && flatpak --user remote-delete "$remote"
[ -d "$proba" ] && rm -rf "$proba"
echo "zrobione"

echo
echo "== zostaje do zrobienia ręcznie"
echo '- Immich: zaznacz zdjęcia prób → Usuń, opróżnij kosz, usuń albumy „Harvest próba …”'
echo '  (lewy panel → Albumy) i klucz API prób (Ustawienia konta → Klucze API).'
marked=
if [ -d "$media" ]; then
    for card in "$media"/*/; do
        if [ -e "${card}HARVEST-PROBA.TXT" ]; then
            marked=yes
            printf -- '- usunąć znacznik prób z karty:\n    rm "%sHARVEST-PROBA.TXT"\n' "$card"
        fi
    done
fi
[ -n "$marked" ] || echo "- HARVEST-PROBA.TXT z zapasowej karty: włóż ją i usuń plik z jej głównego katalogu."
