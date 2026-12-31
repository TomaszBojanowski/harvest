#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The tour of the window (src/ui/window/tour.rs) with the development
# variant in its sandbox: the test card on ramfs, the cards of the computer
# hidden, an invisible X server, a private session bus with the portals of
# tests/fake_portal.py, the portal of Flatpak and the Immich server of
# tests/fake_immich.py, and a home of its own. It uses the installation of FLATPAK_USER_DIR with the
# runtimes of FLATPAK_SYSTEM_DIR, as they are; nothing is installed.
# As in tests/tour.sh, /run/mount gets an empty file system of its own, so
# a card put in or taken out of the computer does not reach the app, and
# the time zone is Europe/Warsaw, whatever that of the computer.
#
# Usage: FLATPAK_USER_DIR=… FLATPAK_SYSTEM_DIR=… build-aux/flatpak/tour.sh WORK
# WORK is made anew: a folder not there yet, an empty one or one of an
# earlier run; any other is refused, as it may hold files of their own.
# The log is in WORK/log.
set -eu
repo=$(cd "$(dirname "$0")/../.." && pwd)
id=me.bojanowski.Harvest.Devel
: "${FLATPAK_USER_DIR:?}" "${FLATPAK_SYSTEM_DIR:?}"
export FLATPAK_USER_DIR FLATPAK_SYSTEM_DIR
WORK=${1:?usage: build-aux/flatpak/tour.sh WORK}
mark=.harvest-flatpak-tour
if [ -n "$(ls -A "$WORK" 2> /dev/null)" ] && ! [ -f "$WORK/$mark" ]; then
    echo "$WORK has files this script did not make: give a new folder" >&2
    exit 2
fi
rm -rf "$WORK"
mkdir -p "$WORK"
: > "$WORK/$mark"
settings=$WORK/home/.var/app/$id/config/gtk-4.0
mkdir -p "$WORK/home/.config" "$WORK/home/Pictures" "$settings" "$WORK/runtime"
chmod 700 "$WORK/runtime"
printf 'XDG_PICTURES_DIR="$HOME/Pictures"\n' > "$WORK/home/.config/user-dirs.dirs"
printf '%s\n' '[Settings]' 'gtk-font-name=Adwaita Sans 11' 'gtk-decoration-layout=:close' \
    > "$settings/settings.ini"
printf '%s\n' '<busconfig>' '  <type>session</type>' '  <listen>unix:tmpdir=/tmp</listen>' \
    '  <auth>EXTERNAL</auth>' '  <policy context="default">' \
    '    <allow send_destination="*" eavesdrop="true"/>' '    <allow eavesdrop="true"/>' \
    '    <allow own="*"/>' '  </policy>' "  <servicedir>$WORK/services</servicedir>" '</busconfig>' \
    > "$WORK/bus.conf"
# The decoders of the system (glycin) run in a sandbox of their own, which
# the app asks of this portal; its service of systemd is left out.
mkdir "$WORK/services"
printf '%s\n' '[D-BUS Service]' 'Name=org.freedesktop.portal.Flatpak' \
    'Exec=/usr/libexec/flatpak-portal' > "$WORK/services/org.freedesktop.portal.Flatpak.service"
Xvfb -displayfd 3 -screen 0 3840x2400x24 -nolisten tcp 3> "$WORK/display" 2> /dev/null &
xvfb=$!
python3 -I "$repo/tests/fake_immich.py" > "$WORK/immich" &
immich=$!
# A second one, on a port of its own, for a server whose address changes
# while files are uploaded (D78).
port=$(python3 -I -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
python3 -I "$repo/tests/fake_immich.py" --port "$port" > "$WORK/immich-second" &
second=$!
trap 'kill $xvfb $immich $second 2> /dev/null || true' EXIT
for _ in $(seq 100); do
    [ -s "$WORK/display" ] && [ -s "$WORK/immich" ] && [ -s "$WORK/immich-second" ] && break
    sleep 0.1
done
if ! [ -s "$WORK/display" ] || ! [ -s "$WORK/immich" ] || ! [ -s "$WORK/immich-second" ]; then
    echo "Xvfb or the Immich server did not start"
    exit 1
fi
cat > "$WORK/in-bus.sh" << 'RUN'
python3 -I "$repo/tests/fake_portal.py" > "$WORK/portal" 2>&1 & portal=$!
for _ in $(seq 100); do
    grep -q ready "$WORK/portal" && break
    sleep 0.05
done
grep -q ready "$WORK/portal" || { echo "the portal of the tests did not start"; exit 1; }
status=0
timeout 280 "$@" > "$WORK/log" 2>&1 || status=$?
kill $portal
echo "harvest: the app ended with $status" >> "$WORK/log"
exit $status
RUN
cat > "$WORK/hidden.sh" << 'HIDDEN'
. "$repo/build-aux/hide-cards.sh"
mkdir -p "/run/media/$3/TESTCARD"
mount -t ramfs TESTCARD "/run/media/$3/TESTCARD"
cp -R "$4/DCIM" "/run/media/$3/TESTCARD/"
u=$1 g=$2; shift 4
exec unshare --user --map-user="$u" --map-group="$g" "$@"
HIDDEN
export WORK repo
status=0
env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS DISPLAY=":$(cat "$WORK/display")" \
    HOME="$WORK/home" XDG_RUNTIME_DIR="$WORK/runtime" XDG_CONFIG_HOME="$WORK/home/.config" \
    XDG_DATA_HOME="$WORK/home/.local/share" XDG_CACHE_HOME="$WORK/home/.cache" \
    XDG_STATE_HOME="$WORK/home/.local/state" LC_ALL=pl_PL.UTF-8 LANGUAGE=pl \
    unshare --user --map-root-user --mount sh "$WORK/hidden.sh" \
    "$(id -u)" "$(id -g)" "$(id -un)" "$repo/tests/fixtures/karta" \
    dbus-run-session --config-file="$WORK/bus.conf" -- sh "$WORK/in-bus.sh" \
    flatpak run --user --filesystem="$repo/tests/fixtures:ro" --filesystem="$WORK/portal:ro" \
    --env=GSK_RENDERER=cairo --env=GTK_A11Y=test --env=FIXTURES="$repo/tests/fixtures" \
    --env=TZ=Europe/Warsaw \
    --env=HARVEST_DEBUG_SIZE=1210x810 --env=HARVEST_DEBUG_TOUR=1 \
    --env=HARVEST_DEBUG_FOLDERS="$repo/tests/fixtures/karta" --env=HARVEST_TOUR_CARD=TESTCARD \
    --env=HARVEST_TOUR_PORTAL="$WORK/portal" \
    --env=HARVEST_TOUR_IMMICH="$(cat "$WORK/immich")" \
    --env=HARVEST_TOUR_IMMICH_SECOND="$(cat "$WORK/immich-second")" $id || status=$?
grep "FAILED\|tour failed" "$WORK/log" || true
grep -E -- '-(WARNING|CRITICAL|ERROR) \*\*|panicked at' "$WORK/log" && status=1
grep -rlE "(good|plain|weak|wrong)-key" "$WORK/home/.var" && status=1
echo "$(grep -c 'tour: ok' "$WORK/log") checks"
grep -q '^harvest: tour done$' "$WORK/log" || { tail -n 1 "$WORK/log"; status=1; }
exit $status
