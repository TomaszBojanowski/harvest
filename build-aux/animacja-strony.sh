#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The film of the website and its frames that stand still, from the photos
# in FOLDER: build-aux/zrzuty-sklepu.sh films four runs with MOVIE=1, in the
# light and the dark style, in English and in Polish, with its layout for
# the film (a day of new photos at the top of the list, above one imported
# already); each is filmSUFFIX, every frame the app painted (BGRA), and
# filmSUFFIX.times, the time of each frame on the clock of the frames, in
# ~/.cache/harvest/robocze/animacja, removed at the end. The film has 30
# frames a second at even times: each is the last frame the app painted by
# then, as a screen shows it, so the animations of GTK and libadwaita run as
# they ran. For each film, in OUT, the window as the screenshots of the
# website have it (build-aux/zrzuty-strony.sh): without the edge of 5 px
# that a window has on an X server without a compositor, 1400 px wide (the
# film 930 px high, the frames 929):
#
#   harvestSUFFIX.webm        from START seconds after the first frame
#                             (1.5) to TAIL seconds after the last (1.8),
#                             VP9 without sound, CRF (28), in BT.709 with
#                             the sRGB curve and full range, as it says;
#                             its last FADE seconds (0.5) cross into its
#                             first frame, so that it loops without a seam;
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
# The frames that stand still are made by build-aux/zrzuty-strony.sh, with
# its transparent corners; the film has none, the website rounds it as it
# rounds them. It prints how many
# frames the film has, how many the app painted, the longest time between
# two of them in an animation (frames less than 40 ms apart) and between
# two updates (less than 250 ms apart), and how many frames of the film
# repeat the one before in an animation.
#
# Usage: build-aux/animacja-strony.sh FOLDER OUT (OUT is website/animation)
set -eu
photos=$(cd "$1" && pwd)
out=$(mkdir -p "$2" && cd "$2" && pwd)
crf=${CRF:-28}
start=${START:-1.5}
tail=${TAIL:-1.8}
fade=${FADE:-0.5}
stills=${STILLS:-import=6.5 upload=10 free-space=13.2}
edge=5
site=1400
work=$(mktemp -d)
films=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/robocze/animacja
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

for times in "$films"/film*.times; do
    film=${times%.times}
    suffix=${film##*/film}
    # shellcheck disable=SC2086 # one argument for each still
    python3 -I "$work/frames.py" "$film" "$start" "$tail" "$work" $stills > "$work/frames.bgra"
    read -r w h count duration painted in_runs updates repeats < "$work/numbers"
    names=$(for still in $stills; do printf '%s ' "${still%%=*}"; done)
    # The frames, with a transparent margin as a screenshot has its shadow,
    # so that zrzuty-strony.sh finds the window in them.
    rm -rf "$work/stills"
    mkdir "$work/stills"
    magick -size "${w}x$h" -depth 8 "BGRA:$work/first.bgra" -bordercolor none -border 10 \
        "$work/stills/harvest-still$suffix.png"
    for name in $names; do
        magick -size "${w}x$h" -depth 8 "BGRA:$work/$name.bgra" -bordercolor none -border 10 \
            "$work/stills/$name$suffix.png"
    done
    sh "$(dirname "$0")/zrzuty-strony.sh" "$work/stills" "$out" > /dev/null
    # The window without its edge, as large as the screenshots (its height
    # even, for the halved chroma), in BT.709 by zimg: swscale gives the
    # chroma of a grey one step low in full range. The last FADE seconds
    # cross into the first frame.
    fw=$((w - 2 * edge)) fh=$((h - 2 * edge))
    site_h=$(((site * fh + fw) / (2 * fw) * 2))
    window="crop=$fw:$fh:$edge:$edge,scale=$site:$site_h:flags=lanczos,format=gbrp,zscale=min=gbr:m=709:rin=full:r=full:pin=709:p=709:tin=iec61966-2-1:t=iec61966-2-1,format=yuv420p"
    offset=$(echo "$duration $fade" | awk '{ print $1 - $2 }')
    ffmpeg -loglevel error -y -f rawvideo -pix_fmt bgra -s "${w}x$h" -r 30 -i "$work/frames.bgra" \
        -stream_loop -1 -t "$fade" -f rawvideo -pix_fmt bgra -s "${w}x$h" -r 30 -i "$work/first.bgra" \
        -filter_complex "[0:v]${window}[film];[1:v]${window}[first];[film][first]xfade=transition=fade:duration=$fade:offset=$offset" \
        -c:v libvpx-vp9 -b:v 0 -crf "$crf" -tune-content screen -row-mt 1 -deadline good \
        -cpu-used 1 -pix_fmt yuv420p -colorspace bt709 -color_primaries bt709 \
        -color_trc iec61966-2-1 -color_range pc -an -map_metadata -1 "$out/harvest$suffix.webm"
    echo "$out/harvest$suffix.webm: ${site}×$site_h, $count frames at 30 a second ($duration s)," \
        "$(stat -c %s "$out/harvest$suffix.webm") B; $painted frames painted, at most $in_runs ms" \
        "apart in an animation and $updates ms between updates; $repeats frames repeat the" \
        "one before in an animation"
    rm -f "$work/frames.bgra"
done
