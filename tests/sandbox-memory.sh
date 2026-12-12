#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The copies that a sandbox would keep only in its memory (src/copy/sys.rs):
# the root of a Flatpak is an empty file system in memory, and a folder the
# sandbox has no access to is on it, takes files and is gone with the app.
# The tests named `…_of_a_sandbox` run in a namespace of mounts whose root
# is such a one, with the folders of the computer mounted in it and those of
# the tests in none of them. Without user namespaces it is skipped (77), but
# not under HARVEST_TESTS_STRICT=1, which `meson test` sets.
#
# Usage: sandbox-memory.sh CARGO [OPTIONS], as for `cargo test`.
set -eu
if ! unshare --user --map-root-user --mount true 2> /dev/null; then
    echo "no user namespaces: the memory of a sandbox cannot be tested"
    [ "${HARVEST_TESTS_STRICT:-}" = 1 ] && exit 1
    exit 77
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/root"
cargo=$1
shift
status=0
# shellcheck disable=SC2016 # the variables of the inner shell
unshare --user --map-root-user --mount sh -c '
    set -eu
    root=$1 here=$2
    shift 2
    mount -t tmpfs tmpfs "$root"
    for entry in /*; do
        if [ -L "$entry" ]; then
            cp -P "$entry" "$root$entry"
        elif [ -d "$entry" ]; then
            mkdir "$root$entry"
            mount --rbind "$entry" "$root$entry"
        fi
    done
    mkdir "$root/memory"
    exec chroot "$root" /usr/bin/env -C "$here" TMPDIR=/memory "$@"
' sh "$work/root" "$PWD" "$cargo" test "$@" -- --ignored of_a_sandbox > "$work/out" 2>&1 || status=$?
cat "$work/out"
grep -q "3 passed" "$work/out" || status=1
exit $status
