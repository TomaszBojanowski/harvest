# SPDX-License-Identifier: GPL-3.0-or-later
# shellcheck shell=sh disable=SC2034,SC2154 # $loop and $work are of that script
#
# Read with "." by a script that puts the image of a card on a loop device
# through udisks, without root; $work is its folder of temporary files.
# The system asks for a password for it, and keeps the consent for five
# minutes for the process that asked: one process asks for all the images,
# as udisksctl would ask for the password for each.
loop_process=

# loop_setup IMAGE: sets $loop to its loop device; fails, and has said why,
# when there is none.
loop_setup() {
    if [ -z "$loop_process" ]; then
        python3 -c "import gi" || return 1
        mkfifo "$work/images" "$work/loops"
        python3 -I -c '
import os
import sys

from gi.repository import Gio, GLib

udisks = Gio.bus_get_sync(Gio.BusType.SYSTEM)
for image in sys.stdin:
    file = os.open(image.rstrip("\n"), os.O_RDWR)
    try:
        # No limit of time: the password is being typed.
        answer, _ = udisks.call_with_unix_fd_list_sync(
            "org.freedesktop.UDisks2", "/org/freedesktop/UDisks2/Manager",
            "org.freedesktop.UDisks2.Manager", "LoopSetup",
            GLib.Variant("(ha{sv})", (0, {})), GLib.VariantType("(o)"),
            Gio.DBusCallFlags.NONE, GLib.MAXINT32,
            Gio.UnixFDList.new_from_array([file]))
    except GLib.Error as error:
        name = Gio.DBusError.get_remote_error(error) or ""
        if ".NotAuthorized" in name:
            sys.exit("stopped: without the password the system sets up no loop device "
                     "for the image of a card")
        sys.exit(f"no loop device: {error.message}")
    print("/dev/" + os.path.basename(answer.unpack()[0]), flush=True)
' < "$work/images" > "$work/loops" &
        loop_process=$!
        exec 3> "$work/images" 4< "$work/loops"
    fi
    echo "$1" >&3
    read -r loop <&4
}

# To be called at the end: no question stays open after the script.
loop_end() {
    [ -z "$loop_process" ] || kill "$loop_process" 2> /dev/null || true
}
