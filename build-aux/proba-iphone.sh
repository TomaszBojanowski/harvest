#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The trial of a release on a real iPhone. Only the author runs it, by hand,
# with the phone plugged in, unlocked and trusting the computer; nothing
# else may. It asks nothing on the way.
#
# It runs in the session of the author, whose gvfs has the phone: with the
# session bus, /run/user/UID and gvfs of the desktop, as the app itself. The
# phone is found on USB: its UDID is the serial number of the Apple device in
# /sys, with a dash after the eighth of 24 digits. GNOME has to show it
# already, by its camera or the documents of its apps. The script mounts only
# what the app mounts, the files of the phone, afc://UDID/: it lists DCIM
# there before the trial and unmounts them again, so that the app mounts them
# itself. At the end, after an error or Ctrl+C as well, it unmounts them, and
# nothing else; mounted before the trial already, they stay mounted.
#
# The app is the Flatpak me.bojanowski.Harvest.Devel of the branch test from
# the repository of trials in ~/.cache/harvest/flatpak/repo, installed or
# updated in the installation of trials in ~/.cache/harvest/flatpak/user, with
# the permissions of its manifest, but not the cards nor the Wayland of the
# desktop: its window is on an invisible X server. It has a home of its own
# in ~/.cache/harvest/proby-iphone, the Immich server of tests/fake_immich.py,
# and keeps the key of that server in memory, away from the keyring
# (HARVEST_DEBUG_KEYRING). It starts twice and goes through the
# scenarios of src/ui/window/tour/phone_trial.rs by itself: the first time
# it mounts the files of the phone, imports a few of its shots, Live Photos
# first, uploads them to the server and ejects the phone; the second time it
# mounts them again, finds those shots imported and ejects it. Then DCIM is
# listed again, and build-aux/proba-iphone.py checks the copies, the server
# and the phone.
#
# Nothing is written to the phone: the app and the script only read it, and
# nothing is deleted from it. All that the script, its tools and the app
# print goes through proba-iphone.py, which leaves out the name of the phone
# and all but the last 4 characters of its UDID and serial number, on the
# screen and in the log; the noise of GIO and Mesa is only in the log.
#
# On the screen: the table of the scenarios (DZIAŁA, NIE DZIAŁA or
# POMINIĘTY, with the reason), the time, and what is left to try by hand. In
# ~/.cache/harvest/raporty/proba-iphone-TIME.*: the table (md, tsv) and the
# log.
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
out=$cache/raporty/proba-iphone-$(date +%Y%m%d-%H%M%S)
log=$out.log
started=$(date +%s)
gvfs=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/gvfs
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
if ! mountpoint -q "$gvfs"; then
    echo "Nie ma gvfs-fuse w $gvfs: uruchom w sesji pulpitu." >&2
    exit 1
fi
if ! [ -d "$cache/flatpak/repo" ]; then
    echo "Nie ma repozytorium prób $cache/flatpak/repo" >&2
    exit 1
fi
# On the bus of the session a second start only wakes the first.
if gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
    --method org.freedesktop.DBus.NameHasOwner "$app" | grep -q true; then
    echo "Harvest (Devel) już działa: zamknij go i uruchom próbę jeszcze raz." >&2
    exit 1
fi

check() { python3 -I "$here/proba-iphone.py" "$@"; }
files=afc://$udid/
dcim=$gvfs/afc:host=$udid/DCIM
gvfs_mounts() { timeout 60 gio mount -l 2> /dev/null; }
files_mounted() { gvfs_mounts | grep -qF -- "-> $files"; }
gvfs_mount() { timeout 60 gio mount "$files"; }
# gvfs-fuse has the files of a phone unmounted a moment ago only after a
# second or two.
dcim_there() {
    for _ in $(seq 60); do
        ls "$dcim" > /dev/null 2>&1 && return 0
        sleep 0.25
    done
    return 1
}
gvfs_unmount() { ! files_mounted || timeout 60 gio mount -u "$files" || true; }

