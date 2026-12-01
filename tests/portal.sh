#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The folders of the portal (src/portal.rs) with a document portal of its
# own: on a private session bus, with its mount in a runtime folder of its
# own, never with that of the person who runs it. Without
# xdg-document-portal or FUSE the test is skipped (77), but not under
# HARVEST_TESTS_STRICT=1, which `meson test` sets.
#
# Usage: portal.sh CARGO [OPTIONS]

set -eu
skip() {
    echo "$1"
    [ "${HARVEST_TESTS_STRICT:-}" = 1 ] && exit 1
    exit 77
}
here=$(cd "$(dirname "$0")" && pwd)
portal=/usr/libexec/xdg-document-portal
store=/usr/libexec/xdg-permission-store
for tool in "$portal" "$store" /dev/fuse; do
    [ -e "$tool" ] || skip "no $tool"
done
for tool in fusermount3 mountpoint dbus-run-session; do
    command -v "$tool" > /dev/null || skip "no $tool"
done
work=$(mktemp -d)
trap 'fusermount3 -uz "$work/runtime/doc" 2> /dev/null || true; rm -rf "$work"' EXIT
mkdir -p "$work/runtime" "$work/home/Zdjęcia z NAS-a"
chmod 700 "$work/runtime"
printf '%s\n' \
    '<busconfig>' \
    '  <type>session</type>' \
    '  <listen>unix:tmpdir=/tmp</listen>' \
    '  <auth>EXTERNAL</auth>' \
    '  <policy context="default">' \
    '    <allow send_destination="*" eavesdrop="true"/>' \
    '    <allow eavesdrop="true"/>' \
    '    <allow own="*"/>' \
    '  </policy>' \
    '</busconfig>' > "$work/bus.conf"
cat > "$work/in-bus.sh" << 'RUN'
"$store" & stores=$!
"$portal" & portals=$!
for _ in $(seq 100); do
    mountpoint -q "$XDG_RUNTIME_DIR/doc" && break
    sleep 0.1
done
HARVEST_TEST_PORTAL_FOLDER=$(python3 -I "$here/document_portal.py" "$HARVEST_TEST_FOLDER")
export HARVEST_TEST_PORTAL_FOLDER
status=0
"$@" || status=$?
kill "$portals" "$stores"
exit $status
RUN
HARVEST_TEST_FOLDER=$work/home/Zdjęcia\ z\ NAS-a
export HARVEST_TEST_FOLDER store portal here
cargo=$1
shift
status=0
XDG_RUNTIME_DIR="$work/runtime" XDG_DATA_HOME="$work/data" \
    dbus-run-session --config-file="$work/bus.conf" -- sh "$work/in-bus.sh" \
    "$cargo" test "$@" -- --ignored portal::tests > "$work/out" 2>&1 || status=$?
cat "$work/out"
grep -q "1 passed" "$work/out" || status=1
exit $status
