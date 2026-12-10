#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A test of load, run on demand and not by `meson test`: a folder is
# removed from the list while the thumbnail threads make the thumbnails of
# its files, 50 times in a run (`stress` in src/ui/window/tour.rs), in
# nine variants, each run with another MALLOC_PERTURB_:
#   a) videos, decoded as GStreamer chooses (vah264dec with VA-API);
#   b) videos, decoded in software (vah264dec ranked NONE);
#   c) JPEG photos instead of videos;
#   d) as the run card-pl-370x650 of the tour: in Polish, 370 px,
#      the card and each folder with the files of the test card;
#   e) an import of a large card (240 files) stopped and resumed at random
#      moments until it is done, four times a run, into a folder in memory,
#      after which every copy is compared with the card;
#   f) looking through the photos on disk (D49) while the files of 25
#      folders are removed, copied, renamed and made longer at random and
#      the large card is imported meanwhile, three times a run; each time
#      a quiet pass then leaves the photos on disk as the files are, with
#      the sums of the copies, and the card recognized;
#   g) an upload to an Immich server of the tests (tests/fake_immich.py)
#      while the large card is imported again and the photos on disk are
#      looked through, three times a run: the upload is paused, its server
#      changed and "Upload Now" used at random; it waits for the import, and
#      in the end the server has every copy, in its album;
#   h) the files of an import deleted from the image of a card, FAT32 and
#      exFAT in turn, three times a run, stopped and gone on with at random
#      moments while they are uploaded and the photos on disk are looked
#      through; in the end the card has none of them but what is not of the
#      import, every copy is as the file was, the server has each, and
#      fsck -n finds nothing. The image is in ~/.cache/harvest/karty, on a
#      loop device, without root (udisksctl).
#   i) 2000 files made of the large card in the cache of the run are
#      renamed and the rename undone, three times a run, while they are
#      looked through (D49), which waits for the rename; in the end every
#      file has its old name and contents, and the photos on disk are the
#      files.
# The files are copies of the test card of tests/fixtures: in a), b) and c)
# a card of 40 and 50 folders of 40, on ramfs in a private namespace
# (tests/tour.sh), so no card or folder of the computer takes part. A run
# that crashes leaves the stacks of its threads in ~/.cache/harvest/raporty/
# (tests/tour.sh, with gdb), with its log; a variant stops at its first
# crash, the others still run. At the end, a table: variant, runs, crashes,
# other failures, time.
#
# Only the author runs h), by hand: an image with DCIM mounted through
# udisks in a session makes the desktop start the Harvest installed there.
#
# Usage: build-aux/obciazenie.sh [RUNS] [VARIANTS], 20 runs of
# "a b c d e f g i" by default, with the debug build of build/.
set -eu
cd "$(dirname "$0")/.."
runs=${1:-20}
variants=${2:-a b c d e f g i}
binary=$PWD/build/src/harvest
if ! [ -x "$binary" ]; then
    echo "no $binary: build it with ninja -C build"
    exit 1
fi
command -v gdb > /dev/null || echo "no gdb: a crash leaves no stacks"
reports=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/raporty
mkdir -p "$reports"
work=$(mktemp -d)
image=
loop=

# The image of a card: card_mount KIND FROM sets $image, $loop and $point,
# and card_unmount takes it away. The loop device goes before its image:
# UDisks lets a user remove only one whose image it finds.
card_mount() {
    cards=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/karty
    mkdir -p "$cards"
    image=$(mktemp -p "$cards" obciazenie.XXXXXX)
    truncate -s 300M "$image"
    case $1 in
        fat32) mkfs.vfat -F 32 -n HPROBA "$image" > /dev/null ;;
        exfat) mkfs.exfat -L HPROBA "$image" > /dev/null ;;
    esac
    loop=$(udisksctl loop-setup --no-user-interaction -f "$image" |
        sed -n 's|.* as \(/dev/loop[0-9]*\)\.$|\1|p')
    [ -n "$loop" ] || return 1
    point=
    for _ in $(seq 50); do
        point=$(findmnt -n -o TARGET -S "$loop" 2> /dev/null || true)
        [ -n "$point" ] && break
        udisksctl mount --no-user-interaction -b "$loop" > /dev/null 2>&1 || true
        sleep 0.1
    done
    [ -n "$point" ] || return 1
    cp -R --preserve=timestamps "$2/DCIM" "$point/"
}

card_unmount() {
    if [ -n "$loop" ]; then
        for _ in $(seq 20); do
            findmnt -n -S "$loop" > /dev/null 2>&1 || break
            udisksctl unmount --no-user-interaction -b "$loop" > /dev/null 2>&1 || sleep 0.2
        done
        udisksctl loop-delete --no-user-interaction -b "$loop" > /dev/null 2>&1 || true
        loop=
    fi
}
trap 'card_unmount; [ -z "$image" ] || rm -f "$image"; rm -rf "$work"' EXIT
trap 'exit 130' INT TERM
test=tests/fixtures/karta/DCIM/100TEST

