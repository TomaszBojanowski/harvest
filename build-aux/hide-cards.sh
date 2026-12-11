# SPDX-License-Identifier: GPL-3.0-or-later
# shellcheck shell=sh
#
# Read with "." by the root of a namespace of mounts of its own (unshare
# --mount): what runs there sees no card of the computer. /run/media and
# /media get empty file systems, and so does /run/mount, where libmount
# keeps what it knows of the mounts; a card inserted or taken out meanwhile
# changes it, and the app would drop a test card of the same name.
mount -t tmpfs tmpfs /run/media
if [ -d /media ]; then mount -t tmpfs tmpfs /media; fi
if [ -d /run/mount ]; then mount -t tmpfs tmpfs /run/mount; fi
