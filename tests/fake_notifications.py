#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The notifications of a desktop for the tour: it prints "ready" once it has
# the name, then the title and the text of each notification, or "closed"
# when one is taken back. It serves on the session bus it finds, which must
# be a private one.
#
# Usage: fake_notifications.py

import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

NAME = "org.freedesktop.Notifications"
XML = """
<node>
  <interface name="org.freedesktop.Notifications">
    <method name="GetCapabilities"><arg type="as" direction="out"/></method>
    <method name="Notify"><arg type="s" direction="in"/><arg type="u" direction="in"/>
      <arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/>
      <arg type="as" direction="in"/><arg type="a{sv}" direction="in"/>
      <arg type="i" direction="in"/><arg type="u" direction="out"/></method>
    <method name="CloseNotification"><arg type="u" direction="in"/></method>
    <method name="GetServerInformation"><arg type="s" direction="out"/>
      <arg type="s" direction="out"/><arg type="s" direction="out"/>
      <arg type="s" direction="out"/></method>
  </interface>
</node>
"""


def called(_connection, _sender, _path, _interface, method, arguments, invocation):
    answer = None
    if method == "GetCapabilities":
        answer = GLib.Variant("(as)", (["body", "persistence"],))
    elif method == "GetServerInformation":
        answer = GLib.Variant("(ssss)", ("fake", "Harvest", "1", "1.2"))
    elif method == "Notify":
        _app, _replaces, _icon, title, body, _actions, _hints, _expire = arguments.unpack()
        print(f"{title}: {body}", flush=True)
        answer = GLib.Variant("(u)", (1,))
    else:
        print("closed", flush=True)
    invocation.return_value(answer)


def acquired(connection, _name):
    info = Gio.DBusNodeInfo.new_for_xml(XML).interfaces[0]
    connection.register_object("/org/freedesktop/Notifications", info, called, None, None)


Gio.bus_own_name(
    Gio.BusType.SESSION,
    NAME,
    Gio.BusNameOwnerFlags.NONE,
    acquired,
    lambda *_: print("ready", flush=True),
    lambda *_: sys.exit(f"the name {NAME} is taken"),
)
GLib.MainLoop().run()
