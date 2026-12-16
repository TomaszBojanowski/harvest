#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The trial of a release on a real card. The author runs it, with the card
# of a camera in the reader; nothing else may. It asks nothing on the way.
#
# It finds the card: the one mount in /run/media/$USER with a folder DCIM.
# With none or several it stops. In a namespace of mounts of its own that
# card alone is there, mounted read-only (the kernel refuses any write),
# the other cards and disks of the computer are hidden, and nothing of
# them is touched. Nothing is deleted from the card and it is not ejected:
# the window refuses both in this mode, and the files of the card, their
# sizes and times, are compared before and after.
#
# The app is the Flatpak me.bojanowski.Harvest.Devel of the branch test from
# the repository of trials in ~/.cache/harvest/flatpak/repo, installed or
# updated in the installation of trials in ~/.cache/harvest/flatpak/user,
# on an invisible X server and a private session bus, with a home and
# folders of XDG of their own in ~/.cache/harvest/proby, where the clock of
# DC-S5M2 is corrected by +01:00:00. Its window goes through the scenarios
# of src/ui/window/tour/card_trial.rs by itself, as the tour does; a new
# feature of a release gets a scenario there.
#
# At the end: a table of the scenarios (DZIAŁA, NIE DZIAŁA or POMINIĘTY,
# with the reason), the log of the app, the table and a picture of the
# windows to look at in ~/.cache/harvest/raporty/proba-karty-TIME.*, the
# picture in the clipboard, and ~/.cache/harvest/proby removed.
# PROBA_KARTY_USUN=1, for a check of the script on a dummy card, adds a
# scenario that asks for a deletion and an ejection, which have to be
# refused.
#
# Usage: build-aux/proba-karty.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
user=$(id -un)
media=/run/media/$user
cache=${XDG_CACHE_HOME:-$HOME/.cache}/harvest
app=me.bojanowski.Harvest.Devel
ref=$app//test
repo=$cache/flatpak/repo
work=$cache/proby
home=$work/home
stamp=$(date +%Y%m%d-%H%M%S)
out=$cache/raporty/proba-karty-$stamp
export FLATPAK_USER_DIR="$cache/flatpak/user"
export FLATPAK_SYSTEM_DIR="$HOME/.local/share/flatpak"

if [ "$(id -u)" = 0 ]; then
    echo "nie jako root: uruchom bez sudo" >&2
    exit 2
fi
if ! [ -d "$repo" ]; then
    echo "nie ma repozytorium prób $repo" >&2
    exit 2
fi

