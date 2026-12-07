#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The film of the website and its frames that stand still, made from the
# films of build-aux/zrzuty-sklepu.sh with MOVIE=1 (FILMS/filmSUFFIX.mkv, the
# window on the X server, ten frames a second), as the pictures of the
# website are made from its screenshots (build-aux/zrzuty-strony.sh): the
# window alone, without the edge of 5 px that it has on an X server without
# a compositor. For each film, in OUT:
#
#   harvestSUFFIX.webm        the run from the window without a card to the
#                             deletion from the card, its last frame held for
#                             HOLD seconds (1.5), VP9 without sound, CRF (28);
#   harvest-stillSUFFIX.webp  its frame at STILL seconds (the summary with
#                             the upload), for a visitor who wants no motion;
#   importSUFFIX.webp         its frame at IMPORT seconds (the import under
#                             way), the step of the copying.
#
# STILL and IMPORT count from the first frame with the window. All are
# 1200 × 800. The frames that stand still have transparent corners of 15
# px, as the screenshots; the film has none, the website rounds it. A film:
# animated WebP of the same run left blocks of an older frame on the flat
# background in its lossy kinds and took 2.8 MB lossless, VP9 takes under
# 400 kB.
#
# Usage: build-aux/animacja-strony.sh FILMS OUT
set -eu
films=$(cd "$1" && pwd)
out=$(mkdir -p "$2" && cd "$2" && pwd)
crf=${CRF:-28}
hold=${HOLD:-1.5}
still=${STILL:-10.2}
import=${IMPORT:-6.3}
edge=5
radius=15
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# frame FILM SECONDS PNG: the screen at SECONDS.
frame() {
    ffmpeg -loglevel error -y -ss "$2" -i "$1" -frames:v 1 "$3"
}

for film in "$films"/film*.mkv; do
    name=$(basename "$film" .mkv)
    suffix=${name#film}
    # The window, from the middle of the film: what is not black.
    frame "$film" 10 "$work/middle.png"
    # shellcheck disable=SC2046 # four numbers
    set -- $(magick "$work/middle.png" -fuzz 2% -trim \
        -format '%w %h %[fx:page.x] %[fx:page.y]' info:)
    w=$(($1 - 2 * edge)) h=$(($2 - 2 * edge)) x=$(($3 + edge)) y=$(($4 + edge))
    geometry=${w}x$h+$x+$y
    # Its first and last frames: the window shown.
    ffmpeg -loglevel error -i "$film" -vf "crop=$w:$h:$x:$y" "$work/f%04d.png"
    first='' last=''
    for f in "$work"/f*.png; do
        n=$(basename "$f" .png)
        n=${n#f}
        if magick "$f" -format '%[fx:mean > 0.05]' info: | grep -q 1; then
            [ -n "$first" ] || first=$n
            last=$n
        fi
    done
    [ -n "$first" ] || {
        echo "$film: no window"
        exit 1
    }
    start=$(echo "$first" | awk '{ printf "%.1f", ($1 - 1) / 10 }')
    end=$(echo "$last" | awk '{ printf "%.1f", ($1 - 1) / 10 }')
    magick -size "${w}x$h" xc:black -fill white \
        -draw "roundrectangle 0,0 $((w - 1)),$((h - 1)) $radius,$radius" "$work/mask.png"
    ffmpeg -loglevel error -y -ss "$start" -to "$end" -i "$film" \
        -vf "crop=$w:$h:$x:$y,tpad=stop_mode=clone:stop_duration=$hold" \
        -c:v libvpx-vp9 -b:v 0 -crf "$crf" -tune-content screen -row-mt 1 -deadline good \
        -cpu-used 1 -pix_fmt yuv420p -an -map_metadata -1 "$out/harvest$suffix.webm"
    for pair in "harvest-still $still" "import $import"; do
        # shellcheck disable=SC2086 # a name and a number
        set -- $pair
        frame "$film" "$(echo "$start $2" | awk '{ print $1 + $2 }')" "$work/still.png"
        magick "$work/still.png" -crop "$geometry" +repage "$work/mask.png" -alpha off \
            -compose CopyOpacity -composite -quality 90 -define webp:method=6 "$out/$1$suffix.webp"
    done
    echo "$out/harvest$suffix.webm: $(stat -c %s "$out/harvest$suffix.webm") B," \
        "$start–$end s of the film"
    rm -f "$work"/f*.png
done
