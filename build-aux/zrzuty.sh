#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Screenshots of every view at 1200×800 and 360×640, in the light and the
# dark style, to compare with docs/makiety/: the Import view at 1200×800
# also side by side with mockups 01 (light) and 06 (dark). They go to
# ~/.cache/harvest/zrzuty/<commit>/, outside the repository.
#
# Usage: build-aux/zrzuty.sh [FOLDER]: FOLDER is shown as a source (a copy
# of a card, for instance). Needs the debug build of build/ (the
# screenshots are a debug hook) and ImageMagick for the comparisons.
# HARVEST_DEBUG_SCREENSHOT_DELAY sets how long the app runs first.
set -eu
cd "$(dirname "$0")/.."

commit=$(git rev-parse --short HEAD)
[ -z "$(git status --porcelain)" ] || commit="$commit-zmiany"
out=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/zrzuty/$commit
mkdir -p "$out"

# The app gets folders of its own: the thumbnails and the settings of the
# person running it stay as they are.
# Only the names of the folders of the user (Obrazy, Pictures) come along.
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
mkdir -p "$home/config"
dirs=${XDG_CONFIG_HOME:-$HOME/.config}/user-dirs.dirs
[ -f "$dirs" ] && cp "$dirs" "$home/config/"
export XDG_CACHE_HOME="$home/cache" XDG_CONFIG_HOME="$home/config" GSETTINGS_BACKEND=memory
export HARVEST_DEBUG_SCREENSHOT_DELAY="${HARVEST_DEBUG_SCREENSHOT_DELAY:-4}"
[ $# -gt 0 ] && export HARVEST_DEBUG_FOLDERS="$1"

ninja -C build > /dev/null

# The window is sometimes caught empty while a page changes: it tries again.
shot() {
    for _ in 1 2 3 4 5; do
        if HARVEST_DEBUG_VIEW=$1 HARVEST_DEBUG_SIZE=$2 ADW_DEBUG_COLOR_SCHEME=$3 \
            HARVEST_DEBUG_SCREENSHOT="$4" meson devenv -C build ./src/harvest 2>&1 \
            | grep -q "screenshot saved"; then
            echo "$4"
            return 0
        fi
    done
    echo "no screenshot: $4"
    return 1
}

for view in import rename log; do
    for size in 1200x800 360x640; do
        shot "$view" "$size" prefer-light "$out/$view-$size-jasny.png"
        shot "$view" "$size" prefer-dark "$out/$view-$size-ciemny.png"
    done
done

if command -v magick > /dev/null; then
    for pair in "jasny 01-okno-glowne" "ciemny 06-okno-glowne-ciemny"; do
        set -- $pair
        magick "$out/import-1200x800-$1.png" -resize 1200x \
            "docs/makiety/$2.png" -resize 1200x +append "$out/makieta-$1.png"
        echo "$out/makieta-$1.png"
    done
else
    echo "magick not found: no comparison with the mockups"
fi