# data KIND FILE EXTENSION: in $work/KIND, a card of 40 copies of FILE and
# 50 folders of 40 copies each.
data() {
    card=$work/$1/card/DCIM/100TEST
    mkdir -p "$card" "$work/$1/folders/z10"
    for i in $(seq 100 139); do
        cp "$test/$2" "$card/P1000$i.$3"
        cp "$test/$2" "$work/$1/folders/z10/P1000$i.$3"
    done
    for f in $(seq 11 59); do
        cp -R "$work/$1/folders/z10" "$work/$1/folders/z$f"
    done
}
data video P1000003.MP4 MP4
data jpeg P1000001.JPG JPG
# The test card, as the card and as each folder.
mkdir -p "$work/same/card" "$work/same/folders"
cp -R tests/fixtures/karta/DCIM "$work/same/card/"
for f in $(seq 10 59); do
    cp -R tests/fixtures/karta "$work/same/folders/z$f"
done

# A large card, each file with content of its own.
mkdir -p "$work/large/card/DCIM/100TEST" "$work/large/folders"
for i in $(seq 100 339); do
    file=$work/large/card/DCIM/100TEST/P1000$i.JPG
    cp "$test/P1000001.JPG" "$file"
    chmod u+w "$file"
    head -c 100000 /dev/urandom >> "$file"
done

# FAT keeps even seconds.
touch -d @1760000000 "$work"/large/card/DCIM/100TEST/*

# The large card, and 25 folders of photos and videos on disk.
mkdir -p "$work/disk/folders"
ln -s ../large/card "$work/disk/card"
for f in $(seq 10 29); do
    cp -R "$work/jpeg/folders/z10" "$work/disk/folders/z$f"
done
for f in $(seq 30 34); do
    cp -R "$work/video/folders/z10" "$work/disk/folders/z$f"
done

table=
failed=
for variant in $variants; do
    kind=video rank='' as="en C.UTF-8 1210x800" stress_mode=stress delay=0 seconds=0
    case $variant in
        b) rank=vah264dec:NONE ;;
        c) kind=jpeg ;;
        d)
            kind=same
            as="pl pl_PL.UTF-8 370x650"
            ;;
        e)
            kind=large
            stress_mode=stress-import
            ;;
        f)
            kind=disk
            stress_mode=stress-disk
            # A pass of a thousand files takes 2 s, not a blink.
            delay=2
            ;;
        g)
            kind=disk
            stress_mode=stress-upload
            delay=2
            # The upload of the card takes 5 s.
            seconds=0.02
            ;;
        h)
            # Without a terminal, by a tool or another script, it stops:
            # it would mount an image with DCIM in the session of the author.
            [ -t 0 ] || { echo "h only by hand, in a terminal" >&2; exit 1; }
            kind=disk
            stress_mode=stress-delete
            delay=2
            seconds=0.02
            ;;
        i)
            kind=disk
            stress_mode=stress-rename
            delay=2
            ;;
    esac
    done_runs=0 crashes=0 others=0
    started=$(date +%s)
    for run in $(seq "$runs"); do
        log=$work/$variant-$run.log
        perturb=$(($(od -An -N1 -tu1 /dev/urandom) % 254 + 1))
        echo "== $variant: run $run, MALLOC_PERTURB_=$perturb"
        status=0
        card=
        if [ "$variant" = h ]; then
            card_kind=fat32
            [ $((run % 2)) -eq 1 ] || card_kind=exfat
            if ! card_mount $card_kind "$work/large/card"; then
                echo "no image of a card: udisksctl, mkfs.vfat and mkfs.exfat are needed"
                exit 1
            fi
            card=$point
        fi
        env ${rank:+GST_PLUGIN_FEATURE_RANK=$rank} MALLOC_PERTURB_="$perturb" \
            HARVEST_TOUR_STRESS="$work/$kind" HARVEST_TOUR_STRESS_AS="$as" \
            HARVEST_TOUR_STRESS_MODE="$stress_mode" HARVEST_TOUR_STRESS_CARD="$card" \
            HARVEST_DEBUG_BROWSE_DELAY="$delay" HARVEST_TOUR_IMMICH_SECONDS="$seconds" \
            GSETTINGS_SCHEMA_DIR="$PWD/build/data" HARVEST_LOCALEDIR="$PWD/build/po" \
            tests/tour.sh "$binary" > "$log" 2>&1 || status=$?
        if [ "$variant" = h ]; then
            card_unmount
            case $card_kind in
                fat32) fsck.vfat -n "$image" > "$work/fsck" 2>&1 || status=1 ;;
                exfat) fsck.exfat -n "$image" > "$work/fsck" 2>&1 || status=1 ;;
            esac
            echo "== fsck $card_kind: $(tail -n 1 "$work/fsck")"
            grep -o 'deletion [0-9]*: Some([0-9]*) stops' "$log" || true
            cat "$work/fsck" >> "$log"
            rm -f "$image"
            image=
        fi
        done_runs=$((done_runs + 1))
        stamp=$reports/obciazenie-$variant-$(date +%Y%m%d-%H%M%S)
        if grep -q 'crashed: the stacks' "$log"; then
            crashes=$((crashes + 1))
            failed=1
            cp "$log" "$stamp.log"
            grep '^== ' "$log"
            echo "== its log: $stamp.log"
            break
        elif [ "$status" -ne 0 ]; then
            others=$((others + 1))
            failed=1
            cp "$log" "$stamp.log"
            grep '^== .*FAILED' "$log" || true
            echo "== its log: $stamp.log"
        fi
    done
    took=$(($(date +%s) - started))
    table="$table$variant $done_runs $crashes $others ${took}s
"
done

echo
echo "variant runs crashes failures time"
printf '%s' "$table"
# A crash or a failure in any run fails the test.
[ -z "$failed" ]