rm -rf --one-file-system "$work"
mkdir -p "$work" "$(dirname "$out")"
# What is left out of all that is printed; the name comes later.
printf '%s\n' "$udid" "$serial" > "$work/ukryj"
xvfb='' immich='' ours='' filter=''
cleanup() {
    trap '' INT TERM HUP
    if [ -n "$xvfb" ]; then kill "$xvfb" 2> /dev/null || true; fi
    if [ -n "$immich" ]; then kill "$immich" 2> /dev/null || true; fi
    if [ -n "$ours" ]; then gvfs_unmount; fi
    if [ -n "$filter" ]; then
        printf '\004\n'
        exec >&3 2>&4
        wait "$filter" || true
    fi
    rm -rf --one-file-system "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP
mkfifo "$work/wyjscie"
check filtr "$log" "$work/ukryj" < "$work/wyjscie" &
filter=$!
exec 3>&1 4>&2 > "$work/wyjscie" 2>&1

echo "iPhone na USB: $udid"
if flatpak --user info "$ref" > /dev/null 2>&1; then
    flatpak --user update -y --noninteractive "$ref" > /dev/null
else
    flatpak --user remote-add --if-not-exists --no-gpg-verify harvest-test "file://$cache/flatpak/repo"
    flatpak --user install -y --noninteractive harvest-test "$ref" > /dev/null
fi
echo "Program: Flatpak $ref, $(flatpak --user info --show-commit "$ref" | cut -c1-12)"

# What tells the app of the phone: its camera or the documents of its apps.
if ! timeout 60 gio mount -li 2> /dev/null |
    grep -qiE -e "gphoto2://Apple_Inc\._[^/]*$serial" -e "afc://$udid:3/"; then
    echo 'GNOME nie pokazuje telefonu: odblokuj go, stuknij „Zaufaj”, jeśli zapyta, i uruchom jeszcze raz.' >&2
    exit 3
fi
if files_mounted; then
    echo "Pliki telefonu są już zamontowane: program ich nie zamontuje i zostaną zamontowane po próbie."
    touch "$work/zamontowane"
else
    ours=1
    if ! gvfs_mount; then
        echo 'Pliki telefonu nie dają się zamontować: odblokuj go, stuknij „Zaufaj”, jeśli zapyta, i uruchom jeszcze raz.' >&2
        exit 3
    fi
fi
gvfs_mounts | sed -n "s|^ *Mount([0-9]*): \(.*\) -> $files\$|\1|p" | head -n 1 >> "$work/ukryj"
if ! dcim_there; then
    echo "Pliki telefonu nie mają DCIM." >&2
    exit 3
fi
echo "na USB, UDID z numeru seryjnego; GNOME go pokazuje, a pliki z DCIM się montują" \
    > "$work/telefon"
check stan "$dcim" "$work/przed.json"
# The app mounts them itself.
if [ -n "$ours" ]; then gvfs_unmount; fi

pictures=$home/.var/app/$app/cache/harvest/Pictures
settings=$home/.var/app/$app/config/glib-2.0/settings
mkdir -p "$home/.config" "$home/.var/app/$app/config/gtk-4.0" "$pictures" "$settings"
printf 'XDG_PICTURES_DIR="%s"\n' "$pictures" > "$home/.config/user-dirs.dirs"
printf '%s\n' '[Settings]' 'gtk-font-name=Adwaita Sans 11' \
    'gtk-decoration-layout=:minimize,maximize,close' > "$home/.var/app/$app/config/gtk-4.0/settings.ini"
printf '%s\n' '[me/bojanowski/Harvest]' 'notify=false' 'auto-import=false' \
    'eject-after-import=false' > "$settings/keyfile"
Xvfb -displayfd 5 -screen 0 3840x2400x24 -nolisten tcp 5> "$work/display" > /dev/null 2>&1 &
xvfb=$!
python3 -I "$repo/tests/fake_immich.py" > "$work/immich" 2> /dev/null &
immich=$!
for _ in $(seq 100); do
    [ -s "$work/display" ] && [ -s "$work/immich" ] && break
    sleep 0.1
done
if ! [ -s "$work/display" ] || ! [ -s "$work/immich" ]; then
    echo "Xvfb albo atrapa Immicha nie ruszyły" >&2
    exit 1
fi
server=$(cat "$work/immich")

# trial PHASE: a start of the app. Without --nosocket=wayland flatpak would
# take the Wayland of the desktop, also with no WAYLAND_DISPLAY.
trial() {
    {
        env -u WAYLAND_DISPLAY DISPLAY=":$(cat "$work/display")" HOME="$home" \
            XDG_CONFIG_HOME="$home/.config" XDG_DATA_HOME="$home/.local/share" \
            XDG_CACHE_HOME="$home/.cache" XDG_STATE_HOME="$home/.local/state" \
            timeout --foreground 1200 flatpak run --user --nofilesystem=/run/media \
            --nofilesystem=/media --nosocket=wayland --nosocket=fallback-x11 --socket=x11 \
            --env=GDK_BACKEND=x11 --env=GTK_A11Y=none --env=GSK_RENDERER=cairo \
            --env=HARVEST_DEBUG_SIZE=1400x900 --env=HARVEST_DEBUG_KEYRING=memory \
            --env=HARVEST_DEBUG_TOUR=phone-trial --env=HARVEST_TRIAL_PHASE="$1" \
            --env=HARVEST_TOUR_IMMICH="$server" "$ref" 2>&1 ||
            echo "harvest: trial: the app of phase $1 ended with $?"
    } | check filtr "$log" "$work/ukryj" "$work/program.log"
}
echo "Próba trwa kilka minut; okno jest niewidoczne."
trial 1
# In the sandbox “Eject” leaves them mounted (D101): the app mounts them
# again at its second start.
if [ -n "$ours" ]; then gvfs_unmount; fi
trial 2
files_mounted || gvfs_mount || true
dcim_there || true
check stan "$dcim" "$work/po.json"
check ocen "$work" "$dcim" "$out" "$started" "$server"
if ! [ -s "$out.tsv" ]; then
    echo "Próba nie doszła do końca; log: $log" >&2
    exit 1
fi
echo "Tabela: $out.md, log: $log"
if cut -f2 "$out.tsv" | grep -qx 'NIE DZIAŁA'; then
    exit 1
fi
exit 0
