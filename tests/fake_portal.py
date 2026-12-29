#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The portals the app uses in a sandbox, for build-aux/flatpak/tour.sh. It
# serves on the session bus it finds, which must be a private one, prints
# "ready" once it has the name, then what it was asked. The secret is one of
# this run, and a folder chooser is dismissed. The network is not metered
# and the system does not save power. With "silent" the secret never comes,
# as when the keyring of the system asks and nobody answers.
#
# Usage: fake_portal.py [silent]

import os
import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

SECRET = os.urandom(64)
SILENT = sys.argv[1:] == ["silent"]
XML = """
<node>
  <interface name="org.freedesktop.portal.Secret">
    <method name="RetrieveSecret">
      <arg type="h" direction="in"/>
      <arg type="a{sv}" direction="in"/>
      <arg type="o" direction="out"/></method>
    <property name="version" type="u" access="read"/>
  </interface>
  <interface name="org.freedesktop.portal.Notification">
    <method name="AddNotification">
      <arg type="s" direction="in"/>
      <arg type="a{sv}" direction="in"/></method>
    <method name="RemoveNotification"><arg type="s" direction="in"/></method>
    <property name="version" type="u" access="read"/>
    <property name="SupportedOptions" type="a{sv}" access="read"/>
  </interface>
  <interface name="org.freedesktop.portal.OpenURI">
    <method name="OpenURI">
      <arg type="s" direction="in"/>
      <arg type="s" direction="in"/>
      <arg type="a{sv}" direction="in"/>
      <arg type="o" direction="out"/></method>
    <method name="OpenFile">
      <arg type="s" direction="in"/>
      <arg type="h" direction="in"/>
      <arg type="a{sv}" direction="in"/>
      <arg type="o" direction="out"/></method>
    <method name="OpenDirectory">
      <arg type="s" direction="in"/>
      <arg type="h" direction="in"/>
      <arg type="a{sv}" direction="in"/>
      <arg type="o" direction="out"/></method>
    <property name="version" type="u" access="read"/>
  </interface>
  <interface name="org.freedesktop.portal.FileChooser">
    <method name="OpenFile">
      <arg type="s" direction="in"/>
      <arg type="s" direction="in"/>
      <arg type="a{sv}" direction="in"/>
      <arg type="o" direction="out"/></method>
    <property name="version" type="u" access="read"/>
  </interface>
  <interface name="org.freedesktop.portal.Settings">
    <method name="ReadAll">
      <arg type="as" direction="in"/>
      <arg type="a{sa{sv}}" direction="out"/></method>
    <method name="Read">
      <arg type="s" direction="in"/>
      <arg type="s" direction="in"/>
      <arg type="v" direction="out"/></method>
    <method name="ReadOne">
      <arg type="s" direction="in"/>
      <arg type="s" direction="in"/>
      <arg type="v" direction="out"/></method>
    <property name="version" type="u" access="read"/>
  </interface>
  <interface name="org.freedesktop.portal.NetworkMonitor">
    <method name="GetAvailable"><arg type="b" direction="out"/></method>
    <method name="GetMetered"><arg type="b" direction="out"/></method>
    <method name="GetConnectivity"><arg type="u" direction="out"/></method>
    <method name="GetStatus"><arg type="a{sv}" direction="out"/></method>
    <method name="CanReach">
      <arg type="s" direction="in"/>
      <arg type="u" direction="in"/>
      <arg type="b" direction="out"/></method>
    <property name="version" type="u" access="read"/>
  </interface>
  <interface name="org.freedesktop.portal.Inhibit">
    <method name="Inhibit">
      <arg type="s" direction="in"/>
      <arg type="u" direction="in"/>
      <arg type="a{sv}" direction="in"/>
      <arg type="o" direction="out"/></method>
    <method name="CreateMonitor">
      <arg type="s" direction="in"/>
      <arg type="a{sv}" direction="in"/>
      <arg type="o" direction="out"/></method>
    <method name="QueryEndResponse"><arg type="o" direction="in"/></method>
    <property name="version" type="u" access="read"/>
  </interface>
  <interface name="org.freedesktop.portal.PowerProfileMonitor">
    <property name="version" type="u" access="read"/>
    <property name="power-saver-enabled" type="b" access="read"/>
  </interface>
  <interface name="org.freedesktop.portal.Request"><method name="Close"/>
    <signal name="Response"><arg type="u"/><arg type="a{sv}"/></signal></interface>
</node>"""
NODE = Gio.DBusNodeInfo.new_for_xml(XML)
PATH = "/org/freedesktop/portal/desktop"
said = lambda *a: print(*a, flush=True)
serial = 0


