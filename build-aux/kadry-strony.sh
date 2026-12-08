#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The four frames of the steps of the website, from the photos in FOLDER:
# build-aux/zrzuty-sklepu.sh records four runs with MOVIE=1, in the light
# and the dark style, in English and in Polish, with its layout of the days
# (new photos of a day at the top of the list, above one imported already);
# each run is filmSUFFIX, every frame the app painted (BGRA), and
# filmSUFFIX.times, the time of each frame on the clock of the frames, in
# ~/.cache/harvest/robocze/kadry, removed at the end. Each frame is the last
# one the app painted by its time, counted on a grid of 30 a second from
# START seconds after the first frame (1.5), as a screen shows it. In OUT,
# by build-aux/zrzuty-strony.sh, the window as the screenshots of the
# website have it, 1400 px wide, with transparent corners:
#
#   harvest-stillSUFFIX.webp  its first frame, the photos of the card, by
#                             the first step of the website and at the top
#                             of the README;
#   NAMESUFFIX.webp           for each NAME=SECONDS of STILLS, its frame that
#                             many seconds after START, by the other steps:
#                             import (6.5), the import under way; upload
#                             (10), the summary while it uploads; free-space
#                             (13.2), the deletion offered.
#
# Usage: build-aux/kadry-strony.sh FOLDER OUT (OUT is website/animation)
set -eu
photos=$(cd "$1" && pwd)
out=$(mkdir -p "$2" && cd "$2" && pwd)
start=${START:-1.5}
stills=${STILLS:-import=6.5 upload=10 free-space=13.2}
work=$(mktemp -d)
films=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/robocze/kadry
trap 'rm -rf "$work" "$films"' EXIT
rm -rf "$films"
for ui in "" pl; do
    for style in "" dark; do
        MOVIE=1 STYLE=$style UI=$ui sh "$(dirname "$0")/zrzuty-sklepu.sh" "$photos" "$films"
    done
done

cat > "$work/frames.py" << 'PY'
import bisect
import os
import sys

# frames.py FILM START WORK NAME=SECONDS…: the first frame to
# WORK/harvest-still.bgra and the frame of each NAME to WORK/NAME.bgra, each
# the last painted by its time on a grid of 30 a second; the size to
# WORK/size.
film, start, work = sys.argv[1], float(sys.argv[2]), sys.argv[3]
stills = [("harvest-still", 0.0)] + [
    (name, float(at)) for name, at in (arg.split("=") for arg in sys.argv[4:])
]
times, size = [], None
for line in open(film + ".times"):
    t, w, h = map(int, line.split())
    times.append(t / 1e6)
    size = size or (w, h)
    if (w, h) != size:
        sys.exit(f"{film}: frames of two sizes")
w, h = size
frame_bytes = w * h * 4
paint = open(film, "rb")
first_t = times[0] + start
for name, at in stills:
    t = first_t + round(at * 30) * (1 / 30)
    i = max(0, bisect.bisect_right(times, t) - 1)
    paint.seek(i * frame_bytes)
    open(os.path.join(work, name + ".bgra"), "wb").write(paint.read(frame_bytes))
open(os.path.join(work, "size"), "w").write(f"{w} {h}\n")
PY

for times in "$films"/film*.times; do
    film=${times%.times}
    suffix=${film##*/film}
    # shellcheck disable=SC2086 # one argument for each still
    python3 -I "$work/frames.py" "$film" "$start" "$work" $stills
    read -r w h < "$work/size"
    # The frames, with a transparent margin as a screenshot has its shadow,
    # so that zrzuty-strony.sh finds the window in them.
    rm -rf "$work/stills"
    mkdir "$work/stills"
    for name in harvest-still $(for still in $stills; do printf '%s ' "${still%%=*}"; done); do
        magick -size "${w}x$h" -depth 8 "BGRA:$work/$name.bgra" -bordercolor none -border 10 \
            "$work/stills/$name$suffix.png"
    done
    sh "$(dirname "$0")/zrzuty-strony.sh" "$work/stills" "$out" > /dev/null
    echo "$out: the frames of the steps$suffix"
done
