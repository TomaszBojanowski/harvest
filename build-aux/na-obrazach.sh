#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The tests that need the file system of a card (their names end with
# `on_an_image`), each on a fresh image of FAT32 and of exFAT in
# ~/.cache/harvest/karty, on a loop device, without root. After each the
# image is unmounted and checked with fsck -n. No other card is mounted,
# read or written: only what this script mounted is given to a test.
# Only the author runs it, by hand: an image with DCIM mounted through udisks
# in a session makes the desktop start the Harvest installed there.
#
# Usage: build-aux/na-obrazach.sh [TEST...], all of them by default. Needs
# udisksctl, PyGObject, mkfs.vfat, mkfs.exfat and their fsck. The mount, the
# loop device and the image are removed at the end, also after a failure.
# The system asks for the password before the first image, and again only
# when the tests take more than five minutes.
set -eu
# Run without a terminal, by a tool or another script, it stops at once:
# it would mount an image with DCIM in the session of the author.
[ -t 0 ] || { echo "only by hand, in a terminal" >&2; exit 1; }
cd "$(dirname "$0")/.."

base=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/karty
mkdir -p "$base"
work=$(mktemp -d -p "$base" obrazy.XXXXXX)
loop=
. build-aux/loop-devices.sh

unmount() {
    [ -n "$loop" ] || return 0
    if findmnt -n -S "$loop" > /dev/null 2>&1; then
        timeout 30 udisksctl unmount --no-user-interaction -b "$loop" > /dev/null 2>&1 || true
    fi
    # One that the kernel takes away with the mount is gone by now.
    timeout 15 udisksctl loop-delete --no-user-interaction -b "$loop" > /dev/null 2>&1 || true
    loop=
}
trap 'unmount; loop_end; rm -rf "$work"' EXIT
trap 'exit 130' INT TERM

# mount IMAGE OPTIONS: sets $loop and $folder.
mount_image() {
    loop_setup "$1" || exit 1
    folder=
    for _ in $(seq 50); do
        folder=$(findmnt -n -o TARGET -S "$loop" 2> /dev/null || true)
        [ -n "$folder" ] && break
        timeout 15 udisksctl mount --no-user-interaction -b "$loop" > /dev/null 2>&1 || true
        sleep 0.1
    done
    [ -n "$folder" ] || { echo "$loop was not mounted"; exit 1; }
}

cargo test --quiet --no-run
tests=${*:-$(cargo test --quiet -- --list --ignored on_an_image 2> /dev/null | sed -n 's/: test$//p')}
[ -n "$tests" ] || { echo "no test"; exit 1; }
failed=0
for test in $tests; do
    for kind in fat32 exfat; do
        image=$work/$kind.img
        rm -f "$image"
        truncate -s 300M "$image"
        case $kind in
            fat32) mkfs.vfat -F 32 -n HPROBA "$image" > /dev/null ;;
            exfat) mkfs.exfat -L HPROBA "$image" > /dev/null ;;
        esac
        mount_image "$image"
        status=0
        HARVEST_TEST_CARD=$folder HARVEST_TEST_CARD_IS=$kind HARVEST_TEST_CARD_DEVICE=$loop \
            timeout 120 cargo test --quiet "$test" -- --ignored --exact > "$work/log" 2>&1 || status=$?
        unmount
        case $kind in
            fat32) fsck.vfat -n "$image" > "$work/fsck" 2>&1 || status=1 ;;
            exfat) fsck.exfat -n "$image" > "$work/fsck" 2>&1 || status=1 ;;
        esac
        grep -q "1 passed" "$work/log" || status=1
        if [ "$status" -eq 0 ]; then
            echo "ok $kind ${test##*::}: $(tail -n 1 "$work/fsck")"
        else
            echo "FAILED $kind $test"
            cat "$work/log" "$work/fsck"
            failed=1
        fi
    done
done
exit $failed
