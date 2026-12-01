#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Gives a folder to the app through the document portal of the session bus
# it finds, which must be a private one, and prints its path there.
#
# Usage: document_portal.py FOLDER

import os
import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

# Reuse an entry, keep it, a folder.
FLAGS = 1 | 2 | 8
NAME = "org.freedesktop.portal.Documents"

bus = Gio.bus_get_sync(Gio.BusType.SESSION)
folder = sys.argv[1]
fds = Gio.UnixFDList()
index = fds.append(os.open(folder, os.O_PATH | os.O_CLOEXEC))
rights = ["read", "write", "grant-permissions"]
arguments = GLib.Variant("(ahusas)", ([index], FLAGS, "me.bojanowski.Harvest.Devel", rights))
answer, _ = bus.call_with_unix_fd_list_sync(
    NAME, "/org/freedesktop/portal/documents", NAME, "AddFull", arguments,
    None, Gio.DBusCallFlags.NONE, -1, fds, None,
)
document = answer.unpack()[0][0]
print(f"{os.environ['XDG_RUNTIME_DIR']}/doc/{document}/{os.path.basename(folder)}")
