#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The tour of the window (src/ui/window/tour.rs, debug builds) on an
# invisible X server, one for every run, three runs at a time: with the
# test card of tests/fixtures/karta, which is also added as a folder, with
# no source at all, and with a large card made of copies of the test card,
# alone, which the tour scrolls through; at 1200 and 360 px, in English and
# in Polish. Fails when a check of the tour fails (also when
# something expected is missing, or something that can be clicked has no
# expectation), when the app does not finish the tour, or when GTK or GLib
# print any warning or error.
#
# The app touches neither the session nor the files of the user who runs
# the tests: it runs on a private session bus on which nothing can be
# activated (no portal, no volume monitor of GVfs), with its own home,
# runtime, configuration, data and cache folders and the settings in
# memory. The cards of the computer stay out too: in a mount namespace
# /run/media and /media get an empty file system of their own, and the test
# card is mounted in /run/media/USER as LUMIX, on ramfs (GIO does not list
# tmpfs). The app then runs as the user again, in a user namespace of its
# own.
#
# The app runs without gdb, which takes seconds to read the symbols of its
# libraries in each run. A run that ends with a signal fails, and is run
# again under gdb, up to three times, until the app crashes again: the
# stack of each of its threads and a core file go to
# ~/.cache/harvest/raporty/ (the computer may keep no core dumps), and
# their paths are printed. A crash that does not come again leaves no
# stacks; with HARVEST_TOUR_GDB=1 every run is under gdb from the start
# (build-aux/obciazenie.sh sets it). With debuginfod, a second stack with
# the symbols of the libraries is made from the core. gdb follows the
# threads without libthread_db, which loses track of the many short
# threads of GStreamer, and gets 20 s to end after the tour is done.
#
# With HARVEST_TOUR_STRESS=DATA it runs only the test of load of the tour
# (build-aux/obciazenie.sh), once: DATA/card is mounted as the card LUMIX,
# and the folders of DATA/folders, on ramfs too, are added and removed;
# HARVEST_TOUR_STRESS_AS="LANGUAGE LOCALE SIZE" sets its language and size
# ("en C.UTF-8 1210x800" by default).
#
# Usage: tour.sh BINARY. `meson test` sets GSETTINGS_SCHEMA_DIR and
# HARVEST_LOCALEDIR.
set -eu
binary=$1
fixtures=$(cd "$(dirname "$0")" && pwd)/fixtures

# Without what the tour needs it is skipped (77), but never under
# HARVEST_TESTS_STRICT=1, which `meson test` sets (PLAN.md §8).
skip() {
    echo "$1: the tour cannot run"
    [ "${HARVEST_TESTS_STRICT:-}" = 1 ] && exit 1
    exit 77
}
for tool in Xvfb dbus-run-session timeout unshare; do
    command -v "$tool" > /dev/null || skip "$tool not found"
done
unshare --user --map-root-user --mount true 2> /dev/null || skip "no user namespaces"
[ -d /run/media ] || skip "no /run/media"

work=$(mktemp -d)
# shellcheck disable=SC2154 # set in the trap
trap 'for x in "$work"/*.xvfb; do [ -f "$x" ] && kill "$(cat "$x")" 2> /dev/null; done; rm -rf "$work"' EXIT

# xvfb_start NAME: an invisible X server of its own for the run NAME, in
# $display. Xvfb writes the number of its display once it takes
# connections. Its pointer rests in the middle of the screen, outside the
# window at the top left: under a pointer at rest a tooltip would show while
# the tour scrolls the list, and GDK on X11 warns when a tooltip and the
# window are drawn in the same frame.
xvfb_start() {
    Xvfb -displayfd 3 -screen 0 3840x2400x24 -nolisten tcp 3> "$work/$1.display" \
        2> "$work/$1.xvfb-log" &
    echo $! > "$work/$1.xvfb"
    for _ in $(seq 100); do
        [ -s "$work/$1.display" ] && break
        sleep 0.1
    done
    if ! [ -s "$work/$1.display" ]; then
        echo "Xvfb did not start:"
        cat "$work/$1.xvfb-log"
        return 1
    fi
    display=:$(cat "$work/$1.display")
}

xvfb_stop() {
    kill "$(cat "$work/$1.xvfb")" 2> /dev/null || true
    rm -f "$work/$1.xvfb"
}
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

