#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A Secret Service in memory, for the tests: the calls the app makes of
# org.freedesktop.secrets, in plain sessions only. It serves on the session
# bus it finds, which must be a private one, and prints "ready" once it has
# the name.
#
# With "locked" its collection is locked, and unlocking it is refused as by
# a person who closes the question. With "silent" it is locked and the
# question never ends, as when the system does not show it.
#
# While there is a file keyring-held in XDG_RUNTIME_DIR it answers nothing,
# for up to 20 s: the tour looks meanwhile at what the window shows before
# it has the key.
#
# Usage: fake_secrets.py [locked|silent]

import pathlib
import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

ROOT = "/org/freedesktop/secrets"
COLLECTION = ROOT + "/collection/test"
NONE = "/"
XML = """
<node>
  <interface name="org.freedesktop.Secret.Service">
    <method name="OpenSession"><arg type="s" direction="in"/><arg type="v" direction="in"/>
      <arg type="v" direction="out"/><arg type="o" direction="out"/></method>
    <method name="SearchItems"><arg type="a{ss}" direction="in"/>
      <arg type="ao" direction="out"/><arg type="ao" direction="out"/></method>
    <method name="Unlock"><arg type="ao" direction="in"/>
      <arg type="ao" direction="out"/><arg type="o" direction="out"/></method>
    <method name="GetSecrets"><arg type="ao" direction="in"/><arg type="o" direction="in"/>
      <arg type="a{o(oayays)}" direction="out"/></method>
    <method name="ReadAlias"><arg type="s" direction="in"/><arg type="o" direction="out"/></method>
    <property name="Collections" type="ao" access="read"/>
  </interface>
  <interface name="org.freedesktop.Secret.Session">
    <method name="Close"/>
  </interface>
  <interface name="org.freedesktop.Secret.Collection">
    <method name="SearchItems"><arg type="a{ss}" direction="in"/><arg type="ao" direction="out"/></method>
    <method name="CreateItem"><arg type="a{sv}" direction="in"/><arg type="(oayays)" direction="in"/>
      <arg type="b" direction="in"/><arg type="o" direction="out"/><arg type="o" direction="out"/></method>
    <property name="Items" type="ao" access="read"/>
    <property name="Label" type="s" access="read"/>
    <property name="Locked" type="b" access="read"/>
    <property name="Created" type="t" access="read"/>
    <property name="Modified" type="t" access="read"/>
  </interface>
  <interface name="org.freedesktop.Secret.Item">
    <method name="Delete"><arg type="o" direction="out"/></method>
    <method name="GetSecret"><arg type="o" direction="in"/><arg type="(oayays)" direction="out"/></method>
    <method name="SetSecret"><arg type="(oayays)" direction="in"/></method>
    <property name="Locked" type="b" access="read"/>
    <property name="Attributes" type="a{ss}" access="readwrite"/>
    <property name="Label" type="s" access="readwrite"/>
    <property name="Created" type="t" access="read"/>
    <property name="Modified" type="t" access="read"/>
  </interface>
  <interface name="org.freedesktop.Secret.Prompt">
    <method name="Prompt"><arg type="s" direction="in"/></method>
    <method name="Dismiss"/>
    <signal name="Completed"><arg type="b"/><arg type="v"/></signal>
  </interface>
</node>
"""
INFO = {i.name.rsplit(".", 1)[1]: i for i in Gio.DBusNodeInfo.new_for_xml(XML).interfaces}

items = {}  # path: {label, attributes, secret, registration}
silent = sys.argv[1:] == ["silent"]
locked = silent or sys.argv[1:] == ["locked"]
held = pathlib.Path(GLib.get_user_runtime_dir()) / "keyring-held"
bus = None
next_item = 0


def found(attributes):
    return [p for p, i in items.items() if attributes.items() <= i["attributes"].items()]


def secret_of(path, session):
    return (session, b"", items[path]["secret"], "text/plain")


