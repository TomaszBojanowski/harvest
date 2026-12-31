# Harvest

<p align="center">
  <a href="https://harvest.bojanowski.me">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="website/animation/harvest-still-dark.webp">
      <img src="website/animation/harvest-still.webp" width="800" alt="The Import view with a card: new photos are selected, and those already imported are grey and marked “Imported already”. The button below says Import 12 Files. It leads to the website.">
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

Photos you have already imported are recognized and left unselected, even
after Harvest has renamed them, and an import interrupted by removing the
card can be finished where it stopped once the card is back. Folders and
file names follow a pattern based on the date each photo was taken, and an
XMP sidecar can carry the author, copyright, keywords, place and description.
When a camera's clock is wrong, its photos can be sorted by the corrected
time.

After an import, Harvest can free up space on the card once every file has
a verified copy, and eject the card. It can also start importing as soon as
a card is inserted. The Log keeps a record of every import and its files.

Photos already on disk can be renamed by the date they were taken. Every new
name is shown before anything changes, folders can be arranged by the same
pattern, and a rename can be undone. A preset produces names that keep a
Kdenlive slide show in the order the photos were taken.

When photos are renamed, the comments that gThumb keeps in `.comments` stay
with them, as do their RAW files and XMP sidecars. An interrupted rename is
undone the next time Harvest starts.

When automatic import is on, a card inserted during another import waits its
turn and is then imported automatically. Automatic import does not apply to
an iPhone.

An iPhone connected by a USB cable is a source too: once it is unlocked and
trusts the computer, Harvest opens its files by itself and imports its
photos and videos as from a card, a Live Photo as one shot. Nothing is
deleted from an iPhone.

Already imported photos and videos can be hidden, so a card shows only what
is new.

The website shows the steps from the card to the server:
<https://harvest.bojanowski.me>

## <a href="https://immich.app"><img src="website/immich-logo.svg" alt="Immich" height="24"></a> Upload to Immich

- Right after an import, or later with Upload Now in the Log, even for imports
  whose files have already been deleted from the card.
- Optionally into an album, whose name can use `{session}`, `{date}` and
  `{YYYY}`.
- An XMP sidecar is uploaded with its photo. In Immich 4.0.1, its description
  is shown with the photo, and its keywords become tags if tags are turned on
  for the account (Account Settings → Features → Tags).
- A RAW+JPG pair can become a stack with the JPG on top, when neither file was
  already on the server. It is off by default; turn it on in Preferences.
- Deleting from the card can wait until every file is on the server.
- The API key is kept only in the system keyring.

Uploading needs Immich 3.0 or newer and an API key with the `asset.upload`
permission; uploading to an album also needs `album.read`, `album.create` and
`albumAsset.create`, and stacking RAW+JPG pairs needs `stack.create`. With
`user.read`, Preferences also shows the account name.

Harvest is an independent app: not affiliated with, endorsed by or supported
by the Immich project or FUTO. Immich and the Immich logo are trademarks of
FUTO.

## Install

### From the bojanowski.me repository (recommended)

Harvest comes as a Flatpak from the bojanowski.me repository, which is
signed and shared with the author's other apps:

    flatpak install --user https://flatpak.bojanowski.me/me.bojanowski.Harvest.flatpakref

Or add the repository once and install from it:

    flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
    flatpak remote-add --user --if-not-exists bojanowski https://flatpak.bojanowski.me/bojanowski.flatpakrepo
    flatpak install --user bojanowski me.bojanowski.Harvest

Updates come with `flatpak update` or in GNOME Software; the GNOME runtime
comes from Flathub.

### From the release file

Each release on GitHub also includes the file `me.bojanowski.Harvest.flatpak`.
Install it with `flatpak install --user me.bojanowski.Harvest.flatpak`; a
package installed this way does not update itself.

## Building

Harvest needs GTK 4.24 and libadwaita 1.10 (GNOME 51) or newer, gexiv2 0.16,
GStreamer 1.24 with a decoder for your camera’s videos, libjpeg-turbo, SQLite,
OpenSSL, Rust 1.95 and Meson.

    meson setup build -Dprofile=development
    ninja -C build
    meson devenv -C build ./src/harvest

This is a debug build of Harvest Devel, with hooks for the tests: it deletes
and renames files only under `~/.cache/harvest`. For everyday use, set up the
build with `--buildtype=release`, as shown on the website.

## Flatpak