# A large card for the tour of scrolling, more rows than a list view keeps:
# 120 sessions of seven photos without EXIF, two hours apart at the times of
# their files, then 20 photos, 60 RAW+JPG pairs and 12 videos of the test
# card. The test of load has cards of its own.
large=$work/large
test=$fixtures/karta/DCIM/100TEST
if [ -z "${HARVEST_TOUR_STRESS:-}" ]; then
    mkdir -p "$large/DCIM/100TEST"
    start=$(date -d 2026-10-01T08:00:00Z +%s)
    for session in $(seq 0 119); do
        for shot in $(seq 0 6); do
            name=$large/DCIM/100TEST/P$((5000000 + session * 7 + shot)).JPG
            cp "$test/P1000004.JPG" "$name"
            touch -d "@$((start + session * 7200 + shot * 60))" "$name"
        done
    done
    for i in $(seq 100 119); do cp "$test/P1000001.JPG" "$large/DCIM/100TEST/P2000$i.JPG"; done
    for i in $(seq 100 159); do
        cp "$test/P1000002.JPG" "$large/DCIM/100TEST/P3000$i.JPG"
        cp "$test/P1000002.RW2" "$large/DCIM/100TEST/P3000$i.RW2"
    done
    for i in $(seq 100 111); do cp "$test/P1000003.MP4" "$large/DCIM/100TEST/P4000$i.MP4"; done
fi

# Run as root of a user namespace: hides the mounts of the computer, mounts
# the card CARD (when not empty) with the DCIM folder of FROM, keeping the
# times of its files with KEEP=--preserve=timestamps, and the folders of
# FOLDERS (when not empty) on ramfs in AT, then runs the rest as the user.
# shellcheck disable=SC2016 # the variables of the inner shell
namespace='
card=$1 from=$2 keep=$3 folders=$4 at=$5 uid=$6 gid=$7 user=$8
shift 8
mount -t tmpfs tmpfs /run/media
if [ -d /media ]; then mount -t tmpfs tmpfs /media; fi
if [ -n "$card" ]; then
    mkdir -p "/run/media/$user/$card"
    mount -t ramfs "$card" "/run/media/$user/$card"
    cp -R $keep "$from/DCIM" "/run/media/$user/$card/"
fi
if [ -n "$folders" ]; then
    mount -t ramfs folders "$at"
    cp -R "$folders/." "$at/"
fi
exec unshare --user --map-user="$uid" --map-group="$gid" "$@"
'

failed=0
# watch.sh LOG COMMAND...: runs COMMAND, and stops it when it has not ended
# 20 s after LOG says the tour is done.
cat > "$work/watch.sh" << 'WATCH'
log=$1
shift
"$@" &
pid=$!
done_at=
while kill -0 "$pid" 2> /dev/null; do
    if [ -z "$done_at" ] && grep -q '^harvest: tour done$' "$log"; then
        done_at=$(date +%s)
    fi
    if [ -n "$done_at" ] && [ $(($(date +%s) - done_at)) -ge 20 ]; then
        echo "harvest: still running 20 s after the tour, stopped"
        kill -KILL "$pid"
    fi
    sleep 1
done
wait "$pid"
WATCH
reports=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/raporty
gdb=
if command -v gdb > /dev/null; then
    gdb=gdb
    mkdir -p "$reports"
fi

# The commands of gdb: the app runs to its end, and gdb exits with its exit
# status; when a signal stops it, gdb says so, writes its core to CORE,
# then to TRACE the stack of the thread that got the signal and those of
# all its threads, and exits with 128 and the signal. gdb can crash itself
# on the stack of a thread: what comes before is kept.
gdb_commands() {
    printf '%s\n' \
        'set pagination off' 'set confirm off' 'set width 0' \
        'set debuginfod enabled off' 'set startup-with-shell off' \
        'set disable-randomization off' 'set print thread-events off' \
        'set print inferior-events off' 'handle SIGPIPE nostop noprint pass' \
        'run' \
        'if $_isvoid($_exitcode)' \
        '  echo harvest: the app crashed\n' \
        "  generate-core-file $2" \
        "  set logging file $1" '  set logging overwrite on' \
        '  set logging redirect on' '  set logging enabled on' \
        '  printf "signal %d, code %d\n", $_siginfo.si_signo, $_siginfo.si_code' \
        '  bt full' '  info threads' '  thread apply all bt' \
        '  set logging enabled off' \
        '  quit 128 + $_siginfo.si_signo' \
        'end' \
        'quit $_exitcode'
}

# True when gdb stopped with an error only because the threads of the app
# ended under it as the app quit: gdb could not read the registers of one,
# after the tour was done, and no signal stopped the app. Any other error
# of gdb fails the run.
gdb_lost_threads() {
    grep -q "^Couldn't read debug register: No such process\.$" "$1" &&
        [ "$(grep -c 'Error in sourced command file' "$1")" -eq 1 ] &&
        grep -q '^harvest: tour done$' "$1" &&
        ! grep -q '^harvest: the app crashed$' "$1" &&
        ! grep -Eq '^Program (received|terminated with) signal' "$1"
}

