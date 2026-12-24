#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Every check of the repository in one command: formatting, clippy on the
# debug and the release build with -D warnings, a release build without
# the trial on a real card and the debug hooks, meson test (the tests of
# the code and the checks of tests/) and shellcheck on the scripts when it
# is there. With --quick, for a hook before each commit: formatting, clippy
# on the debug build, cargo test and the checks of the source tree, which
# take seconds; every missing tool fails as in meson test.
#
# Before a push to main, after this: build-aux/ci-lokalnie.sh three times
# in a row, each green, the steps of CI on a computer as slow as its own.
#
# Usage: build-aux/check.sh [--quick]. The build folder is build/ in the
# source tree; it is set up with the development profile when missing.
# First it says which of the tools the tests need beyond the build are
# missing (README.md), and stops. With KADR_DIR set to a clone of Kadr, the
# code taken from Kadr is checked against it too (build-aux/kadr-drift.py).
# At the end it says the slowest run of the tour and the load of the system
# when the checks started: on a busy computer the times of the tour say
# little. It leaves out the tests on images of cards, which mount loop
# devices through udisks in the session of the user: build-aux/na-obrazach.sh
# (FAT32 and exFAT), karta-nietknieta.sh (a read changes no byte) and
# awaria-fat32.sh (a power cut, D39), each run on its own.
set -eu
cd "$(dirname "$0")/.."
load=$(cut -d ' ' -f 1-3 /proc/loadavg)

quick=
case "${1:-}" in
    --quick) quick=1 ;;
    "") ;;
    *)
        echo "usage: $0 [--quick]"
        exit 2
        ;;
esac

step() {
    printf '\n== %s\n' "$1"
}

missing=
command -v openssl > /dev/null || missing="$missing openssl"
python3 -c 'import gi; gi.require_version("Gio", "2.0")' 2> /dev/null ||
    missing="$missing PyGObject"
if [ -n "$missing" ]; then
    echo "Missing for the tests:$missing (see README.md)"
    exit 1
fi

step "Formatting"
cargo fmt --check

# As git has them: a script that cannot be run from a clone is found here,
# not by the person who runs it.
step "Modes of the scripts"
modes=$(git ls-files -s build-aux | while read -r mode _ _ file; do
    [ "$mode" != 100755 ] && [ "$(head -c 2 "$file")" = '#!' ] && echo "$file: $mode, not 100755"
    true
done)
if [ -n "$modes" ]; then
    echo "$modes"
    exit 1
fi

step "Clippy, debug"
cargo clippy --all-targets -- -D warnings

if [ -n "$quick" ]; then
    step "Tests"
    HARVEST_TESTS_STRICT=1 cargo test
    step "Checks of the source tree"
    # The same as meson test runs, from its list.
    checks=$(sed -n "s/^foreach check : \[\(.*\)\]$/\1/p" meson.build | tr -d "',")
    [ -n "$checks" ] || {
        echo "no list of the checks in meson.build"
        exit 1
    }
    for check in $checks; do
        HARVEST_TESTS_STRICT=1 python3 -I "tests/$check.py" "$PWD" > /dev/null || {
            echo "tests/$check.py failed:"
            HARVEST_TESTS_STRICT=1 python3 -I "tests/$check.py" "$PWD"
            exit 1
        }
    done
    HARVEST_TESTS_STRICT=1 sh tests/translations.sh po
    HARVEST_TESTS_STRICT=1 python3 -I build-aux/third-party-licenses.py --check "$PWD"
    exit 0
fi

step "Clippy, release"
cargo clippy --release --all-targets -- -D warnings

if [ ! -d build/meson-info ]; then
    step "Setting up build/"
    meson setup build -Dprofile=development
fi

status=0
step "No trial and no debug hook in the release build"
# The trial on a real card, the tour and the hooks HARVEST_DEBUG_* change
# what the app does by a variable of its environment: only a debug build
# has them. Without LTO, which changes no text in the program.
# Built where it is read, whatever CARGO_TARGET_DIR says.
cargo build --release --quiet --config 'profile.release.lto=false' --target-dir build/cargo
release=build/cargo/release/harvest
hooks=$(grep -a -o -e 'harvest: trial' -e 'harvest: tour' -e 'card-trial' -e 'immich-trial' \
    -e 'HARVEST_TRIAL_[A-Z_]*' -e 'HARVEST_DEBUG_[A-Z_]*' -e 'HARVEST_TOUR[A-Z_]*' \
    "$release" | sort -u | tr '\n' ' ')
if ! [ -s "$release" ]; then
    echo "no release build at $release"
    status=1
elif [ -n "$hooks" ]; then
    echo "in the release build: $hooks"
    status=1
else
    echo "none"
fi

step "Meson tests"
meson test -C build --print-errorlogs || status=1

step "Code taken from Kadr"
if [ -n "${KADR_DIR:-}" ]; then
    build-aux/kadr-drift.py "$PWD" "$KADR_DIR" || status=1
else
    echo "not compared: set KADR_DIR to a clone of Kadr"
fi

step "Scripts"
if command -v shellcheck > /dev/null; then
    shellcheck -S warning build-aux/*.sh build-aux/flatpak/*.sh tests/*.sh || status=1
else
    echo "not checked: shellcheck is missing"
fi

step "Time of the tour"
times=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/pomiary/tour.tsv
if [ -f "$times" ]; then
    last=$(tail -n 1 "$times" | cut -f 1)
    awk -F '\t' -v last="$last" '$1 == last && $4 + 0 > slowest {
            slowest = $4 + 0
            run = $3
        }
        END { if (run != "") printf "slowest run: %s, %.1f s\n", run, slowest / 1000 }' "$times"
fi
echo "load of the system at the start (1, 5, 15 min): $load"
exit $status
