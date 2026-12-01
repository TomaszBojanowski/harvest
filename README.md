# Harvest

Import photos and videos from camera cards on GNOME. The files stay byte for
byte as the camera wrote them.

## Building

Harvest needs GTK 4.24 and libadwaita 1.10 (GNOME 51) or newer, gexiv2 0.16,
GStreamer 1.24 with a decoder for the videos of the camera, libjpeg-turbo,
Rust 1.92 and Meson.

    meson setup build -Dprofile=development
    ninja -C build
    meson devenv -C build ./src/harvest

## Flatpak

The manifests are in `build-aux/flatpak/`, for `org.gnome.Platform//51` with
the Rust extension of `org.freedesktop.Sdk//26.08`; with
`me.bojanowski.Harvest.Devel.yml` another application next to it:

    cd build-aux/flatpak
    flatpak-builder --user --force-clean --state-dir=STATE --repo=REPO BUILD \
        me.bojanowski.Harvest.Devel.yml

The crates come from `cargo-sources.yml`, without the network during the
build; `cargo-sources.py` makes it again when `Cargo.lock` changes.

The sandbox may write to the cards (`/run/media`, `/media`) for one thing:
deleting the files of an import, after a question, once each of them has a
copy on the disk that was read back and has the sum read from the card. The
portals cannot give that: a card is not chosen in a dialog, it is found when
it is inserted. Nothing else is written to a card: its files are opened for
reading only and without a change of their times of access, and none is
made, renamed or changed there.

Known limits of the sandbox: in a folder chosen through the portal the times
of access of the folders change, those of the files do not; the Flatpak has
a database of its own, so its Log starts empty and does not know the imports
of another installation; and it trusts the certificates of its runtime, so
an Immich server with a certificate of an own authority, added to the
system, is not trusted.

## Checking

`build-aux/check.sh` runs every check; with `--quick`, what a commit needs.
The tests also need, beyond the build:

- PyGObject (`python3-gobject`): a Secret Service in memory, for the tests of
  the keyring and the tour of the window;
- openssl: a certificate nobody trusts, for the tests of the Immich client;
- Xvfb, `dbus-run-session` (dbus-daemon) and `unshare` (util-linux): the tour
  of the window, on an invisible screen and a private bus;
- xdg-document-portal and FUSE: the test of the folders of the portal;
- gettext, desktop-file-utils and appstream: the checks of the translations
  and of the files in `data/`.

With gdb, a crash in the tour leaves its stacks.

Deleting is tested in temporary folders, on a card in memory and on images
of cards (`build-aux/na-obrazach.sh`); a build for tests or for debugging
refuses to delete from anything else. `build-aux/proba-usuwania.sh`, for a
spare card, is the only exception.

## License

The program is licensed under the GNU General Public License, version 3 or
later (GPL-3.0-or-later). The application icons in `data/icons/` are licensed
under the Creative Commons Attribution-ShareAlike 4.0 International license
(CC-BY-SA-4.0).
