#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# How fast the import is, in a release build (PLAN.md 4.5):
#   a) reading the card alone;
#   b) the engine with its source in RAM (ramfs), to a folder in RAM and to
#      the disk: what it costs without a card;
#   c) the engine from the card to the disk, with pieces of 1, 4 and 8 MiB;
#      the goal is at least 90% of the speed of a).
#
# Usage: build-aux/pomiar-kopiowania.sh [CARD], where CARD is the folder a
# card is mounted at. Without it only b) runs. LIMIT_GB (default 4) says how
# much of the card to use.
#
# The card is only read, without touching its times of access, and its list
# of files and folders with both times is compared before and after: a
# change fails the measurement. The copies go to a temporary folder under
# ~/.cache/harvest/robocze, removed at the end. The result also
# goes to ~/.cache/harvest/raporty.
set -eu

measure() { # MODE SOURCE TARGET CHUNK_MIB LIMIT
    HARVEST_MEASURE=$1 HARVEST_MEASURE_SOURCE=$2 HARVEST_MEASURE_TARGET=$3 \
        HARVEST_MEASURE_CHUNK_MIB=$4 HARVEST_MEASURE_LIMIT=$5 \
        "$bin" import::tests::measure --ignored --exact --nocapture 2> /dev/null |
        sed -n 's/.*RESULT //p'
}

# RESULT is: files, bytes, seconds, MB/s.
row() { # LABEL RESULT
    echo "$2" | awk -v label="$1" '{
        printf "%-44s %5d files %7.2f GB %7.2f s %8.1f MB/s %7.2f ms/file\n",
            label, $1, $2 / 1e9, $3, $4, $3 * 1000 / $1 }'
}

copy_row() { # LABEL SOURCE TARGET CHUNK_MIB LIMIT
    rm -rf "$3"
    mkdir -p "$3"
    result=$(measure copy "$2" "$3" "$4" "$5")
    [ -n "$result" ] || {
        echo "the measurement failed: $1"
        exit 1
    }
    row "$1" "$result"
    rm -rf "$3"
}

# b), inside a namespace of its own, where a ramfs can be mounted.
if [ "${1:-}" = --ramfs ]; then
    bin=$2
    work=$3
    ram=$work/ram
    fast=$work/tmpfs
    mkdir -p "$ram" "$fast"
    mount -t ramfs none "$ram"
    # A ramfs reports no free space, which the check before an import reads.
    mount -t tmpfs -o size=4g none "$fast"
    trap 'rm -rf "$ram"/* 2> /dev/null || true; umount "$ram" "$fast"' EXIT
    all=100000000000
    mkdir "$ram/large" "$ram/small"
    for i in $(seq 125); do
        head -c 16M /dev/urandom > "$ram/large/L$i.JPG"
    done
    for i in $(seq 400); do
        head -c 1M /dev/urandom > "$ram/small/S$i.JPG"
    done
    row "b) odczyt z RAM, 4 MiB" "$(measure read "$ram/large" - 4 "$all")"
    copy_row "b) silnik RAM -> RAM, 4 MiB" "$ram/large" "$fast/out" 4 "$all"
    for chunk in 1 4 8; do
        copy_row "b) silnik RAM -> dysk, $chunk MiB" "$ram/large" "$work/out" "$chunk" "$all"
    done
    copy_row "b) silnik RAM -> dysk, 400 x 1 MiB, 4 MiB" "$ram/small" "$work/out" 4 "$all"
    exit 0
fi

cd "$(dirname "$0")/.."
card=${1:-}
limit=$((${LIMIT_GB:-4} * 1000000000))
if [ -n "$card" ] && [ ! -d "$card/DCIM" ]; then
    echo "$card has no DCIM folder"
    exit 2
fi

base=${XDG_CACHE_HOME:-$HOME/.cache}/harvest
mkdir -p "$base/robocze" "$base/raporty"
work=$(mktemp -d -p "$base/robocze" pomiar.XXXXXX)
trap 'rm -rf "$work"' EXIT
report=$base/raporty/pomiar-kopiowania-$(date +%Y%m%d-%H%M%S).txt

bin=$(cargo test --release --no-run --message-format=json 2> /dev/null | python3 -c '
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if m.get("reason") == "compiler-artifact" and m.get("profile", {}).get("test") and m.get("executable"):
        print(m["executable"])
')
[ -x "$bin" ] || {
    echo "no test binary"
    exit 1
}


# The list of FOLDER, read without a change of its times of access: the
# path, size and times of modification and access of each file and folder.
listing() {
    python3 -I - "$1" << 'LIST'
import os
import stat
import sys

NO_ATIME = os.O_RDONLY | os.O_NOATIME | os.O_CLOEXEC | os.O_DIRECTORY


def walk(folder, prefix):
    for entry in sorted(os.scandir(folder), key=lambda e: e.name):
        s = entry.stat(follow_symlinks=False)
        print(f"{prefix}{entry.name} {s.st_size} {s.st_mtime_ns} {s.st_atime_ns}")
        if stat.S_ISDIR(s.st_mode):
            inner = os.open(entry.name, NO_ATIME, dir_fd=folder)
            try:
                walk(inner, f"{prefix}{entry.name}/")
            finally:
                os.close(inner)


walk(os.open(sys.argv[1], NO_ATIME), "")
LIST
}
{
    echo "Pomiar kopiowania, $(git rev-parse --short HEAD), $(uname -r)"
    unshare -Urm "$0" --ramfs "$bin" "$work"
    if [ -n "$card" ]; then
        echo "karta: $card ($(findmnt -n -o FSTYPE -T "$card"), $(findmnt -n -o SOURCE -T "$card"))"
        before=$(listing "$card/DCIM")
        for chunk in 1 4 8; do
            result=$(measure read "$card/DCIM" - "$chunk" "$limit")
            [ -n "$result" ] || {
                echo "reading the card failed"
                exit 1
            }
            row "a) sam odczyt karty, $chunk MiB" "$result"
            eval "read_$chunk=$(echo "$result" | awk '{ print $4 }')"
        done
        for chunk in 1 4 8; do
            rm -rf "$work/out"
            mkdir -p "$work/out"
            result=$(measure copy "$card/DCIM" "$work/out" "$chunk" "$limit")
            [ -n "$result" ] || {
                echo "copying from the card failed"
                exit 1
            }
            row "c) silnik karta -> dysk, $chunk MiB" "$result"
            rm -rf "$work/out"
            speed=$(echo "$result" | awk '{ print $4 }')
            alone=
            eval "alone=\$read_$chunk"
            awk -v c="$speed" -v a="$alone" -v n="$chunk" 'BEGIN {
                printf "   %s MiB: %.1f%% szybkości samego odczytu (cel: co najmniej 90%%): %s\n",
                    n, 100 * c / a, (c >= 0.9 * a) ? "TAK" : "NIE" }'
        done
        after=$(listing "$card/DCIM")
        if [ "$before" = "$after" ]; then
            echo "lista plików karty (nazwy, rozmiary, czasy modyfikacji i dostępu) bez zmian"
        else
            echo "UWAGA: lista plików karty się zmieniła"
            : > "$work/changed"
        fi
    else
        echo "bez karty: pomiary a) i c) pominięte"
    fi
    : > "$work/finished"
} | tee "$report"
[ -e "$work/finished" ] || {
    echo "the measurement did not finish"
    exit 1
}
[ ! -e "$work/changed" ] || exit 1
echo "wynik: $report"