# home_folders: the folders of the home of the run, empty.
home_folders() {
    rm -rf "$home"
    # The default destination, ~/Pictures, is there as in a session.
    mkdir -p "$home/runtime" "$home/config/gtk-4.0" "$home/data" "$home/cache" "$home/state" \
        "$home/Pictures"
    chmod 700 "$home/runtime"
    # The font of a GNOME session (Adwaita Sans 11) and its buttons of the
    # window (only "close"): without a session GTK on X11 takes "Sans 10"
    # and adds the buttons to minimize and maximize.
    printf '%s\n' '[Settings]' 'gtk-font-name=Adwaita Sans 11' \
        'gtk-decoration-layout=:close' > "$home/config/gtk-4.0/settings.ini"
}

# run_app: runs the app for the run, under gdb when $debugger is set; its
# exit status in $status and its output in $home/log. False without an X
# server.
run_app() {
    home_folders
    if ! xvfb_start "$name"; then
        echo "== $name FAILED: no X server"
        : > "$work/$name.failed"
        return 1
    fi
    status=0
    run=$binary
    if [ -n "$debugger" ]; then
        stamp=$reports/tour-$name-$(date +%Y%m%d-%H%M%S)
        gdb_commands "$stamp.txt" "$stamp.core" > "$home/gdb"
        # Before the app is loaded: no scripts of its libraries, and no
        # libthread_db: gdb follows the threads as processes of the kernel.
        printf '%s\n' 'set auto-load off' 'set libthread-db-search-path /nonexistent' \
            > "$home/gdb-init"
        run="sh $work/watch.sh $home/log gdb -q -batch -ix $home/gdb-init -x $home/gdb --args $binary"
    fi
    env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS DISPLAY="$display" \
        GDK_BACKEND=x11 GSK_RENDERER=cairo GTK_A11Y=none NO_AT_BRIDGE=1 \
        ADW_DISABLE_PORTAL=1 GDK_DEBUG=no-portals GSETTINGS_BACKEND=memory \
        HOME="$home" XDG_RUNTIME_DIR="$home/runtime" XDG_CONFIG_HOME="$home/config" \
        XDG_DATA_HOME="$home/data" XDG_CACHE_HOME="$home/cache" \
        XDG_STATE_HOME="$home/state" \
        LC_ALL="$locale" LANGUAGE="$language" FIXTURES="$fixtures" \
        HARVEST_DEBUG_SIZE="$size" HARVEST_DEBUG_TOUR="$mode" \
        HARVEST_DEBUG_FOLDERS="$folders" HARVEST_TOUR_CARD="$card" \
        HARVEST_TOUR_FOLDERS="$at" \
        unshare --user --map-root-user --mount sh -c "$namespace" sh \
        "$card" "$from" "$keep" "$removed" "$at" "$(id -u)" "$(id -g)" "$(id -un)" \
        dbus-run-session --config-file="$work/bus.conf" -- \
        timeout "$limit" $run > "$home/log" 2>&1 || status=$?
    xvfb_stop "$name"
}

# crash_stacks: when gdb stopped the app at a signal, prints where the
# stacks of its threads and its core are; false otherwise.
crash_stacks() {
    grep -q '^harvest: the app crashed$' "$home/log" || return 1
    echo "== $name crashed: the stacks of its threads are in $stamp.txt"
    if [ -n "${DEBUGINFOD_URLS:-}" ]; then
        timeout 900 gdb -q -batch -iex 'set debuginfod enabled on' \
            -ex 'thread apply all bt' "$binary" "$stamp.core" \
            > "$stamp-symbols.txt" 2>&1 || true
        echo "== with the symbols of the libraries: $stamp-symbols.txt"
    fi
    core=$stamp.core
    if command -v zstd > /dev/null && zstd -q --rm "$core"; then
        core=$core.zst
    fi
    echo "== its core: $core"
}

