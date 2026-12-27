#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The tests of the keyring (src/immich/keyring.rs), each on a private
# session bus with a Secret Service in memory (tests/fake_secrets.py), with
# one that is not unlocked, one whose question never ends, and with none:
# the keyring of the person who runs them is never asked.
#
# Usage: keyring.sh CARGO [OPTION...], as for `cargo test`. Without what it
# needs it is skipped (77), but not under HARVEST_TESTS_STRICT=1, which
# `meson test` sets.
set -eu
fake=$(cd "$(dirname "$0")" && pwd)/fake_secrets.py

skip() {
    echo "$1: the keyring cannot be tested"
    [ "${HARVEST_TESTS_STRICT:-}" = 1 ] && exit 1
    exit 77
}
command -v dbus-run-session > /dev/null || skip "dbus-run-session not found"
python3 -c 'import gi; gi.require_version("Gio", "2.0")' 2> /dev/null || skip "no PyGObject"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
printf '%s\n' '<busconfig>' '  <type>session</type>' '  <listen>unix:tmpdir=/tmp</listen>' \
    '  <auth>EXTERNAL</auth>' '  <policy context="default">' \
    '    <allow send_destination="*" eavesdrop="true"/>' '    <allow eavesdrop="true"/>' \
    '    <allow own="*"/>' '  </policy>' '</busconfig>' > "$work/bus.conf"

# on_bus SERVICE TEST CARGO...: the test on a bus of its own.
on_bus() {
    service=$1 test=$2
    shift 2
    # shellcheck disable=SC2016 # the variables of the inner shell
    HARVEST_TEST_KEYRING=private dbus-run-session --config-file="$work/bus.conf" -- sh -c '
        fake=$1 service=$2 work=$3 test=$4
        shift 4
        pid=
        if [ "$service" != none ]; then
            : > "$work/ready"
            [ "$service" = open ] && set_to= || set_to=$service
            python3 -I "$fake" $set_to > "$work/ready" &
            pid=$!
            for _ in $(seq 100); do
                grep -q ready "$work/ready" && break
                sleep 0.05
            done
            grep -q ready "$work/ready" || { echo "the Secret Service did not start"; exit 1; }
        fi
        status=0
        "$@" -- --ignored --exact "immich::keyring::tests::$test" > "$work/out" 2>&1 || status=$?
        [ -z "$pid" ] || kill "$pid"
        cat "$work/out"
        grep -q "1 passed" "$work/out" || status=1
        exit $status
    ' sh "$fake" "$service" "$work" "$test" "$@"
}

cargo=$1
shift
on_bus open a_key_is_kept_for_its_server_until_it_is_forgotten "$cargo" test "$@"
on_bus locked a_keyring_that_is_not_unlocked_says_so "$cargo" test "$@"
on_bus silent a_question_that_never_ends_is_given_up "$cargo" test "$@"
on_bus none without_a_keyring_the_error_says_so "$cargo" test "$@"
