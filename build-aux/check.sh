#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Every check of the repository in one command: formatting, clippy on the
# debug and the release build with -D warnings, and meson test (the tests
# of the code and the checks of tests/). With --quick, for a hook before
# each commit: formatting, clippy on the debug build and cargo test.
#
# Usage: build-aux/check.sh [--quick]. The build folder is build/ in the
# source tree; it is set up with the development profile when missing.
# First it says which of the tools the tests need beyond the build are
# missing (README.md), and stops. With KADR_DIR set to a clone of Kadr, the
# code taken from Kadr is checked against it too (build-aux/kadr-drift.py).
# At the end it says the slowest run of the tour and the load of the system
# when the checks started: on a busy computer the times of the tour say
# little.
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

step "Clippy, debug"
cargo clippy --all-targets -- -D warnings

if [ -n "$quick" ]; then
    step "Tests"
    cargo test
    exit 0
fi

step "Clippy, release"
cargo clippy --release --all-targets -- -D warnings

if [ ! -d build/meson-info ]; then
    step "Setting up build/"
    meson setup build -Dprofile=development
fi

status=0
step "Meson tests"
meson test -C build --print-errorlogs || status=1

if [ -n "${KADR_DIR:-}" ]; then
    step "Code taken from Kadr"
    build-aux/kadr-drift.py "$PWD" "$KADR_DIR" || status=1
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
