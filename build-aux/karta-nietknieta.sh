#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Reading a source changes no byte of it (PLAN.md 8). The test card goes on
# a FAT32 image with access dates in the past, which a plain read would
# update. After a whole pass (the scan, every thumbnail with the video and
# a RAW through Exiv2, the import) the image must be the same, byte for
# byte; the same is first checked for mounting and unmounting alone, and
# last for an import with the card pulled out half way and put back, on
# FAT32 and then on exFAT, the file system of cards over 32 GB.
# Only the author runs it, by hand: an image with DCIM mounted through udisks
# in a session makes the desktop start the Harvest installed there.
#
# Usage: build-aux/karta-nietknieta.sh. Needs udisksctl, PyGObject,
# mkfs.vfat and mkfs.exfat. The mount, the loop device and the image are
# removed at the end, also after a failure. The system asks for the password
# for the loop devices (build-aux/loop-devices.sh).
set -eu
# Run without a terminal, by a tool or another script, it stops at once:
# it would mount an image with DCIM in the session of the author.
[ -t 0 ] || { echo "only by hand, in a terminal" >&2; exit 1; }
cd "$(dirname "$0")/.."

test=import::card_test::a_whole_pass_over_a_card
pulled=import::card_test::a_card_pulled_out_and_put_back
base=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/karty
mkdir -p "$base"
work=$(mktemp -d -p "$base" nietknieta.XXXXXX)
image=$work/karta.img
loop=
. build-aux/loop-devices.sh

# Lets go of the loop device of the image, unmounted first.
let_go() {
    if [ -n "$loop" ]; then
        if findmnt -n -S "$loop" > /dev/null 2>&1; then
            timeout 15 udisksctl unmount --no-user-interaction -b "$loop" > /dev/null 2>&1 || true
        fi
        timeout 15 udisksctl loop-delete --no-user-interaction -b "$loop" > /dev/null 2>&1 ||
            echo "the loop device stays: sudo losetup -d $loop"
        loop=
    fi
}

cleanup() {
    let_go
    loop_end
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

mounted() {
    findmnt -n -o TARGET -S "$loop" 2> /dev/null || true
}

mount_card() {
    for _ in $(seq 30); do
        folder=$(mounted)
        [ -n "$folder" ] && return 0
        timeout 15 udisksctl mount --no-user-interaction -b "$loop" > /dev/null 2>&1 || true
        folder=$(mounted)
        [ -n "$folder" ] && return 0
        sleep 0.2
    done
    echo "$loop was not mounted"
    exit 1
}

unmount_card() {
    sync
    timeout 15 udisksctl unmount --no-user-interaction -b "$loop" > /dev/null
    for _ in $(seq 30); do
        [ -z "$(mounted)" ] && return 0
        sleep 0.2
    done
    echo "$loop was not unmounted"
    exit 1
}

# A RAW that the program does not read itself: a TIFF with a JPEG preview,
# which goes through Exiv2.
make_dng() {
    magick -size 640x480 gradient:navy-orange -quality 85 -strip "$work/preview.jpg"
    python3 -I - "$work/preview.jpg" "$1" << 'PY'
import struct
import sys

jpeg = open(sys.argv[1], "rb").read()
date, model = b"2026:10:25 10:20:00\0", b"TEST-DNG\0"
entries = 6
exif = 8 + 2 + 12 * entries + 4
model_at = exif + 2 + 12 + 4
date_at = model_at + len(model)
jpeg_at = date_at + len(date)
def entry(tag, kind, count, value):
    return struct.pack("<HHII", tag, kind, count, value)
data = b"II*\0" + struct.pack("<IH", 8, entries)
data += entry(0x0100, 4, 1, 640) + entry(0x0101, 4, 1, 480)
data += entry(0x0110, 2, len(model), model_at)
data += entry(0x0201, 4, 1, jpeg_at) + entry(0x0202, 4, 1, len(jpeg))
data += entry(0x8769, 4, 1, exif) + struct.pack("<I", 0)
data += struct.pack("<H", 1) + entry(0x9003, 2, len(date), date_at) + struct.pack("<I", 0)
open(sys.argv[2], "wb").write(data + model + date + jpeg)
PY
}

# A new image of the test card on the file system FS (vfat or exfat), its
# loop device in $loop, unmounted, and a copy of it in before.img.
new_card() {
    let_go
    rm -f "$image"
    truncate -s 64M "$image"
    case $1 in
        vfat) mkfs.vfat -F 32 -n HARVESTTEST "$image" > /dev/null ;;
        exfat) mkfs.exfat -L HARVESTTEST "$image" > /dev/null ;;
    esac
    loop_setup "$image" || exit 1
    mount_card
    mkdir -p "$folder/DCIM"
    cp -r tests/fixtures/karta/DCIM/100TEST "$folder/DCIM/"
    make_dng "$folder/DCIM/100TEST/P1000005.DNG"
    find "$folder/DCIM" -type f -exec touch -a -d 2026-01-01 {} +
    unmount_card
    cp "$image" "$work/before.img"
}

# The card pulled out in the middle of an import and put back: the import
# finishes, and the card is still the same.
pull_out() {
    mount_card
    rm -rf "$work/pull"
    mkdir "$work/pull"
    if ! HARVEST_CARD=$folder HARVEST_CARD_WORK=$work/pull HARVEST_CARD_DEVICE=$loop \
        cargo test --quiet "$pulled" -- --ignored --exact --nocapture > "$work/log" 2>&1 ||
        ! grep -q "1 passed" "$work/log"; then
        tail -20 "$work/log"
        echo "$1: the import of a card pulled out failed"
        exit 1
    fi
    sed -n "s/.*PULLED /$1: the card pulled out /p" "$work/log"
    unmount_card
    if cmp -s "$image" "$work/before.img"; then
        echo "$1: after pulling it out and finishing the import, the image is the same"
    else
        echo "$1: pulling it out CHANGED $(cmp -l "$image" "$work/before.img" | wc -l) bytes of the image"
        exit 1
    fi
}

new_card vfat

mount_card
unmount_card
if ! cmp -s "$image" "$work/before.img"; then
    echo "mounting and unmounting alone changes the image: the test cannot tell"
    exit 1
fi
echo "mounting and unmounting alone: the image is the same"

mount_card
files=$(find "$folder/DCIM" -type f | wc -l)
mkdir "$work/pass"
if ! HARVEST_CARD=$folder HARVEST_CARD_WORK=$work/pass \
    cargo test --quiet "$test" -- --ignored --exact > "$work/log" 2>&1 ||
    ! grep -q "1 passed" "$work/log"; then
    tail -20 "$work/log"
    echo "the pass over the card failed"
    exit 1
fi
unmount_card

if cmp -s "$image" "$work/before.img"; then
    echo "a whole pass over $files files: SHA-256 $(sha256sum < "$image" | cut -c1-16)… before and after, the image is the same"
else
    echo "a whole pass over $files files CHANGED $(cmp -l "$image" "$work/before.img" | wc -l) bytes of the image"
    exit 1
fi

pull_out FAT32
new_card exfat
pull_out exFAT
