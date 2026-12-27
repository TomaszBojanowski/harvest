#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The trial of a release on a real card, the one trial on the hardware a
# release needs. The author runs it, with the card of a camera in the
# reader; nothing else may. It asks nothing on the way.
#
# It finds the card: the one mount in /run/media/$USER with a folder DCIM.
# With none or several it stops. In a namespace of mounts of its own that
# card alone is there, read-only (the kernel refuses any write); the other
# cards and disks of the computer are hidden. Nothing is deleted from the
# card and it is not ejected: the window refuses both in this mode.
#
# The app is the Flatpak me.bojanowski.Harvest.Devel of the branch test from
# the repository of trials in ~/.cache/harvest/flatpak/repo, installed or
# updated in the installation of trials in ~/.cache/harvest/flatpak/user,
# on an invisible X server and a private session bus, with a home of its
# own in ~/.cache/harvest/proby, where the clock of DC-S5M2 is corrected by
# +01:00:00. It starts twice in that home, once in a new one where a second
# card comes during an import, a dummy in memory with three photos of the
# tests, and five times more in homes with copies of some shots made outside
# Harvest, and its window goes through the
# scenarios of src/ui/window/tour/card_trial.rs by itself, with the clicks
# and keys of the tour; build-aux/proba-karty.py checks what it did on the
# card and on the disk. A new feature of a release gets a scenario there.
#
# On the screen: a line for each scenario as it ends, then the table of the
# scenarios (DZIAŁA, NIE DZIAŁA or POMINIĘTY, with the reason), the time,
# the lines of the log that are only noise of the environment, and what is
# left to try by hand. In ~/.cache/harvest/raporty/proba-karty-TIME.*: the
# table (md, tsv), the log of the app and a picture of the windows to look
# at, which is in the clipboard too. ~/.cache/harvest/proby is removed at
# the end, after an error or Ctrl+C as well.
#
# Exit status: 0 all works, 1 something does not, 2 no card or several,
# 130 stopped by Ctrl+C.
#
# For the check of the script on a dummy card: PROBA_KARTY_BUILD=DIR runs
# the debug build in DIR (a build directory of Meson) instead of the
# Flatpak, without a sandbox; PROBA_KARTY_USUN=1 asks for a deletion and an
# ejection too, which have to be refused.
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
out=$cache/raporty/proba-karty-$(date +%Y%m%d-%H%M%S)
build=${PROBA_KARTY_BUILD:-}
# As STARTS in proba-karty.py.
starts=5
started=$(date +%s)
export FLATPAK_USER_DIR="$cache/flatpak/user"
export FLATPAK_SYSTEM_DIR="$HOME/.local/share/flatpak"

if [ "$(id -u)" = 0 ]; then
    echo "nie jako root: uruchom bez sudo" >&2
    exit 1
fi

