#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Screenshots of the three views at 1200×800 and 360×640, in the light and the
# dark style, to compare with docs/makiety/: the Import view at 1200×800
# also side by side with mockups 01 (light) and 06 (dark). They go to
# ~/.cache/harvest/zrzuty/<commit>/, outside the repository.
#
# The app runs on an invisible X server, as in the tour: a window of the
# desktop that is not drawn (a locked screen) gets no frames, and its
# transitions stop half way. It has a private session bus, the font of a
# GNOME session and the buttons of the window of this desktop, and, as in
# the tour, a namespace of mounts of its own with /run/media, /media and
# /run/mount empty: no card of the computer shows.
#
# Usage: build-aux/zrzuty.sh [FOLDER]: FOLDER is shown as a source (a copy
# of a card, for instance). Needs the debug build of build/ (the
# screenshots are a debug hook), Xvfb and dbus-run-session, and
# ImageMagick for the comparisons. HARVEST_DEBUG_SCREENSHOT_DELAY sets how
# long the app runs first.
set -eu
cd "$(dirname "$0")/.."

commit=$(git rev-parse --short HEAD)
[ -z "$(git status --porcelain)" ] || commit="$commit-zmiany"
out=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/zrzuty/$commit
mkdir -p "$out"

# The app gets a home and folders of its own: the pictures folder, the
# database, the thumbnails and the settings of the person running it stay
# as they are, unread. Only the names of the folders under the home of that
# person (Obrazy, Pictures) come along, and stand under the home of the app.
home=$(mktemp -d)
xvfb=
trap '[ -z "$xvfb" ] || kill "$xvfb" || true; rm -rf "$home"' EXIT
mkdir -p "$home/home" "$home/config/gtk-4.0" "$home/runtime"
chmod 700 "$home/runtime"
dirs=${XDG_CONFIG_HOME:-$HOME/.config}/user-dirs.dirs
if [ -f "$dirs" ]; then
    # shellcheck disable=SC2016 # the text of the file, not a variable
    grep '^XDG_[A-Z]*_DIR="\$HOME/' "$dirs" > "$home/config/user-dirs.dirs" || true
fi
layout=$(gsettings get org.gnome.desktop.wm.preferences button-layout 2> /dev/null |
    tr -d "'" | sed 's/^appmenu//') || layout=
printf '%s\n' '[Settings]' 'gtk-font-name=Adwaita Sans 11' \
    "gtk-decoration-layout=${layout:-:close}" > "$home/config/gtk-4.0/settings.ini"
printf '%s\n' '<busconfig>' '  <type>session</type>' '  <listen>unix:tmpdir=/tmp</listen>' \
    '  <auth>EXTERNAL</auth>' '  <policy context="default">' \
    '    <allow send_destination="*" eavesdrop="true"/>' '    <allow eavesdrop="true"/>' \
    '    <allow own="*"/>' '  </policy>' '</busconfig>' > "$home/bus.conf"
export XDG_CACHE_HOME="$home/cache" XDG_CONFIG_HOME="$home/config" GSETTINGS_BACKEND=memory
export XDG_DATA_HOME="$home/data" XDG_STATE_HOME="$home/state"
export XDG_RUNTIME_DIR="$home/runtime" GDK_BACKEND=x11 ADW_DISABLE_PORTAL=1 GDK_DEBUG=no-portals
unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS

# Xvfb writes the number of its display once it takes connections.
Xvfb -displayfd 3 -screen 0 1920x1200x24 -nolisten tcp 3> "$home/display" 2> "$home/xvfb.log" &
xvfb=$!
for _ in $(seq 100); do
    [ -s "$home/display" ] && break
    sleep 0.1
done
if ! [ -s "$home/display" ]; then
    echo "Xvfb did not start:"
    cat "$home/xvfb.log"
    exit 1
fi
DISPLAY=":$(cat "$home/display")"
export DISPLAY
export HARVEST_DEBUG_SCREENSHOT_DELAY="${HARVEST_DEBUG_SCREENSHOT_DELAY:-4}"
[ $# -gt 0 ] && export HARVEST_DEBUG_FOLDERS="$1"

ninja -C build > /dev/null

# The window is sometimes caught empty while a page changes: it tries again.
shot() {
    for _ in 1 2 3 4 5; do
        # shellcheck disable=SC2016 # the variables of the inner shell
        # The home of the app only: ninja and cargo above keep that of the person.
        if HOME="$home/home" HARVEST_DEBUG_VIEW=$1 HARVEST_DEBUG_SIZE=$2 ADW_DEBUG_COLOR_SCHEME=$3 \
            HARVEST_DEBUG_SCREENSHOT="$4" unshare --user --map-root-user --mount sh -c '
                . ./build-aux/hide-cards.sh
                exec unshare --user --map-user="$1" --map-group="$2" \
                    dbus-run-session --config-file="$3" -- meson devenv -C build ./src/harvest' \
            sh "$(id -u)" "$(id -g)" "$home/bus.conf" 2>&1 | grep -q "screenshot saved"; then
            echo "$4"
            return 0
        fi
    done
    echo "no screenshot: $4"
    return 1
}

# On X11 the shadow of the window adds 10 px to its size.
for view in import rename log; do
    for size in 1200x800 360x640; do
        x11=$(echo "$size" | awk -Fx '{ print $1 + 10 "x" $2 + 10 }')
        shot "$view" "$x11" prefer-light "$out/$view-$size-jasny.png"
        shot "$view" "$x11" prefer-dark "$out/$view-$size-ciemny.png"
    done
done

if command -v magick > /dev/null; then
    for pair in "jasny 01-okno-glowne" "ciemny 06-okno-glowne-ciemny"; do
        # shellcheck disable=SC2086 # two words, split on purpose
        set -- $pair
        magick "$out/import-1200x800-$1.png" -resize 1200x \
            "docs/makiety/$2.png" -resize 1200x +append "$out/makieta-$1.png"
        echo "$out/makieta-$1.png"
    done
else
    echo "magick not found: no comparison with the mockups"
fi
