#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The trial of the upload to a real Immich server: the description and the
# keywords of an XMP sidecar, the stack of a RAW+JPG pair, and what is
# deleted from a card when one of its files is in the trash. Only the
# author runs it, by hand, with the card of a camera in the reader and an
# account of the server made for trials; nothing else may.
#
# It asks for the address of the server and the key of that account. The key
# is not shown, and is in no file, no argument of a program and no keyring:
# the script keeps it in memory and gives it to its programs through pipes.
# The key needs asset.upload, stack.create, asset.read and asset.delete, which
# also moves a file to the trash and back, and user.read to show the name of
# the account.
#
# It finds the card as proba-karty.sh does: the one mount in
# /run/media/$USER with a folder DCIM, which alone is there in a namespace
# of mounts of its own, read-only; the window refuses to delete from it and
# to eject it. The app is the Flatpak me.bojanowski.Harvest.Devel of the
# branch test from the repository of trials in ~/.cache/harvest/flatpak/repo,
# in the installation of trials, on an invisible X server and a private
# session bus, with a home of its own in ~/.cache/harvest/proby-immich. By
# itself its window (src/ui/window/tour/immich_trial.rs) imports the
# smallest RAW+JPG pair and the two smallest photos without a RAW file, with
# a description and a keyword, and uploads them.
#
# Then the app starts once more in a namespace without that card, with a
# dummy one in memory and a home of its own: it uploads three pictures of
# the script, which moves one of them to the trash of the server. A deletion
# from the dummy card has to leave all three there, and once the picture is
# restored, to take all three.
#
# Then build-aux/proba-immich.py asks the server about the files the app
# has just uploaded, and about no other. At the end the script asks whether
# to delete them from the account, for good, and deletes only them: each by
# its number, once its sum is that of the copy. After Ctrl+C it asks about
# what has gone by then. The keyword stays on the account as a tag without
# photos: a key that could delete it is not needed here.
#
# On the screen and in ~/.cache/harvest/raporty/proba-immich-TIME.*: the
# table of the points (DZIAŁA or NIE DZIAŁA, with the reason) and the log of
# the app, without the key and the address. The home of the trial is removed
# at the end.
#
# Exit status: 0 all works, 1 something does not, 2 no card or several, 3
# the server does not answer or the key lacks a permission, 130 stopped by
# Ctrl+C. PROBA_IMMICH_BUILD=FOLDER tries the debug build there instead of
# the Flatpak, without a sandbox.
#
# Usage: build-aux/proba-immich.sh
set -eu
# Run without a terminal, by a tool or another script, it stops at once.
[ -t 0 ] || { echo "only by hand, in a terminal" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
user=$(id -un)
media=/run/media/$user
cache=${XDG_CACHE_HOME:-$HOME/.cache}/harvest
app=me.bojanowski.Harvest.Devel
ref=$app//test
repo=$cache/flatpak/repo
work=$cache/proby-immich
home=$work/home
stamp=$(date +%Y%m%d-%H%M%S)
out=$cache/raporty/proba-immich-$stamp
build=${PROBA_IMMICH_BUILD:-}
export FLATPAK_USER_DIR="$cache/flatpak/user"
export FLATPAK_SYSTEM_DIR="$HOME/.local/share/flatpak"

if [ "$(id -u)" = 0 ]; then
    echo "nie jako root: uruchom bez sudo" >&2
    exit 1
fi

cards=$(findmnt -rn -o TARGET | while read -r target; do
    target=$(printf '%b' "$target")
    case $target in
        "$media"/*) if [ -d "$target/DCIM" ]; then printf '%s\n' "$target"; fi ;;
    esac
done | sort -u)
count=$(printf '%s' "$cards" | grep -c . || true)
if [ "$count" -ne 1 ]; then
    echo "W czytniku ma być jedna karta z katalogiem DCIM; widzę: $count." >&2
    exit 2
fi
card=$cards
label=$(basename "$card")
options=$(findmnt -n -o VFS-OPTIONS -T "$card" | tail -n 1 | sed 's/^rw,/ro,/; s/,rw,/,ro,/; s/^rw$/ro/')
echo "Karta: $label"

xvfb='' giver=''
# shellcheck disable=SC2329 # called by the trap
cleanup() {
    stty echo 2> /dev/null || true
    # shellcheck disable=SC2086 # the numbers of the processes, as words
    if [ -n "$giver" ]; then kill $giver 2> /dev/null || true; fi
    if [ -n "$xvfb" ]; then kill "$xvfb" 2> /dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT
trap 'echo; exit 130' INT TERM HUP

echo "Podaj konto testowe, nie własne: skrypt wyśle na nie cztery pliki z karty i trzy własne obrazki."
printf 'Adres serwera Immich: '
read -r typed
address=$(python3 -I "$here/proba-immich.py" adres "$typed")
case $typed in
    *://*) ;;
    *) echo "Adres bez http:// ani https://, przyjmuję $address." ;;
esac
printf 'Klucz API konta testowego (nie będzie widoczny): '
stty -echo
read -r key
stty echo
echo

# The commands of the other script that need the key read it from the pipe.
ask() { printf '%s' "$key" | python3 -I "$here/proba-immich.py" "$@"; }
ask uprawnienia "$address" || exit 3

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
    pictures=.var/app/$app/cache/harvest/Pictures
    settings=.var/app/$app/config/glib-2.0/settings
fi

rm -rf "$work"
mkdir -p "$work/runtime" "$work/pipe" "$work/card" "$(dirname "$out")"
chmod 700 "$work" "$work/runtime"
for at in "$home" "$home-kosz"; do
    mkdir -p "$at/.config" "$at/$pictures" "$at/$settings"
    printf 'XDG_PICTURES_DIR="%s"\n' "$at/$pictures" > "$at/.config/user-dirs.dirs"
done
printf '%s\n' '[me/bojanowski/Harvest]' 'notify=false' 'auto-import=false' \
    'eject-after-import=false' 'immich-auto=true' 'immich-stacks=true' 'template-enabled=true' \
    "template-description='Próba Harvest $stamp'" "template-keywords='harvest-proba'" \
    > "$home/$settings/keyfile"
printf '%s\n' '[me/bojanowski/Harvest]' 'notify=false' 'auto-import=false' \
    'eject-after-import=false' 'immich-auto=true' 'delete-after-upload=true' \
    > "$home-kosz/$settings/keyfile"
printf '%s\n' '<busconfig>' '  <type>session</type>' '  <listen>unix:tmpdir=/tmp</listen>' \
    '  <auth>EXTERNAL</auth>' '  <policy context="default">' \
    '    <allow send_destination="*" eavesdrop="true"/>' '    <allow eavesdrop="true"/>' \
    '    <allow own="*"/>' '  </policy>' '</busconfig>' > "$work/bus.conf"

Xvfb -displayfd 3 -screen 0 1600x1200x24 -nolisten tcp 3> "$work/display" 2> /dev/null &
xvfb=$!
for _ in $(seq 100); do
    [ -s "$work/display" ] && break
    sleep 0.1
done

# As in proba-karty.sh: the card alone in /run/media, read-only. In the part
# of the trash a dummy card is there instead, and the real one is nowhere.
cat > "$work/inside.sh" << 'INSIDE'
set -eu
trap 'exit 130' INT TERM HUP
if [ "$tour" = immich-trial ]; then
    mount --bind "$card" "$work/card"
    mount -o "remount,bind,$options" "$work/card"
fi
. "$here/hide-cards.sh"
seen=/run/media/$user/$label
mkdir -p "$seen"
if [ "$tour" = immich-trial ]; then
    mount --bind "$work/card" "$seen"
    mount -o "remount,bind,$options" "$seen"
    # Asked of the file system, not tried: nothing is written to the card.
    if [ -w "$seen" ]; then
        echo "Na karcie da się pisać: przerywam." >&2
        exit 3
    fi
else
    mount -t ramfs -o nosuid,nodev "$label" "$seen"
    python3 -I "$here/proba-immich.py" obrazki "$seen" "$stamp" \
        "$here/../tests/fixtures/karta/DCIM/100TEST/P1000001.JPG"
    python3 -I "$here/proba-immich.py" kosz "$address" "$work" "$seen" < "$work/key" &
fi
if [ -n "$build" ]; then
    set -- env GSETTINGS_BACKEND=keyfile GSETTINGS_SCHEMA_DIR="$build/data" \
        HARVEST_LOCALEDIR="$build/po" GSK_RENDERER=cairo HARVEST_DEBUG_SIZE=1400x900 \
        HARVEST_DEBUG_TOUR="$tour" HARVEST_DEBUG_KEYRING=memory HARVEST_TOUR_CARD="$label" \
        HARVEST_TOUR_IMMICH="$address" HARVEST_TRIAL_KEY="$work/pipe/key" \
        HARVEST_TRIAL_OUT="$work/pipe" "$build/src/harvest"
else
    set -- flatpak run --user --filesystem="$work/pipe" --env=GSK_RENDERER=cairo \
        --env=HARVEST_DEBUG_SIZE=1400x900 --env=HARVEST_DEBUG_TOUR="$tour" \
        --env=HARVEST_DEBUG_KEYRING=memory --env=HARVEST_TOUR_CARD="$label" \
        --env=HARVEST_TOUR_IMMICH="$address" --env=HARVEST_TRIAL_KEY="$work/pipe/key" \
        --env=HARVEST_TRIAL_OUT="$work/pipe" "$ref"
fi
unshare --user --map-user="$uid" --map-group="$gid" \
    dbus-run-session --config-file="$work/bus.conf" -- timeout --foreground 900 "$@" \
    < /dev/null >> "$work/log" 2>&1
INSIDE

echo "Import i wysyłka trwają do kilku minut; okno jest niewidoczne."
mkfifo -m 600 "$work/pipe/key" "$work/key"
# From here to the end files may be on the account: after Ctrl+C the script
# goes on to the question about them.
stopped=
trap 'stopped=1' INT TERM HUP
# part TOUR LABEL HOME: a start of the app, with the key for it and, in the
# part of the trash, for the script that watches it.
part() {
    (printf '%s' "$key" > "$work/pipe/key") &
    giver=$!
    if [ "$1" = immich-trash ]; then
        (printf '%s' "$key" > "$work/key") &
        giver="$giver $!"
    fi
    status=0
    env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS DISPLAY=":$(cat "$work/display")" \
        HOME="$3" XDG_RUNTIME_DIR="$work/runtime" XDG_CONFIG_HOME="$3/.config" \
        XDG_DATA_HOME="$3/.local/share" XDG_CACHE_HOME="$3/.cache" \
        XDG_STATE_HOME="$3/.local/state" tour="$1" label="$2" card="$card" options="$options" \
        work="$work" here="$here" uid="$(id -u)" gid="$(id -g)" user="$user" build="$build" \
        ref="$ref" address="$address" stamp="$stamp" \
        unshare --user --map-root-user --mount sh "$work/inside.sh" || status=$?
    # shellcheck disable=SC2086 # the numbers of the processes, as words
    kill $giver 2> /dev/null || true
    giver=
    if [ "$status" -ne 0 ] && [ -z "$stopped" ]; then
        echo "Program zakończył się kodem $status." >&2
    fi
}
part immich-trial "$label" "$home"
if [ -z "$stopped" ]; then part immich-trash HARVEST-KOSZ "$home-kosz"; fi
if [ -f "$work/log" ]; then
    ask log "$address" "$work/log" "$out.log" || echo "Nie ma logu programu w raportach." >&2
fi

result=0
if [ -z "$stopped" ] && [ -f "$work/log" ]; then
    ask ocen "$address" "$work" "$work/log" "$out" || result=1
    [ -n "$stopped" ] || echo "Tabela: $out.md, log programu: $out.log"
else
    result=1
fi
if [ -n "$stopped" ]; then
    echo "Przerwane." >&2
    result=130
fi

files=$(ask wyslane "$address" "$work")
if [ -n "$files" ]; then
    printf 'Usunąć z konta testowego, na stałe, %s wysłał ten przebieg? [t/N] ' "$files"
    read -r answer || answer=
    case $answer in
        t | T | tak) ask usun "$address" "$work" || result=1 ;;
        *) echo "Pliki zostają. Następna próba z tą kartą wymaga usunięcia ich z konta." ;;
    esac
fi
exit "$result"