def respond(connection, sender, token, response=0, results=None):
    path = f"{PATH}/request/{sender[1:].replace('.', '_')}/{token}"
    def later():
        answer = GLib.Variant("(ua{sv})", (response, results or {}))
        request = "org.freedesktop.portal.Request"
        connection.emit_signal(sender, path, request, "Response", answer)
        return False
    GLib.timeout_add(50, later)
    return GLib.Variant("(o)", (path,))


def called(connection, sender, path, interface, method, args, invocation):
    values = args.unpack()
    fds = invocation.get_message().get_unix_fd_list()
    if interface.endswith("FileChooser"):
        said("OpenFile:", values[1])
        token = values[2].get("handle_token", "t")
        # GTK needs the files also of one dismissed, as the portal gives them.
        none = {"uris": GLib.Variant("as", [])}
        invocation.return_value(respond(connection, sender, token, 1, none))
    elif method == "RetrieveSecret":
        for fd in fds.steal_fds():
            if not SILENT:
                os.write(fd, SECRET)
            os.close(fd)
        said("Secret: asked")
        if SILENT:
            invocation.return_value(GLib.Variant("(o)", (f"{PATH}/request/silent",)))
            return
        invocation.return_value(respond(connection, sender, values[1].get("handle_token", "t")))
    elif method == "AddNotification":
        said("Notification:", values[0], values[1].get("title"), "|", values[1].get("body"))
        invocation.return_value(None)
    elif method == "RemoveNotification":
        said("Notification taken back:", values[0])
        invocation.return_value(None)
    elif method in ("OpenURI", "OpenFile", "OpenDirectory"):
        if method == "OpenURI":
            what = values[1]
        else:
            what = os.readlink(f"/proc/self/fd/{fds.get(values[1])}")
        said("Open:", what)
        invocation.return_value(respond(connection, sender, values[2].get("handle_token", "t")))
    elif method in ("GetAvailable", "GetMetered", "CanReach"):
        invocation.return_value(GLib.Variant("(b)", (method != "GetMetered",)))
    elif method == "GetConnectivity":
        invocation.return_value(GLib.Variant("(u)", (4,)))
    elif method == "GetStatus":
        status = {
            "available": GLib.Variant("b", True),
            "metered": GLib.Variant("b", False),
            "connectivity": GLib.Variant("u", 4),
        }
        invocation.return_value(GLib.Variant("(a{sv})", (status,)))
    elif method in ("Inhibit", "CreateMonitor"):
        said(f"{method}:", values[1:])
        invocation.return_value(respond(connection, sender, values[-1].get("handle_token", "t")))
    elif method == "ReadAll":
        invocation.return_value(GLib.Variant("(a{sa{sv}})", ({},)))
    else:
        invocation.return_dbus_error("org.freedesktop.portal.Error.NotFound", "not there")


def get(_c, _s, _p, _i, name):
    if name == "power-saver-enabled":
        return GLib.Variant("b", False)
    return GLib.Variant("a{sv}", {}) if name == "SupportedOptions" else GLib.Variant("u", 4)


def acquired(connection, _name):
    for interface in NODE.interfaces[:-1]:
        connection.register_object(PATH, interface, called, get, None)


Gio.bus_own_name(
    Gio.BusType.SESSION,
    "org.freedesktop.portal.Desktop",
    Gio.BusNameOwnerFlags.NONE,
    acquired,
    lambda *_: said("ready"),
    lambda *_: sys.exit("the name is taken"),
)
GLib.MainLoop().run()