The manifests are in `build-aux/flatpak/`, for `org.gnome.Platform//51` with
the Rust extension of `org.freedesktop.Sdk//26.08`.
`me.bojanowski.Harvest.Devel.yml` builds a separate app that can be installed
alongside Harvest:

    cd build-aux/flatpak
    flatpak-builder --user --force-clean --state-dir=STATE --repo=REPO BUILD \
        me.bojanowski.Harvest.Devel.yml

The crates come from `cargo-sources.yml`, so the build needs no network; run
`cargo-sources.py` to regenerate the file when `Cargo.lock` changes.

The sandbox may write to cards (`/run/media`, `/media`) for one reason only:
to delete the files of an import, after asking, once each of them has a copy
on the disk that was read back and matches the checksum read from the card.
Portals cannot provide this: a card is not chosen in a dialog but detected
when it is inserted. Nothing else is written to a card: its files are opened
read-only and, where the system allows it, without updating their access
times, and no file is created, renamed or changed there.

To read an iPhone, the sandbox has read-only access to gvfs mounts
(`xdg-run/gvfs`): Harvest mounts the phone’s files through the gvfs daemon and
reads them there. Other gvfs mounts, such as network shares, can be read there
too. Harvest never writes to an iPhone and cannot unmount anything: Eject lets
go of the iPhone, which can then be unplugged.

The limits of the sandbox are under [Known limits](#known-limits).

## Checking

`build-aux/check.sh` runs every check; with `--quick`, only those a commit
needs. Besides the build requirements, the tests need:

- PyGObject (`python3-gobject`): an in-memory Secret Service for the keyring
  tests and the window tour;
- openssl: an untrusted certificate for the Immich client tests;
- Xvfb, `dbus-run-session` (dbus-daemon) and `unshare` (util-linux): the
  window tour, on an invisible screen and a private bus;
- xdg-document-portal and FUSE: the portal folder test;
- a HEIC decoder for GdkPixbuf (libheif with HEVC): the test of HEIC photos;
- gettext, desktop-file-utils and appstream: checks of the translations and
  the files in `data/`.

If gdb is installed, a crash during the tour leaves stack traces.

Deleting is tested in temporary folders, on an in-memory card and on card
images (`build-aux/na-obrazach.sh`); test and debug builds refuse to delete
from anything else. The only exception is `build-aux/proba-usuwania.sh`, which
is meant for a spare card.

## Known limits

- Harvest reads cards in a card reader, an iPhone connected by a USB cable
  and folders you choose. A camera connected by a USB cable works too if it
  is set to USB storage mode, such as PC(Storage) on a Lumix. Cameras in PTP
  mode and other phones (MTP) are not supported yet.
- From an iPhone, Harvest copies only what is on the phone: if iCloud Photos
  is set to optimize iPhone storage, originals kept only in iCloud are not
  there. The `.AAE` files, which hold edits made in Photos, are not copied.
- On a card whose files belong to another user, reading the files updates
  their access times; only the file owner can prevent that.
- Harvest never writes to a photo: no rotation, no conversion and no
  metadata in the file. The metadata template goes into an XMP sidecar.
- When renaming, the date a photo was taken comes from the photo itself
  (its EXIF data, or the header of a video), or else from the time the file
  was last modified. Dates in XMP sidecars are not used.
- A corrected camera clock is used only by Harvest: Immich and other apps show
  the time the camera recorded.
- A corrected clock applies to a video when the file says which camera made
  it, as files from Panasonic cameras and iPhones do. For other videos it
  applies only on import, when everything on the card is from one camera.
- The clock is corrected per camera model: two cameras of the same model share
  the correction.
- The Flatpak has its own database, so its Log starts empty and does not show
  imports made by another installation.
- In the Flatpak, reading a folder chosen through the portal updates the
  access times of its subfolders, but not of its files.
- The Flatpak cannot connect to an Immich server whose certificate was issued
  by your own certificate authority, even if you have added it to the system.
- An Immich server can be reached over `http://` only on the local network or
  over Tailscale; anywhere else it needs `https://`.
- Immich 3.4.2 does not show the author or place from an XMP sidecar uploaded
  with a photo; it shows the place from the photo’s GPS data.

## Not yet tried on real hardware

- Importing to a network share (NFS, SMB).
- A Kdenlive slide show with names from its preset.
- Deleting from the card after Harvest has regained access to the destination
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