# tour SOURCES LANGUAGE LOCALE SIZE; SOURCES is "card" (the test card and
# the same folder), "large" (the large card), "stress" (the test of load)
# or "none".
tour() {
    sources=$1 language=$2 locale=$3 size=$4
    name=$sources-$language-$size
    started=$(date +%s%N)
    home=$work/$name
    card='' folders='' from=$fixtures/karta keep=
    mode=1 removed='' at='' limit=120
    case $sources in
        card)
            card=LUMIX
            folders=$fixtures/karta
            ;;
        large)
            card=LUMIX
            from=$large
            keep=--preserve=timestamps
            ;;
        stress)
            card=LUMIX
            from=$HARVEST_TOUR_STRESS/card
            removed=$HARVEST_TOUR_STRESS/folders
            at=$work/folders
            mkdir -p "$at"
            mode=${HARVEST_TOUR_STRESS_MODE:-stress}
            limit=900
            ;;
    esac
    debugger=
    [ "${HARVEST_TOUR_GDB:-}" = 1 ] && debugger=$gdb
    run_app || return 0
    echo "== $name"
    cat "$home/log"
    crash_stacks || true
    if [ "$status" -gt 128 ] && [ -z "$debugger" ] && [ -n "$gdb" ]; then
        signalled=$status
        debugger=$gdb
        for again in 1 2 3; do
            echo "== $name ended with signal $((signalled - 128)): again under gdb, $again of 3"
            run_app || break
            cat "$home/log"
            crash_stacks && break
            [ "$again" -lt 3 ] ||
                echo "== $name did not crash again under gdb: no stacks of the crash"
        done
        status=$signalled
    fi
    if [ "$status" -eq 1 ] && [ -n "$debugger" ] && gdb_lost_threads "$home/log"; then
        echo "== $name: gdb lost the threads of the app as it quit, after the tour"
        status=0
    fi
    problems=
    [ "$status" -eq 0 ] || problems="$problems exit status $status;"
    grep -Eq -- '-(WARNING|CRITICAL|ERROR) \*\*' "$home/log" &&
        problems="$problems warnings of GTK or GLib;"
    grep -q '^harvest: tour done$' "$home/log" ||
        problems="$problems the tour did not pass;"
    if [ -n "$problems" ]; then
        # The step that failed is the one after the last printed.
        last=$(grep '^harvest: tour' "$home/log" | tail -n 1)
        echo "== $name FAILED:$problems last step of the tour: ${last:-none}"
        : > "$work/$name.failed"
    fi
    echo "$name $((($(date +%s%N) - started) / 1000000))" >> "$work/times"
}

# lane RUN...: the runs one after another, each "SOURCES LANGUAGE LOCALE
# SIZE"; its output goes to $work/lane-N.out.
lane() {
    for run in "$@"; do
        # shellcheck disable=SC2086 # four words
        tour $run
    done
}

if [ -n "${HARVEST_TOUR_STRESS:-}" ]; then
    # shellcheck disable=SC2086 # three words
    tour stress ${HARVEST_TOUR_STRESS_AS:-en C.UTF-8 1210x800}
    ls "$work"/*.failed > /dev/null 2>&1 && failed=1
    exit $failed
fi

load=$(cut -d ' ' -f 1-3 /proc/loadavg)

# The window of the mockups is 1200 px wide, the narrowest 360 px; on X11
# the shadow of the window adds 10 px. Three lanes of runs that take about
# as long: the large card at 360 px and the runs without a source; the
# large card at 1200 px and the test card at 360 px; the test card at
# 1200 px and in Polish.
polish=
if locale -a | grep -qx 'pl_PL.utf8'; then
    polish=1
else
    echo "== no Polish locale (pl_PL.UTF-8): the tour runs in English only"
    [ "${HARVEST_TESTS_STRICT:-}" = 1 ] && failed=1
fi
lane "large en C.UTF-8 370x650" "none en C.UTF-8 1210x800" \
    ${polish:+"none pl pl_PL.UTF-8 370x650"} > "$work/lane-1.out" 2>&1 &
lane "large en C.UTF-8 1210x800" "card en C.UTF-8 370x650" > "$work/lane-2.out" 2>&1 &
lane "card en C.UTF-8 1210x800" ${polish:+"card pl pl_PL.UTF-8 1210x800"} \
    ${polish:+"card pl pl_PL.UTF-8 370x650"} > "$work/lane-3.out" 2>&1 &
wait
cat "$work/lane-1.out" "$work/lane-2.out" "$work/lane-3.out"
# The milliseconds of each run, with the load of the system at the start
# of the tour, for build-aux/check.sh: a busy computer makes it slower.
times=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/pomiary/tour.tsv
mkdir -p "$(dirname "$times")"
when=$(date -Iseconds)
while read -r scenario ms; do
    printf '%s\t%s\t%s\t%s\n' "$when" "$load" "$scenario" "$ms"
done < "$work/times" >> "$times"
ls "$work"/*.failed > /dev/null 2>&1 && failed=1
exit $failed
