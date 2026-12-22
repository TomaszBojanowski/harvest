# Harvest

<p align="center">
  <a href="https://harvest.bojanowski.me">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="website/animation/harvest-still-dark.webp">
      <img src="website/animation/harvest-still.webp" width="800" alt="The Import view with a card: new photos are selected, those imported before are grey and marked “Imported already”. The button below says Import 12 Files. It leads to the website.">
    </picture>
  </a>
</p>

## What it does

Harvest copies photos and videos from a camera's memory card to your
pictures folder and verifies every copy against the card. Files stay exactly
as the camera wrote them: nothing is converted, rotated or modified.

Harvest can upload the verified copies to your own Immich server, into an
album if you name one, right after the import or later from the Log. Files
the server already has are not uploaded again.

Photos you have already imported are recognized and left unselected, also
after Harvest has renamed them, and an import interrupted by removing the
card can be finished where it stopped once the card is back. Folders and
file names follow a pattern based on the date each photo was taken, and an
XMP sidecar can carry the author, copyright, keywords, place and description.
When the clock of a camera is wrong, its photos can be sorted by the
corrected time.

After an import, Harvest can free up space on the card once every file has
a verified copy, and eject the card. It can also start importing as soon as
a card is inserted. The Log keeps a record of every import and its files.

Photos already on disk can be renamed by the date they were taken. Every new
name is shown before anything changes, folders can be arranged by the same
pattern, and a rename can be undone. A preset produces names that keep a
Kdenlive slideshow in the order the photos were taken.

The comments that gThumb keeps in `.comments` go with the photos when they
are renamed. So do the RAW file and the XMP sidecar of a photo, and a rename
that was interrupted is undone at the next start.

When automatic import is on, a card inserted during another import waits for
its turn and is then imported by itself.

An iPhone connected by a USB cable is a source too: once it is unlocked and
trusts the computer, Harvest opens its files by itself and imports its
photos and videos as from a card, a Live Photo as one shot. Nothing is
deleted from an iPhone.

Already imported photos and videos can be hidden, so a card shows only what
is new.

Website, with the steps from the card to the server: <https://harvest.bojanowski.me>

## <a href="https://immich.app"><img src="website/immich-logo.svg" alt="Immich" height="24"></a> Upload to Immich

- Right after an import, or later with Upload Now in the Log, also for
  imports whose files are already deleted from the card.
- Optionally into an album, whose name can use `{session}`, `{date}` and
  `{YYYY}`.
- An XMP sidecar is uploaded with its photo. In Immich 3.4.2 its keywords
  become tags when tags are turned on for the account (Account Settings →
  Features → Tags).
- Deleting from the card can wait until every file is on the server.
- The API key is kept only in the system keyring.

Uploading needs Immich 3.0 or newer and an API key with the permission
`asset.upload`; for an album also `album.read`, `album.create` and
`albumAsset.create`. With `user.read`, Preferences also shows the account
name.

Harvest is an independent app: not affiliated with, endorsed by or supported
by the Immich project or FUTO. Immich and the Immich logo are trademarks of
FUTO.

## Install

Harvest comes as a Flatpak from the bojanowski.me repository, which is
signed and shared with the author's other apps:

    flatpak install --user https://flatpak.bojanowski.me/me.bojanowski.Harvest.flatpakref

Or with the repository added once:

    flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
    flatpak remote-add --user --if-not-exists bojanowski https://flatpak.bojanowski.me/bojanowski.flatpakrepo
    flatpak install --user bojanowski me.bojanowski.Harvest

Updates come with `flatpak update`; the GNOME runtime comes from Flathub.
Each release on GitHub also has a file `me.bojanowski.Harvest.flatpak`,
which installs with `flatpak install --user me.bojanowski.Harvest.flatpak`
and does not update itself.

## Building

Harvest needs GTK 4.24 and libadwaita 1.10 (GNOME 51) or newer, gexiv2 0.16,
GStreamer 1.24 with a decoder for the videos of the camera, libjpeg-turbo,
Rust 1.92 and Meson.

    meson setup build -Dprofile=development
    ninja -C build
    meson devenv -C build ./src/harvest

That is a debug build of Harvest Devel, with the hooks of the tests: it
deletes and renames files only under `~/.cache/harvest`. For use, set up
the build with `--buildtype=release`, as the website says.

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
reading only and, where the system allows it, without a change of their
times of access, and none is made, renamed or changed there.

The sandbox reads what gvfs mounts (`xdg-run/gvfs`, read-only) for an
iPhone: Harvest mounts the files of the phone through the gvfs daemon and
reads them there. The other mounts of gvfs, such as network shares, can be
read there too. Harvest never writes to an iPhone and cannot unmount
anything: Eject lets go of the iPhone, which can then be unplugged.

The limits of the sandbox are under [Known limits](#known-limits).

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

## Known limits

- Harvest reads cards in a card reader, an iPhone connected by a USB cable
  and folders you choose. Cameras and other phones connected by a USB cable
  (PTP, MTP) are not supported yet.
- From an iPhone Harvest copies only what is on the phone: with iCloud
  Photos set to optimize the storage of the iPhone, originals kept only in
  iCloud are not there. The `.AAE` files of edits in Photos are not copied.
- On a card whose files belong to another user, reading the files updates
  their access times; only the file owner can prevent that.
- Harvest never writes to a photo: no rotation, no conversion and no
  metadata in the file. The metadata template goes into an XMP sidecar.
- When renaming, the date a photo was taken comes from the photo itself
  (its EXIF data, or the header of a video), or else from the time the file
  was last modified. Dates in XMP sidecars are not used.
- A corrected camera clock is only used by Harvest: Immich and other apps show
  the time the camera wrote.
- A corrected clock moves a video when its file names the camera, as those of
  Panasonic cameras and iPhones do. Other videos are moved only on import,
  when everything on the card is from one camera.
- The clock is corrected for a model of camera: two cameras of the same model
  share the correction.
- The Flatpak keeps a database of its own, so its Log starts empty and does
  not know the imports made by another installation.
- In the Flatpak, a folder chosen through the portal gets new access times
  on its subfolders, though not on its files.
- The Flatpak cannot connect to an Immich server whose certificate comes from
  your own certificate authority, even if you added it to the system.
- An Immich server can be reached over `http://` only in the local network or
  over Tailscale; anywhere else it needs `https://`.
- Immich 3.4.2 does not show the author or the place of an XMP sidecar
  uploaded with a photo; it shows the place from the GPS data of the photo.

## Not yet tried on real hardware

- Importing to a network share (NFS, SMB).
- A Kdenlive slide show with the names of its preset.
- Deleting from the card after Harvest regained access to the destination
  folder.

## How Harvest is developed

Harvest is developed with the help of an AI assistant (Claude Code). The
direction, the design decisions, the review of changes and the tests on the
hardware are by Tomasz Bojanowski.

## License

The program is licensed under the GNU General Public License, version 3 or
later (GPL-3.0-or-later). The application icons in `data/icons/` are licensed
under the Creative Commons Attribution-ShareAlike 4.0 International license
(CC-BY-SA-4.0). The crates Harvest is built with are listed with their
licenses in `THIRD-PARTY-LICENSES.md`; the Flatpak also has the full texts
of their licenses.