def service(method, args):
    if method == "OpenSession":
        if args[0] != "plain":
            raise LookupError("org.freedesktop.DBus.Error.NotSupported")
        return GLib.Variant("(vo)", (GLib.Variant("s", ""), ROOT + "/session/s1"))
    if method == "SearchItems":
        paths = found(args[0])
        return GLib.Variant("(aoao)", ([], paths) if locked else (paths, []))
    if method == "Unlock":
        if locked:
            return GLib.Variant("(aoo)", ([], ROOT + "/prompt/p1"))
        return GLib.Variant("(aoo)", (args[0], NONE))
    if method == "GetSecrets":
        return GLib.Variant("(a{o(oayays)})", ({p: secret_of(p, args[1]) for p in args[0]},))
    if method == "ReadAlias":
        return GLib.Variant("(o)", (COLLECTION if args[0] == "default" else NONE,))
    raise LookupError("org.freedesktop.DBus.Error.UnknownMethod")


def collection(method, args):
    global next_item
    if method == "SearchItems":
        return GLib.Variant("(ao)", (found(args[0]),))
    if method == "CreateItem":
        properties, secret, replace = args
        attributes = properties.get("org.freedesktop.Secret.Item.Attributes", {})
        label = properties.get("org.freedesktop.Secret.Item.Label", "")
        same = found(attributes) if replace else []
        if same:
            path = same[0]
        else:
            next_item += 1
            path = f"{COLLECTION}/{next_item}"
            items[path] = {"registration": register(path, "Item")}
        items[path].update(label=label, attributes=attributes, secret=bytes(secret[2]))
        return GLib.Variant("(oo)", (path, NONE))
    raise LookupError("org.freedesktop.DBus.Error.UnknownMethod")


def item(path, method, args):
    if method == "GetSecret":
        return GLib.Variant("((oayays))", (secret_of(path, args[0]),))
    if method == "SetSecret":
        items[path]["secret"] = bytes(args[0][2])
        return None
    if method == "Delete":
        bus.unregister_object(items.pop(path)["registration"])
        return GLib.Variant("(o)", (NONE,))
    raise LookupError("org.freedesktop.DBus.Error.UnknownMethod")


def called(*call, waited=0):
    if held.exists() and waited < 20_000:
        GLib.timeout_add(10, lambda: called(*call, waited=waited + 10))
        return
    _bus, _sender, path, interface, method, parameters, invocation = call
    name = interface.rsplit(".", 1)[1]
    args = parameters.unpack()
    try:
        if name == "Service":
            answer = service(method, args)
        elif name == "Collection":
            answer = collection(method, args)
        elif name == "Item":
            answer = item(path, method, args)
        elif name == "Prompt":
            answer = None
            if method == "Prompt" and not silent:
                bus.emit_signal(None, path, interface, "Completed", GLib.Variant("(bv)", (True, GLib.Variant("s", ""))))
        else:
            answer = None
    except LookupError as e:
        invocation.return_dbus_error(str(e.args[0]), method)
        return
    invocation.return_value(answer)


def get(_bus, _sender, path, interface, name):
    kind = interface.rsplit(".", 1)[1]
    if name == "Locked":
        return GLib.Variant("b", locked)
    if name in ("Created", "Modified"):
        return GLib.Variant("t", 0)
    if name == "Collections":
        return GLib.Variant("ao", [COLLECTION])
    if name == "Items":
        return GLib.Variant("ao", list(items))
    if name == "Label":
        return GLib.Variant("s", items[path]["label"] if kind == "Item" else "Test")
    return GLib.Variant("a{ss}", items[path]["attributes"])


def set_property(_bus, _sender, path, _interface, name, value):
    items[path][name.lower()] = value.unpack()
    return True


def register(path, name):
    return bus.register_object(path, INFO[name], called, get, set_property)


def acquired(connection, _name):
    global bus
    bus = connection
    register(ROOT, "Service")
    register(COLLECTION, "Collection")
    register(ROOT + "/aliases/default", "Collection")
    register(ROOT + "/session/s1", "Session")
    register(ROOT + "/prompt/p1", "Prompt")


Gio.bus_own_name(
    Gio.BusType.SESSION,
    "org.freedesktop.secrets",
    Gio.BusNameOwnerFlags.NONE,
    acquired,
    lambda *_: print("ready", flush=True),
    lambda *_: sys.exit("the name org.freedesktop.secrets is taken"),
)
GLib.MainLoop().run()
