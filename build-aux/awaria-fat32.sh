#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A power cut right after a file got its final name, on a real FAT32 image
# on a loop device (D39). Each run copies a file, starts on the next one,
# and copies the image at that moment, as a disk would be left. It runs
# with the order of writing of the program, where the file must be whole,
# and without the fsync after the name, where it must not be: that shows
# the test can fail.
#
# Usage: build-aux/awaria-fat32.sh [RUNS]; 5 runs of each by default. Needs
# udisksctl, mkfs.vfat and mcopy. The mount, the loop device and the image
# are removed at the end, also after a failure.
set -eu
cd "$(dirname "$0")/.."

runs=${1:-5}
test=copy::tests::a_power_cut_after_the_name_leaves_the_file_whole
base=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/karty
mkdir -p "$base"
work=$(mktemp -d -p "$base" awaria.XXXXXX)
loop=

cleanup() {
    if [ -n "$loop" ]; then
        if findmnt -n -S "$loop" > /dev/null 2>&1; then
            timeout 15 udisksctl unmount --no-user-interaction -b "$loop" > /dev/null 2>&1 || true
        fi
        timeout 15 udisksctl loop-delete --no-user-interaction -b "$loop" > /dev/null 2>&1 ||
            echo "the loop device stays: sudo losetup -d $loop"
    fi
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

truncate -s 128M "$work/fat32.img"
mkfs.vfat -F 32 -n HPROBA "$work/fat32.img" > /dev/null
loop=$(timeout 15 udisksctl loop-setup --no-user-interaction -f "$work/fat32.img" |
    sed -n 's|.* as \(/dev/loop[0-9]*\)\.$|\1|p')
[ -n "$loop" ] || {
    echo "no loop device"
    exit 1
}
# The desktop may mount it first.
folder=
for _ in $(seq 30); do
    folder=$(findmnt -n -o TARGET -S "$loop" 2> /dev/null || true)
    [ -n "$folder" ] && break
    timeout 15 udisksctl mount --no-user-interaction -b "$loop" > /dev/null 2>&1 || true
    folder=$(findmnt -n -o TARGET -S "$loop" 2> /dev/null || true)
    [ -n "$folder" ] && break
    sleep 0.2
done
[ -n "$folder" ] || {
    echo "$loop was not mounted"
    exit 1
}
echo "FAT32 on $loop at $folder: $(findmnt -n -o OPTIONS -S "$loop")"

export HARVEST_FAT_DIR="$folder" HARVEST_FAT_IMAGE="$work/fat32.img" HARVEST_FAT_WORK="$work"
cargo test --quiet --no-run 2> /dev/null

# How many of the runs left the file whole.
whole() {
    n=0
    for _ in $(seq "$runs"); do
        if cargo test --quiet "$test" -- --ignored --exact > "$work/log" 2>&1; then
            n=$((n + 1))
        else
            grep -h 'after the power cut' "$work/log" | head -1 | sed 's/^/  /' || true
        fi
    done
    echo "$n"
}

echo "the order of the program:"
now=$(whole)
echo "$now" | tail -1 | sed "s|\$| of $runs runs left the file whole|"
echo "$now" | sed '$d'
echo "without the fsync after the name:"
old=$(HARVEST_FAT_OLD_ORDER=1 whole)
echo "$old" | tail -1 | sed "s|\$| of $runs runs left the file whole|"
echo "$old" | sed '$d'

[ "$(echo "$now" | tail -1)" = "$runs" ] && [ "$(echo "$old" | tail -1)" -lt "$runs" ]
