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
# With KADR_DIR set to a clone of Kadr, the code taken from Kadr is checked
# against it too (build-aux/kadr-drift.py).
set -eu
cd "$(dirname "$0")/.."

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
exit $status
