#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The film of the website and its frames that stand still, made from what
# build-aux/zrzuty-sklepu.sh films with MOVIE=1: FILMS/filmSUFFIX, each frame
# the app painted (BGRA), and FILMS/filmSUFFIX.times, the time of each frame
# on the clock of the frames. The film has 30 frames a second at even
# times: each is the last frame the app painted by then, as a screen shows
# it, so the animations of GTK and libadwaita run as they ran. For each
# film, in OUT:
#
#   harvestSUFFIX.webm        from START seconds after the first frame
#                             (1.5) to TAIL seconds after the last (1.8),
#                             VP9 without sound, CRF (28); its last FADE
#                             seconds (0.5) cross into its first frame, so
#                             that it loops without a seam;
#   harvest-stillSUFFIX.webp  its first frame, the photos of the card, for a
#                             visitor who wants no motion, as its poster, by
#                             the first step of the website and at the top
#                             of the README;
#   NAMESUFFIX.webp           for each NAME=SECONDS of STILLS, its frame that
#                             many seconds after START, by the other steps:
#                             import (6.5), the import under way; upload
#                             (10), the summary while it uploads; free-space
#                             (13.2), the deletion offered.
#
# The frames that stand still have transparent corners of 15 px, as the
# screenshots; the film has none, the website rounds it. It prints how many
# frames the film has, how many the app painted, the longest time between
# two of them in an animation (frames less than 40 ms apart) and between
# two updates (less than 250 ms apart), and how many frames of the film
# repeat the one before in an animation.
#
# Usage: build-aux/animacja-strony.sh FILMS OUT
set -eu
films=$(cd "$1" && pwd)
out=$(mkdir -p "$2" && cd "$2" && pwd)
crf=${CRF:-28}
start=${START:-1.5}
tail=${TAIL:-1.8}
fade=${FADE:-0.5}
stills=${STILLS:-import=6.5 upload=10 free-space=13.2}
radius=15
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cat > "$work/frames.py" << 'PY'
import bisect
import os
import sys

# frames.py FILM START TAIL WORK NAME=SECONDS…: the frames of the film, 30 a
# second, to the standard output; the first to WORK/first.bgra and the one
# of each NAME to WORK/NAME.bgra; the size, the length and the numbers to
# WORK/numbers.
film, start, tail, work = sys.argv[1], *map(float, sys.argv[2:4]), sys.argv[4]
stills = {name: float(at) for name, at in (arg.split("=") for arg in sys.argv[5:])}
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


def frame(i):
    paint.seek(i * frame_bytes)
    return paint.read(frame_bytes)


# The animations: frames painted less than 40 ms apart.
runs, begin = [], 0
for i in range(1, len(times) + 1):
    if i == len(times) or times[i] - times[i - 1] >= 0.040:
        if i - begin > 2:
            runs.append((times[begin], times[i - 1]))
        begin = i


def moving(t):
    return any(a <= t <= b for a, b in runs)


step = 1 / 30
first_t = times[0] + start
count = int((times[-1] + tail - first_t) * 30)
used, repeats, out = None, 0, sys.stdout.buffer
for k in range(count):
    t = first_t + k * step
    i = max(0, bisect.bisect_right(times, t) - 1)
    if i == used and moving(t):
        repeats += 1
    data = frame(i)
    if k == 0:
        open(os.path.join(work, "first.bgra"), "wb").write(data)
    for name, at in stills.items():
        if abs(t - (first_t + at)) < step / 2:
            open(os.path.join(work, name + ".bgra"), "wb").write(data)
    out.write(data)
    used = i
gaps = [b - a for a, b in zip(times, times[1:]) if first_t <= a]
in_runs = max((g for g in gaps if g < 0.040), default=0)
updates = max((g for g in gaps if g < 0.25), default=0)
open(os.path.join(work, "numbers"), "w").write(
    f"{w} {h} {count} {count / 30:.2f} {len(times)} {in_runs * 1000:.0f} "
    f"{updates * 1000:.0f} {repeats}\n")
PY

# still NAME FRAME: WORK/FRAME.png with rounded corners, as OUT/NAMESUFFIX.webp.
still() {
    magick "$work/$2.png" "$work/mask.png" -alpha off -compose CopyOpacity -composite \
        -quality 90 -define webp:method=6 "$out/$1$suffix.webp"
}

for times in "$films"/film*.times; do
    film=${times%.times}
    suffix=${film##*/film}
    # shellcheck disable=SC2086 # one argument for each still
    python3 -I "$work/frames.py" "$film" "$start" "$tail" "$work" $stills > "$work/frames.bgra"
    read -r w h count duration painted in_runs updates repeats < "$work/numbers"
    names=$(for still in $stills; do printf '%s ' "${still%%=*}"; done)
    for still in first $names; do
        ffmpeg -loglevel error -y -f rawvideo -pix_fmt bgra -s "${w}x$h" -i "$work/$still.bgra" \
            "$work/$still.png"
    done
    # The last FADE seconds cross into the first frame.
    offset=$(echo "$duration $fade" | awk '{ print $1 - $2 }')
    ffmpeg -loglevel error -y -f rawvideo -pix_fmt bgra -s "${w}x$h" -r 30 -i "$work/frames.bgra" \
        -loop 1 -t "$fade" -r 30 -i "$work/first.png" \
        -filter_complex "[0:v]format=yuv420p[film];[1:v]format=yuv420p[first];[film][first]xfade=transition=fade:duration=$fade:offset=$offset" \
        -c:v libvpx-vp9 -b:v 0 -crf "$crf" -tune-content screen -row-mt 1 -deadline good \
        -cpu-used 1 -pix_fmt yuv420p -an -map_metadata -1 "$out/harvest$suffix.webm"
    magick -size "${w}x$h" xc:black -fill white \
        -draw "roundrectangle 0,0 $((w - 1)),$((h - 1)) $radius,$radius" "$work/mask.png"
    still harvest-still first
    for name in $names; do
        still "$name" "$name"
    done
    echo "$out/harvest$suffix.webm: ${w}×$h, $count frames at 30 a second ($duration s)," \
        "$(stat -c %s "$out/harvest$suffix.webm") B; $painted frames painted, at most $in_runs ms" \
        "apart in an animation and $updates ms between updates; $repeats frames repeat the" \
        "one before in an animation"
    rm -f "$work/frames.bgra"
done
