#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Imports the test card by hand, in the development profile, with nothing
# of the person running it involved: its settings, database, thumbnails and
# pictures folder stay as they are, and the cards in the computer are out
# of sight. The window opens on a copy of the test card, and the import
# goes to a temporary folder. When the window closes, the copies are
# compared with the card and everything temporary is removed.
#
# Usage: build-aux/proba-importu.sh
set -eu
cd "$(dirname "$0")/.."

ninja -C build > /dev/null
base=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/robocze
mkdir -p "$base"
work=$(mktemp -d -p "$base" proba-importu.XXXXXX)
trap 'rm -rf "$work"' EXIT

mkdir -p "$work/karta/DCIM" "$work/config/glib-2.0/settings" "$work/config/gtk-4.0" \
    "$work/data" "$work/cache" "$work/import"
cp -r tests/fixtures/karta/DCIM/100TEST "$work/karta/DCIM/"
chmod -R u+w "$work/karta"
printf '[me/bojanowski/Harvest]\ndestination-folder=%s\n' "'$work/import'" \
    > "$work/config/glib-2.0/settings/keyfile"
font=$(gsettings get org.gnome.desktop.interface font-name 2> /dev/null | tr -d "'") || font=
printf '[Settings]\ngtk-font-name=%s\n' "${font:-Adwaita Sans 11}" \
    > "$work/config/gtk-4.0/settings.ini"
case $(gsettings get org.gnome.desktop.interface color-scheme 2> /dev/null) in
    *dark*) scheme=prefer-dark ;;
    *) scheme=prefer-light ;;
esac
(cd tests/fixtures/karta/DCIM/100TEST && sha1sum -- *) | sort > "$work/card.sums"
# A bus of its own: another Harvest may be running on the one of the session.
printf '%s\n' '<busconfig>' '  <type>session</type>' '  <listen>unix:tmpdir=/tmp</listen>' \
    '  <auth>EXTERNAL</auth>' '  <policy context="default">' \
    '    <allow send_destination="*" eavesdrop="true"/>' '    <allow eavesdrop="true"/>' \
    '    <allow own="*"/>' '  </policy>' '</busconfig>' > "$work/bus.conf"

echo "karta testowa: $work/karta"
echo "import trafi do: $work/import"
echo "po imporcie zamknij okno; kopie zostaną porównane z kartą"

status=0
(
    cd build
    env ADW_DEBUG_COLOR_SCHEME="$scheme" ADW_DISABLE_PORTAL=1 GDK_DEBUG=no-portals \
        GSETTINGS_BACKEND=keyfile GSETTINGS_SCHEMA_DIR="$PWD/data" \
        HARVEST_LOCALEDIR="$PWD/po" HARVEST_DEBUG_FOLDERS="$work/karta" \
        XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache" \
        unshare --user --map-root-user --mount sh -c '
            uid=$1 gid=$2
            shift 2
            mount -t tmpfs tmpfs /run/media
            exec unshare --user --map-user="$uid" --map-group="$gid" "$@"' \
        sh "$(id -u)" "$(id -g)" dbus-run-session --config-file="$work/bus.conf" -- ./src/harvest
) || status=$?

python3 -I - "$work/card.sums" "$work/karta/DCIM/100TEST" "$work/import" << 'PY'
import hashlib
import os
import sys

sums, card, copies = sys.argv[1:]
found = {}
for folder, _, names in os.walk(copies):
    for name in names:
        path = os.path.join(folder, name)
        with open(path, "rb") as f:
            found.setdefault(hashlib.sha1(f.read()).hexdigest(), []).append(path)
wanted = [line.split(maxsplit=1) for line in open(sums)]
same = 0
for digest, name in wanted:
    name = name.strip()
    time = os.stat(os.path.join(card, name)).st_mtime_ns
    if any(os.stat(p).st_mtime_ns == time for p in found.get(digest, [])):
        same += 1
    else:
        print(f"  brak zgodnej kopii: {name}")
print(f"{same} z {len(wanted)} plików karty ma kopię o tej samej sumie SHA-1 i czasie")
for path in sorted(p for paths in found.values() for p in paths):
    print(" ", os.path.relpath(path, copies))
PY
exit "$status"