# The card: the one mount under /run/media/$USER with DCIM.
cards=$(findmnt -rn -o TARGET | while read -r target; do
    target=$(printf '%b' "$target")
    case $target in
        "$media"/*) if [ -d "$target/DCIM" ]; then printf '%s\n' "$target"; fi ;;
    esac
done)
count=$(printf '%s' "$cards" | grep -c . || true)
if [ "$count" -eq 0 ]; then
    echo "Nie widzę karty: w $media nie ma nośnika z katalogiem DCIM. Włóż kartę i uruchom jeszcze raz." >&2
    exit 2
fi
if [ "$count" -gt 1 ]; then
    echo "Widzę kilka nośników z katalogiem DCIM; zostaw w czytniku jedną kartę:" >&2
    printf '%s\n' "$cards" | sed 's/^/  /' >&2
    exit 2
fi
card=$cards
label=$(basename "$card")
options=$(findmnt -n -o VFS-OPTIONS --mountpoint "$card" | sed 's/^rw,/ro,/; s/,rw,/,ro,/; s/^rw$/ro/')
echo "karta: $card ($(findmnt -n -o FSTYPE,SIZE --mountpoint "$card" | tr -s ' '))"

started=$(date +%s)
echo "Flatpak prób: $ref"
if flatpak --user info "$ref" > /dev/null 2>&1; then
    flatpak --user update -y --noninteractive "$ref" > /dev/null
else
    flatpak --user remote-add --if-not-exists --no-gpg-verify harvest-test "file://$repo"
    flatpak --user install -y --noninteractive harvest-test "$ref" > /dev/null
fi
commit=$(flatpak --user info --show-commit "$ref" | cut -c1-12)
echo "  commit $commit"

rm -rf "$work"
config=$home/.var/app/$app/config
mkdir -p "$home/.config" "$home/.var/app/$app/cache/harvest/Pictures" "$config/gtk-4.0" \
    "$config/glib-2.0/settings" "$work/runtime" "$work/shots" "$work/card"
chmod 700 "$work/runtime"
mkdir -p "$(dirname "$out")"
# The copies go where a debug build in its sandbox may rename: in the
# cache folder of the app (src/guard.rs).
# shellcheck disable=SC2016 # $HOME stays as it is in user-dirs.dirs
printf 'XDG_PICTURES_DIR="$HOME/.var/app/%s/cache/harvest/Pictures"\n' "$app" \
    > "$home/.config/user-dirs.dirs"
printf '%s\n' '[Settings]' 'gtk-font-name=Adwaita Sans 11' \
    'gtk-decoration-layout=:minimize,maximize,close' > "$config/gtk-4.0/settings.ini"
printf '%s\n' '[me/bojanowski/Harvest]' "clock-shifts={'DC-S5M2': int64 3600}" \
    'notify=false' 'auto-import=false' 'eject-after-import=false' \
    > "$config/glib-2.0/settings/keyfile"
printf '%s\n' '<busconfig>' '  <type>session</type>' '  <listen>unix:tmpdir=/tmp</listen>' \
    '  <auth>EXTERNAL</auth>' '  <policy context="default">' \
    '    <allow send_destination="*" eavesdrop="true"/>' '    <allow eavesdrop="true"/>' \
    '    <allow own="*"/>' '  </policy>' '</busconfig>' > "$work/bus.conf"

# The files of the card, their sizes and times, read without a change of
# their times of access.
state() {
    python3 -I - "$1" << 'PY'
import os, stat, sys
root = sys.argv[1]
def walk(fd, prefix):
    with os.scandir(fd) as entries:
        for entry in sorted(entries, key=lambda e: e.name):
            info = entry.stat(follow_symlinks=False)
            if stat.S_ISDIR(info.st_mode):
                inner = os.open(entry.name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOATIME, dir_fd=fd)
                try:
                    walk(inner, prefix + entry.name + "/")
                finally:
                    os.close(inner)
            else:
                print(f"{prefix}{entry.name}\t{info.st_size}\t{info.st_mtime_ns}")
top = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOATIME)
walk(top, "")
PY
}
state "$card" > "$work/before"
echo "  na karcie: $(wc -l < "$work/before") plików"

Xvfb -displayfd 3 -screen 0 3840x2400x24 -nolisten tcp 3> "$work/display" 2> /dev/null &
xvfb=$!
trap 'kill $xvfb 2> /dev/null || true; rm -rf "$work"' EXIT
for _ in $(seq 100); do
    [ -s "$work/display" ] && break
    sleep 0.1
done

# As root of a namespace of users and mounts: the card read-only in a place
# of its own, the cards and disks of the computer hidden, the card alone in
# /run/media, read-only; then the rest as the user.
cat > "$work/inside.sh" << 'INSIDE'
set -eu
card=$1 label=$2 options=$3 work=$4 here=$5 u=$6 g=$7 user=$8
shift 8
mount --bind "$card" "$work/card"
mount -o "remount,bind,$options" "$work/card"
. "$here/hide-cards.sh"
mkdir -p "/run/media/$user/$label"
mount --bind "$work/card" "/run/media/$user/$label"
mount -o "remount,bind,$options" "/run/media/$user/$label"
if touch "/run/media/$user/$label/.harvest-proba" 2> /dev/null; then
    rm -f "/run/media/$user/$label/.harvest-proba"
    echo "harvest: trial: the card can be written to: stop"
    exit 3
fi
exec unshare --user --map-user="$u" --map-group="$g" "$@"
INSIDE

echo "Próby trwają kilka minut; okno jest niewidoczne."
status=0
env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS DISPLAY=":$(cat "$work/display")" \
    HOME="$home" XDG_RUNTIME_DIR="$work/runtime" XDG_CONFIG_HOME="$home/.config" \
    XDG_DATA_HOME="$home/.local/share" XDG_CACHE_HOME="$home/.cache" \
    XDG_STATE_HOME="$home/.local/state" \
    unshare --user --map-root-user --mount sh "$work/inside.sh" \
    "$card" "$label" "$options" "$work" "$here" "$(id -u)" "$(id -g)" "$user" \
    dbus-run-session --config-file="$work/bus.conf" -- \
    timeout 1200 flatpak run --user --filesystem="$work/shots" \
    --env=GSK_RENDERER=cairo --env=HARVEST_DEBUG_SIZE=1400x900 \
    --env=HARVEST_DEBUG_TOUR=card-trial --env=HARVEST_TOUR_CARD="$label" \
    --env=HARVEST_TRIAL_OUT="$work/shots" \
    ${PROBA_KARTY_USUN:+--env=HARVEST_TRIAL_TRY_DELETE=1} "$ref" > "$out.log" 2>&1 ||
    status=$?

state "$card" > "$work/after"
results=$(sed -n 's/^harvest: trial: result\t//p' "$out.log")
warnings=$(grep -c -E ' exceeds |without a current allocation' "$out.log" || true)
if [ "$warnings" -gt 0 ]; then
    results=$(printf '%s\n' "$results" | awk -F '\t' -v n="$warnings" 'BEGIN { OFS = "\t" }
        $1 == 3 { $2 = "NIE DZIAŁA"; $4 = $4 "; ostrzeżeń GTK o rozmiarze: " n } { print }')
fi
if cmp -s "$work/before" "$work/after"; then
    card_row="K	DZIAŁA	Karta nietknięta	$(wc -l < "$work/before") plików z tymi samymi rozmiarami i czasami"
else
    card_row="K	NIE DZIAŁA	Karta nietknięta	pliki karty zmieniły się: $(diff "$work/before" "$work/after" | grep -c '^[<>]')"
fi
if [ -z "$results" ]; then
    results="0	NIE DZIAŁA	Program	nie przeszedł prób (kod $status): $(tail -n 1 "$out.log")"
fi
table=$(printf '%s\n%s\n' "$results" "$card_row")
took=$(($(date +%s) - started))

{
    echo "# Próba karty $label, $(date '+%F %T'), Flatpak $commit, $took s"
    echo
    echo "| # | Wynik | Scenariusz | Przyczyna |"
    echo "|---|---|---|---|"
    printf '%s\n' "$table" | awk -F '\t' '{ print "| " $1 " | " $2 " | " $3 " | " $4 " |" }'
} > "$out.md"
echo
printf '%s\n' "$table" | awk -F '\t' '{ printf "%-2s %-11s %-32s %s\n", $1, $2, $3, $4 }'
echo

# The windows to look at, in one picture.
shots=""
for name in zegar nazwy import-999 import-1000 duzy; do
    [ -s "$work/shots/$name.png" ] && shots="$shots $work/shots/$name.png"
done
if [ -n "$shots" ]; then
    # shellcheck disable=SC2086 # the paths are without spaces
    magick montage -label '%t' $shots -tile 3x -geometry 900x+8+8 -background '#8a8a8a' \
        -fill white -pointsize 20 "$out.png"
    if [ -n "${WAYLAND_DISPLAY:-}" ] && command -v wl-copy > /dev/null; then
        wl-copy -t image/png < "$out.png"
        echo "Obraz okien jest w schowku: $out.png"
    else
        echo "Obraz okien: $out.png"
    fi
fi
echo "Tabela: $out.md, dziennik programu: $out.log; czas: $took s"
printf '%s\n' "$table" | grep -q 'NIE DZIAŁA' && exit 1
exit 0
