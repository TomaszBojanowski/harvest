# SPDX-License-Identifier: GPL-3.0-or-later
# shellcheck shell=sh
#
# Read with "." by the root of a namespace of mounts of its own (unshare
# --mount), with a folder in $memory_root: the root becomes an empty file
# system in memory, as a Flatpak has, and the folders of the computer are
# mounted in it at their places. What is made next to them is in memory
# alone, and gone with the namespace.
mount -t tmpfs tmpfs "${memory_root:?}"
for entry in /*; do
    if [ -L "$entry" ]; then
        cp -P "$entry" "$memory_root$entry"
    elif [ -d "$entry" ]; then
        mkdir "$memory_root$entry"
        mount --rbind "$entry" "$memory_root$entry"
    fi
done
mkdir "$memory_root/old-root"
# Not chroot: nothing in one can have a user namespace of its own.
cd "$memory_root" || exit 1
pivot_root . old-root
cd /
umount -l /old-root
rmdir /old-root
# The folder it is in came with what was mounted in it by then.
umount -l "$memory_root"
