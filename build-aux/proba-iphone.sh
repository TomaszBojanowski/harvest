#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The trial of a release on a real iPhone. Only the author runs it, by hand,
# with the phone plugged in, unlocked and trusting the computer; nothing
# else may. It asks nothing on the way.
#
# The phone is found on USB: its UDID is the serial number of the Apple
# device in /sys, with a dash after the eighth of 24 digits. A private
# session bus that can start the daemon of gvfs alone and a runtime folder
# of its own, where gvfs-fuse keeps what it mounts, stand for the session:
# nothing of the session of the author is used. There the script mounts the
# documents of the apps of the phone, as GNOME does, and lists DCIM of its
# files before the trial, mounting them for that and unmounting them again.
#
# The app is the Flatpak me.bojanowski.Harvest.Devel of the branch test from
# the repository of trials in ~/.cache/harvest/flatpak/repo, installed or
# updated in the installation of trials in ~/.cache/harvest/flatpak/user, on
# an invisible X server, with a home of its own in
# ~/.cache/harvest/proby-iphone, the portals of tests/fake_portal.py and the
# Immich server of tests/fake_immich.py; the cards of the computer are not in
# its sandbox (--nofilesystem). It starts twice and goes through the
# scenarios of src/ui/window/tour/phone_trial.rs by itself: the first time
# it mounts the files of the phone, imports a few of its shots, Live Photos
# first, uploads them to the server and ejects the phone; the second time it
# mounts them again, finds those shots imported and ejects it. Then DCIM is
# listed again, and build-aux/proba-iphone.py checks the copies, the server
# and the phone.
#
# Nothing is written to the phone: the app and the script only read it, the
# sandbox has gvfs read-only, and nothing is deleted from it. The folder of
# the trial is removed only once gvfs-fuse is unmounted, and never through
# a mount (rm --one-file-system). The UDID, the serial number and the name of
# the phone are left out of the table and of the log.
#
# On the screen: the table of the scenarios (DZIAŁA, NIE DZIAŁA or
# POMINIĘTY, with the reason), the time, and what is left to try by hand. In
# ~/.cache/harvest/raporty/proba-iphone-TIME.*: the table (md, tsv) and the
# log of the app.
#
# Exit status: 0 all works, 1 something does not, 2 no iPhone on USB, 3 the
# phone does not let its files be mounted (locked, or not trusting the
# computer), 130 stopped by Ctrl+C.
#
# Usage: build-aux/proba-iphone.sh
set -eu
# Run without a terminal, by a tool or another script, it stops at once: it
# reads the phone of the author.
[ -t 0 ] || { echo "only by hand, in a terminal" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/.." && pwd)
cache=${XDG_CACHE_HOME:-$HOME/.cache}/harvest
app=me.bojanowski.Harvest.Devel
ref=$app//test
work=$cache/proby-iphone
home=$work/home
runtime=$work/runtime
out=$cache/raporty/proba-iphone-$(date +%Y%m%d-%H%M%S)
started=$(date +%s)
export FLATPAK_USER_DIR="$cache/flatpak/user"
export FLATPAK_SYSTEM_DIR="$HOME/.local/share/flatpak"

if [ "$(id -u)" = 0 ]; then
    echo "nie jako root: uruchom bez sudo" >&2
    exit 1
fi

serial=
for device in /sys/bus/usb/devices/*; do
    [ "$(cat "$device/idVendor" 2> /dev/null)" = 05ac ] || continue
    serial=$(cat "$device/serial" 2> /dev/null || true)
    [ -n "$serial" ] && break
done
case ${#serial} in
    24) udid=$(printf '%s' "$serial" | sed 's/^\(.\{8\}\)/\1-/') ;;
    40) udid=$serial ;;
    *)
        echo "Nie widzę iPhone'a na USB: podłącz go kablem, odblokuj i uruchom jeszcze raz." >&2
        exit 2
        ;;
esac
echo "iPhone na USB: ***$(printf '%s' "$udid" | tail -c 4)"

if ! [ -d "$cache/flatpak/repo" ]; then
    echo "Nie ma repozytorium prób $cache/flatpak/repo" >&2
    exit 1
fi
if flatpak --user info "$ref" > /dev/null 2>&1; then
    flatpak --user update -y --noninteractive "$ref" > /dev/null
else
    flatpak --user remote-add --if-not-exists --no-gpg-verify harvest-test "file://$cache/flatpak/repo"
    flatpak --user install -y --noninteractive harvest-test "$ref" > /dev/null
fi
echo "Program: Flatpak $ref, $(flatpak --user info --show-commit "$ref" | cut -c1-12)"

# The folder of the trial goes only with gvfs-fuse unmounted, and rm never
# crosses into a mount: the files of the phone are there while it is.
remove_work() {
    if mountpoint -q "$runtime/gvfs" 2> /dev/null; then
        fusermount3 -u "$runtime/gvfs" 2> /dev/null || fusermount3 -uz "$runtime/gvfs" 2> /dev/null || true
    fi
    if mountpoint -q "$runtime/gvfs" 2> /dev/null; then
        echo "gvfs-fuse jest wciąż zamontowany w $runtime/gvfs: zostawiam $work" >&2
        return
    fi
    rm -rf --one-file-system "$work"
}
xvfb='' immich=''
cleanup() {
    if [ -n "$xvfb" ]; then kill "$xvfb" 2> /dev/null || true; fi
    if [ -n "$immich" ]; then kill "$immich" 2> /dev/null || true; fi
    remove_work
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP
remove_work
if [ -e "$work" ]; then
    exit 1
fi
mkdir -p "$runtime" "$work/services" "$(dirname "$out")"
chmod 700 "$runtime"
pictures=$home/.var/app/$app/cache/harvest/Pictures
settings=$home/.var/app/$app/config/glib-2.0/settings
mkdir -p "$home/.config" "$home/.var/app/$app/config/gtk-4.0" "$pictures" "$settings"
printf 'XDG_PICTURES_DIR="%s"\n' "$pictures" > "$home/.config/user-dirs.dirs"
printf '%s\n' '[Settings]' 'gtk-font-name=Adwaita Sans 11' \
    'gtk-decoration-layout=:minimize,maximize,close' > "$home/.var/app/$app/config/gtk-4.0/settings.ini"
printf '%s\n' '[me/bojanowski/Harvest]' 'notify=false' 'auto-import=false' \
    'eject-after-import=false' > "$settings/keyfile"
# The daemon of gvfs alone, started by the bus of the trial itself, never as
# a service of the session.
daemon=$(sed -n 's/^Exec=//p' /usr/share/dbus-1/services/org.gtk.vfs.Daemon.service)
printf '%s\n' '[D-BUS Service]' 'Name=org.gtk.vfs.Daemon' "Exec=$daemon" \
    > "$work/services/org.gtk.vfs.Daemon.service"
printf '%s\n' '<busconfig>' '  <type>session</type>' '  <listen>unix:tmpdir=/tmp</listen>' \
    '  <auth>EXTERNAL</auth>' "  <servicedir>$work/services</servicedir>" \
    '  <policy context="default">' '    <allow send_destination="*" eavesdrop="true"/>' \
    '    <allow eavesdrop="true"/>' '    <allow own="*"/>' '  </policy>' '</busconfig>' \
    > "$work/bus.conf"

Xvfb -displayfd 3 -screen 0 3840x2400x24 -nolisten tcp 3> "$work/display" 2> /dev/null &
xvfb=$!
python3 -I "$repo/tests/fake_immich.py" > "$work/immich" &
immich=$!
for _ in $(seq 100); do
    [ -s "$work/display" ] && [ -s "$work/immich" ] && break
    sleep 0.1
done
if ! [ -s "$work/display" ] || ! [ -s "$work/immich" ]; then
    echo "Xvfb albo atrapa Immicha nie ruszyły" >&2
    exit 1
fi

cat > "$work/inside.sh" << 'INSIDE'
set -eu
trap 'exit 130' INT TERM HUP
python3 -I "$repo/tests/fake_portal.py" > "$work/portal" 2>&1 &
portal=$!
for _ in $(seq 200); do
    grep -q ready "$work/portal" && break
    sleep 0.05
done
check() { python3 -I "$here/proba-iphone.py" "$@"; }
files=afc://$udid/
documents=afc://$udid:3/
dcim=$XDG_RUNTIME_DIR/gvfs/afc:host=$udid/DCIM
gvfs_mount() { timeout 60 gio mount "$1" >> "$log" 2>&1; }
gvfs_unmount() { timeout 60 gio mount -u "$1" >> "$log" 2>&1 || true; }
# As GNOME does once the phone trusts the computer.
if ! gvfs_mount "$documents"; then
    echo "Telefon nie daje dokumentów aplikacji: odblokuj go, stuknij „Zaufaj”, jeśli zapyta, i uruchom jeszcze raz." >&2
    kill "$portal"
    exit 3
fi
if ! gvfs_mount "$files" || ! [ -d "$dcim" ]; then
    echo "Pliki telefonu nie dają się zamontować albo nie mają DCIM." >&2
    gvfs_unmount "$documents"
    kill "$portal"
    exit 3
fi
name=$(gio mount -l | sed -n "s|^Mount([0-9]*): \(.*\) -> $files\$|\1|p" | head -n 1)
printf '%s\n' "$udid" "$serial" "$name" > "$work/ukryj"
echo "na USB, UDID z numeru seryjnego; dokumenty aplikacji i pliki z DCIM się montują" \
    > "$work/telefon"
check stan "$dcim" "$work/przed.json"
# The app mounts them itself.
gvfs_unmount "$files"
echo "Próba trwa kilka minut; okno jest niewidoczne."
# trial PHASE: a start of the app.
trial() {
    timeout --foreground 1200 flatpak run --user --nofilesystem=/run/media \
        --nofilesystem=/media --filesystem="$XDG_RUNTIME_DIR/gvfs:ro" \
        --env=GSK_RENDERER=cairo --env=HARVEST_DEBUG_SIZE=1400x900 \
        --env=HARVEST_DEBUG_TOUR=phone-trial --env=HARVEST_TRIAL_PHASE="$1" \
        --env=HARVEST_TOUR_IMMICH="$immich" "$ref" >> "$log" 2>&1 ||
        echo "harvest: trial: the app of phase $1 ended with $?" >> "$log"
}
trial 1
# Ejected by the app; plugged in again, the phone has its documents mounted.
gvfs_mount "$documents" || true
trial 2
gvfs_mount "$files" || true
check stan "$dcim" "$work/po.json"
PROBA_IPHONE_UKRYJ=$(cat "$work/ukryj") check ocen "$work" "$dcim" "$log" "$out" "$started" "$immich"
PROBA_IPHONE_UKRYJ=$(cat "$work/ukryj") check ukryj "$log"
gvfs_unmount "$files"
gvfs_unmount "$documents"
kill "$portal"
INSIDE

status=0
env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS DISPLAY=":$(cat "$work/display")" \
    HOME="$home" XDG_RUNTIME_DIR="$runtime" XDG_CONFIG_HOME="$home/.config" \
    XDG_DATA_HOME="$home/.local/share" XDG_CACHE_HOME="$home/.cache" \
    XDG_STATE_HOME="$home/.local/state" work="$work" here="$here" repo="$repo" \
    udid="$udid" serial="$serial" log="$out.log" out="$out" started="$started" ref="$ref" \
    immich="$(cat "$work/immich")" \
    dbus-run-session --config-file="$work/bus.conf" -- sh "$work/inside.sh" || status=$?
case $status in
    0) ;;
    130)
        echo "Przerwane." >&2
        exit 130
        ;;
    3) exit 3 ;;
    *)
        echo "Próba nie doszła do końca (kod $status); log programu: $out.log" >&2
        exit 1
        ;;
esac
if ! [ -s "$out.tsv" ]; then
    echo "Próba nie doszła do końca; log programu: $out.log" >&2
    exit 1
fi
echo "Tabela: $out.md, log programu: $out.log"
if cut -f2 "$out.tsv" | grep -qx 'NIE DZIAŁA'; then
    exit 1
fi
exit 0