# The card: the one mount under /run/media/$USER with DCIM.
cards=$(findmnt -rn -o TARGET | while read -r target; do
    target=$(printf '%b' "$target")
    case $target in
        "$media"/*) if [ -d "$target/DCIM" ]; then printf '%s\n' "$target"; fi ;;
    esac
done | sort -u)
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
options=$(findmnt -n -o VFS-OPTIONS -T "$card" | tail -n 1 | sed 's/^rw,/ro,/; s/,rw,/,ro,/; s/^rw$/ro/')
echo "Karta: $card ($(findmnt -n -o FSTYPE,SIZE -T "$card" | tail -n 1 | tr -s ' '))"

if [ -n "$build" ]; then
    echo "Program: build debug $build"
    pictures=.cache/harvest/Pictures
    settings=.config/glib-2.0/settings
else
    if ! [ -d "$repo" ]; then
        echo "Nie ma repozytorium prób $repo" >&2
        exit 1
    fi
    if flatpak --user info "$ref" > /dev/null 2>&1; then
        flatpak --user update -y --noninteractive "$ref" > /dev/null
    else
        flatpak --user remote-add --if-not-exists --no-gpg-verify harvest-test "file://$repo"
        flatpak --user install -y --noninteractive harvest-test "$ref" > /dev/null
    fi
    echo "Program: Flatpak $ref, $(flatpak --user info --show-commit "$ref" | cut -c1-12)"
    # The copies go where a debug build in its sandbox may rename: the
    # cache folder of the app (src/guard.rs).
    pictures=.var/app/$app/cache/harvest/Pictures
    settings=.var/app/$app/config/glib-2.0/settings
fi

xvfb=
cleanup() {
    if [ -n "$xvfb" ]; then kill "$xvfb" 2> /dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP
rm -rf "$work"
mkdir -p "$work/runtime" "$work/shots" "$work/card" "$(dirname "$out")"
chmod 700 "$work/runtime"
# The home of the scenarios, that of the second card, and one for each start
# with copies on the disk.
for at in "$home" "$work/kolejka" $(seq -f "$work/start-%g" "$starts"); do
    mkdir -p "$at/.config/gtk-4.0" "$at/.var/app/$app/config/gtk-4.0" "$at/$pictures" \
        "$at/$settings"
    printf 'XDG_PICTURES_DIR="%s"\n' "$at/$pictures" > "$at/.config/user-dirs.dirs"
    for gtk in "$at/.config/gtk-4.0" "$at/.var/app/$app/config/gtk-4.0"; do
        printf '%s\n' '[Settings]' 'gtk-font-name=Adwaita Sans 11' \
            'gtk-decoration-layout=:minimize,maximize,close' > "$gtk/settings.ini"
    done
    printf '%s\n' '[me/bojanowski/Harvest]' "clock-shifts={'DC-S5M2': int64 3600}" \
        'notify=false' 'auto-import=false' 'eject-after-import=false' > "$at/$settings/keyfile"
done
printf '%s\n' '<busconfig>' '  <type>session</type>' '  <listen>unix:tmpdir=/tmp</listen>' \
    '  <auth>EXTERNAL</auth>' '  <policy context="default">' \
    '    <allow send_destination="*" eavesdrop="true"/>' '    <allow eavesdrop="true"/>' \
    '    <allow own="*"/>' '  </policy>' '</busconfig>' > "$work/bus.conf"

Xvfb -displayfd 3 -screen 0 3840x2400x24 -nolisten tcp 3> "$work/display" 2> /dev/null &
xvfb=$!
for _ in $(seq 100); do
    [ -s "$work/display" ] && break
    sleep 0.1
done

# As root of a namespace of users and mounts: the card read-only in a place
# of its own, the cards and disks of the computer hidden, the card alone in
# /run/media, read-only. There the script reads the card, watches, and
# starts the app as the user.
cat > "$work/inside.sh" << 'INSIDE'
set -eu
# Ctrl+C: the app it reaches ends, and nothing more starts.
trap 'exit 130' INT TERM HUP
mount --bind "$card" "$work/card"
mount -o "remount,bind,$options" "$work/card"
. "$here/hide-cards.sh"
# So that the sandbox of the app sees a card mounted later.
mount --make-shared /run/media
seen=/run/media/$user/$label
mkdir -p "$seen"
mount --bind "$work/card" "$seen"
mount -o "remount,bind,$options" "$seen"
# Asked of the file system, not tried: nothing is written to the card.
if [ -w "$seen" ]; then
    echo "Na karcie da się pisać: przerywam." >&2
    exit 3
fi
check() { python3 -I "$here/proba-karty.py" "$@"; }
check stan "$seen" "$work/przed.json"
check kopie "$seen" "$work/kopie" "$work/shots"
echo "Próby trwają kilka minut; okno jest niewidoczne."
second=/run/media/$user/HARVEST2
check czuwaj "$work" "$log" "$second" &
watcher=$!
# trial PHASE HOME [VARIABLE=VALUE]: a start of the app.
trial() {
    phase=$1 at=$2 more=${3:-}
    if [ -n "$build" ]; then
        set -- env GSETTINGS_BACKEND=keyfile GSETTINGS_SCHEMA_DIR="$build/data" \
            HARVEST_LOCALEDIR="$build/po" GSK_RENDERER=cairo HARVEST_DEBUG_SIZE=1400x900 \
            HARVEST_DEBUG_TOUR=card-trial HARVEST_TOUR_CARD="$label" \
            HARVEST_TRIAL_OUT="$work/shots" HARVEST_TRIAL_PHASE="$phase" ${more:+"$more"} \
            ${PROBA_KARTY_USUN:+HARVEST_TRIAL_TRY_DELETE=1} "$build/src/harvest"
    else
        set -- flatpak run --user --filesystem="$work/shots" --env=GSK_RENDERER=cairo \
            --env=HARVEST_DEBUG_SIZE=1400x900 --env=HARVEST_DEBUG_TOUR=card-trial \
            --env=HARVEST_TOUR_CARD="$label" --env=HARVEST_TRIAL_OUT="$work/shots" \
            --env=HARVEST_TRIAL_PHASE="$phase" ${more:+"--env=$more"} \
            ${PROBA_KARTY_USUN:+--env=HARVEST_TRIAL_TRY_DELETE=1} "$ref"
    fi
    HOME=$at XDG_CONFIG_HOME=$at/.config XDG_DATA_HOME=$at/.local/share \
        XDG_CACHE_HOME=$at/.cache XDG_STATE_HOME=$at/.local/state \
        unshare --user --map-user="$uid" --map-group="$gid" \
        dbus-run-session --config-file="$work/bus.conf" -- timeout --foreground 1200 "$@" >> "$log" 2>&1 ||
        echo "harvest: trial: the app of phase $phase ended with $?" >> "$log"
}
trial 1 "$HOME"
trial 2 "$HOME"
check druga "$here/../tests/fixtures/karta" "$work/druga-karta"
trial queue "$work/kolejka"
if mountpoint -q "$second"; then umount "$second"; fi
# Copies made outside Harvest, in a folder the pattern does not give, are on
# the disk before the app starts with the card in. At the last two starts the
# ends of the scan and of looking through the disk meet for sure.
for n in $(seq "$starts"); do
    cp -al "$work/kopie" "$work/start-$n/$pictures/Inny program"
    case $n in
        4 | 5) trial start "$work/start-$n" HARVEST_DEBUG_MEETING=1 ;;
        *) trial start "$work/start-$n" ;;
    esac
done
touch "$work/koniec"
wait "$watcher"
check stan "$seen" "$work/po.json"
check ocen "$work" "$seen" "$label" "$log" "$out" "$started"
INSIDE

status=0
env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS DISPLAY=":$(cat "$work/display")" \
    HOME="$home" XDG_RUNTIME_DIR="$work/runtime" XDG_CONFIG_HOME="$home/.config" \
    XDG_DATA_HOME="$home/.local/share" XDG_CACHE_HOME="$home/.cache" \
    XDG_STATE_HOME="$home/.local/state" card="$card" label="$label" options="$options" \
    work="$work" here="$here" uid="$(id -u)" gid="$(id -g)" user="$user" log="$out.log" \
    out="$out" started="$started" build="$build" ref="$ref" starts="$starts" \
    pictures="$pictures" \
    PROBA_KARTY_USUN="${PROBA_KARTY_USUN:-}" \
    unshare --user --map-root-user --mount sh "$work/inside.sh" || status=$?
if [ "$status" -eq 130 ]; then
    echo "Przerwane." >&2
    exit 130
fi
if [ "$status" -ne 0 ] || ! [ -s "$out.tsv" ]; then
    echo "Próby nie doszły do końca (kod $status); log programu: $out.log" >&2
    exit 1
fi

if [ -s "$out.png" ]; then
    if [ -n "${WAYLAND_DISPLAY:-}" ] && command -v wl-copy > /dev/null; then
        wl-copy -t image/png < "$out.png"
        echo "Obraz okien jest w schowku: $out.png"
    else
        echo "Obraz okien: $out.png"
    fi
fi
echo "Tabela: $out.md, log programu: $out.log"
if cut -f2 "$out.tsv" | grep -qx 'NIE DZIAŁA'; then
    exit 1
fi
exit 0
