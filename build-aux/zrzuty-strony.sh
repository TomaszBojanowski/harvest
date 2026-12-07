#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The pictures of the website and the README, made from the screenshots of
# a release as Baseboard makes its own (build-aux/window-screenshots.py
# there): each NAME.png in SHOTS is the window with its shadow, as
# build-aux/zrzuty-sklepu.sh saves it for the metainfo. Of it, NAME.webp is
# the window alone, 1400 px wide, with transparent corners of 15 px at
# scale 1 and without the edge of 5 px that a window has on an X server
# without a compositor (a line, a light band and the border of the
# window), so that the window has one edge, the one the website draws
# with its shadow. For card and card-dark, readme/NAME.webp is the same at
# the size of the window (1190 × 790), without loss, for the README, which
# shows it 800 px wide.
#
# Usage: build-aux/zrzuty-strony.sh SHOTS [OUT]
#   OUT  where to write (default: SHOTS)
set -eu
shots=$(cd "$1" && pwd)
out=$(mkdir -p "${2:-$1}" && cd "${2:-$1}" && pwd)
edge=5
radius=15
site=1400
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# rounded WINDOW WIDTH HEIGHT RADIUS4 OPTIONS... FILE: the window resized
# to WIDTH × HEIGHT with transparent corners, drawn four times as large
# (RADIUS4 is the radius there) and averaged down, so that the curve is
# smooth and nothing lights up outside it.
rounded() {
    from=$1 to_w=$2 to_h=$3 r=$4; shift 4
    magick -size "$((to_w * 4))x$((to_h * 4))" xc:black +antialias -fill white \
        -draw "roundrectangle 0,0 $((to_w * 4 - 1)),$((to_h * 4 - 1)) $r,$r" \
        -filter Box -resize "${to_w}x$to_h!" "$work/mask.png"
    magick "$from" -filter Lanczos -resize "${to_w}x$to_h!" "$work/mask.png" \
        -alpha off -compose CopyOpacity -composite "$@"
}

found=no
for png in "$shots"/*.png; do
    [ -e "$png" ] || continue
    found=yes
    name=$(basename "$png" .png)
    # The window is where the picture is opaque; its edge goes.
    box=$(magick "$png" -alpha extract -threshold 99.9% -format %@ info:)
    magick "$png" -crop "$box" +repage -shave "${edge}x$edge" -alpha off "$work/window.png"
    w=$(magick identify -format %w "$work/window.png")
    h=$(magick identify -format %h "$work/window.png")
    rounded "$work/window.png" "$site" $(((site * h * 2 + w) / (2 * w))) \
        $(((radius * 4 * site * 2 + w) / (2 * w))) \
        -quality 90 -define webp:method=6 "$out/$name.webp"
    echo "$out/$name.webp"
    case $name in
        card | card-dark)
            mkdir -p "$out/readme"
            rounded "$work/window.png" "$w" "$h" $((radius * 4)) \
                -define webp:lossless=true -define webp:method=6 "$out/readme/$name.webp"
            echo "$out/readme/$name.webp"
            ;;
    esac
done
[ "$found" = yes ] || { echo "$shots: no PNG" >&2; exit 1; }
