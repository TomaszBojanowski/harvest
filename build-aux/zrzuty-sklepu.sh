#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The screenshots of a release, for the metainfo and the website: five
# windows of 1200 × 800 in English and the light style, made from the
# photos in FOLDER, which have to be ones that may be shown in public.
# With STYLE=dark they are in the dark style and with UI=pl in Polish, for
# the website, as Baseboard has them; their names then end in -dark, -pl
# or -dark-pl (card-dark-pl.webp).
#
# FOLDER is only read, with O_NOATIME. Its JPEG photos are copied into
# ~/.cache/harvest/robocze/zrzuty-sklep and made into a card LUMIX with
# DCIM/100_PANA and names as a Lumix gives them (a name like P1234567.JPG
# stays). Photos without a date taken, or all of one session, get dates in
# four sessions over a week, in the copies only. The photos of the days
# IMPORTED_DAYS ("1 2", the first two, counted from the first day of the
# card) are imported first, so that the card shows them as imported; the
# list of the card is scrolled by SCROLL (1, to its end), so that the newest
# session is whole and one imported session shows.
#
# The app is a debug build, with its hooks, in the default profile (named
# Harvest, as released), in BUILD (~/.cache/harvest/robocze/build-sklep,
# set up and compiled when needed), in a home, a database and settings of
# its own (~ is shown, the name of no one), on an
# invisible X server and a private session bus, in namespaces of its own:
# the cards of the computer are hidden, and the card is an image of 64 GB
# mounted by fuse2fs, which GIO shows as it shows a card (a file system in
# memory it shows without its size, or not at all). The Immich server is tests/fake_immich.py at
# https://photos.example.org, behind a TLS proxy with a certificate of an
# authority made for the run, the only one trusted there; the network of
# the namespace is its loopback alone.
#
# The screenshots: 1 the card, 2 the summary while it uploads, 3 the space
# on the card freed once the upload is done, 4 the files to rename, 5 the
# Log after they are renamed. In OUT, as for Baseboard, each is
# NAME.png, the window with rounded corners and its shadow on a
# transparent background (the metainfo): card, uploading, free-space,
# rename and log. The screenshots of the website come from them by
# build-aux/zrzuty-strony.sh.
#
# With MOVIE=1 it records one run instead (below, by "MOVIE=1"), with the
# days 2 and 4 imported first unless IMPORTED_DAYS says otherwise: the run
# starts at the top of the list, with a day of new photos above one
# imported already.
#
# Usage: build-aux/zrzuty-sklepu.sh FOLDER OUT
set -eu
repo=$(cd "$(dirname "$0")/.." && pwd)
build=${BUILD:-${XDG_CACHE_HOME:-$HOME/.cache}/harvest/robocze/build-sklep}
[ -d "$build/meson-info" ] || meson setup "$build" "$repo" -Dprofile=default > /dev/null
meson compile -C "$build" > /dev/null
source=$(cd "$1" && pwd)
out=$(mkdir -p "$2" && cd "$2" && pwd)
base=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/robocze/zrzuty-sklep
rm -rf "$base/run"
mkdir -p "$base/run"
work=$base/run

# The copies, read without a change of the times of access of FOLDER.
python3 -I - "$source" "$work/copies" << 'COPY'
import os
import sys

source, copies = sys.argv[1:]
os.makedirs(copies)
folder = os.open(source, os.O_RDONLY | os.O_DIRECTORY | os.O_NOATIME)
for name in sorted(os.listdir(folder)):
    if not name.lower().endswith((".jpg", ".jpeg")):
        continue
    file = os.open(name, os.O_RDONLY | os.O_NOATIME, dir_fd=folder)
    with open(os.path.join(copies, name), "wb") as copy:
        while block := os.read(file, 1 << 20):
            copy.write(block)
    os.close(file)
os.close(folder)
COPY

# The card: names of a Lumix, dates in sessions; in card-first the photos
# of the days of IMPORTED_DAYS imported first.
if [ -n "${MOVIE:-}" ]; then
    IMPORTED_DAYS=${IMPORTED_DAYS:-2 4}
fi
export IMPORTED_DAYS="${IMPORTED_DAYS:-1 2}"
python3 -I - "$work/copies" "$work" << 'CARD'
import datetime
import os
import re
import shutil
import subprocess
import sys

copies, work = sys.argv[1:]
FORMAT = "%Y:%m:%d %H:%M:%S"


def taken(path):
    found = subprocess.run(
        ["exiv2", "-q", "-K", "Exif.Photo.DateTimeOriginal", "-Pv", path],
        capture_output=True, text=True,
    ).stdout.strip()
    try:
        return datetime.datetime.strptime(found, FORMAT)
    except ValueError:
        return None


photos = sorted(os.listdir(copies))
if not photos:
    sys.exit("no JPEG photos in the folder")
dates = {name: taken(os.path.join(copies, name)) for name in photos}
known = [d for d in dates.values() if d]
if len(known) < len(photos) or max(known) - min(known) < datetime.timedelta(hours=3):
    start = datetime.datetime(2026, 6, 13, 9, 30)
    for i, name in enumerate(photos):
        day, within = divmod(i, max(1, -(-len(photos) // 4)))
        when = start + datetime.timedelta(days=2 * day, minutes=7 * within)
        subprocess.run(["exiv2", "-q", "-M",
                        f"set Exif.Photo.DateTimeOriginal Ascii {when.strftime(FORMAT)}",
                        os.path.join(copies, name)], check=True)
        dates[name] = when
order = sorted(photos, key=lambda n: (dates[n], n))
lumix = re.compile(r"P\d{7}\.JPG", re.IGNORECASE)
number = max([int(n[1:8]) for n in photos if lumix.fullmatch(n)] or [1000000])
names = {}
for name in order:
    if lumix.fullmatch(name):
        names[name] = name[:8].upper() + ".JPG"
    else:
        number += 1
        names[name] = f"P{number}.JPG"
days = sorted({dates[n].date() for n in order})
imported = {days[int(day) - 1] for day in os.environ["IMPORTED_DAYS"].split()}
first = [n for n in order if dates[n].date() in imported]
for card, chosen in (("card-first", first), ("card", order)):
    folder = os.path.join(work, card, "DCIM", "100_PANA")
    os.makedirs(folder)
    for name in chosen:
        target = os.path.join(folder, names[name])
        shutil.copyfile(os.path.join(copies, name), target)
        stamp = dates[name].timestamp()
        os.utime(target, (stamp, stamp))
print(f"{len(order)} photos, {len(first)} imported first, days: "
      + ", ".join(str(d) for d in days))
CARD

# The images of the cards, sparse, made as root of a user namespace, as
# they are mounted: their files have an owner there, which a deletion
# from the card needs (FUSE refuses to change a file whose owner has no
# number in the namespace, with EOVERFLOW).
for card in card-first card; do
    truncate -s 64G "$work/$card.img"
    unshare --user --map-root-user \
        mkfs.ext4 -q -F -L LUMIX -O ^has_journal -N 256 -m 0 -d "$work/$card" "$work/$card.img"
done

# The authority of the run, and the certificate of photos.example.org.
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=Screenshots" \
    -keyout "$work/ca.key" -out "$work/ca.pem" 2> /dev/null
openssl req -newkey rsa:2048 -nodes -subj "/CN=photos.example.org" \
    -keyout "$work/server.key" -out "$work/server.csr" 2> /dev/null
printf 'subjectAltName=DNS:photos.example.org\n' > "$work/san"
openssl x509 -req -in "$work/server.csr" -CA "$work/ca.pem" -CAkey "$work/ca.key" \
    -CAcreateserial -days 2 -extfile "$work/san" -out "$work/server.pem" 2> /dev/null
printf '127.0.0.1 localhost photos.example.org\n::1 localhost\n' > "$work/hosts"
mkdir "$work/trusted"
cp "$work/ca.pem" "$work/trusted/$(openssl x509 -hash -noout -in "$work/ca.pem").0"

cat > "$work/proxy.py" << 'PROXY'
import asyncio
import ssl
import sys

certificate, key, target = sys.argv[1], sys.argv[2], int(sys.argv[3])
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(certificate, key)


async def pipe(reader, writer):
    try:
        while data := await reader.read(1 << 16):
            writer.write(data)
            await writer.drain()
    except OSError:
        pass
    finally:
        writer.close()


async def serve(reader, writer):
    there, back = await asyncio.open_connection("127.0.0.1", target)
    await asyncio.gather(pipe(reader, back), pipe(there, writer))


async def main():
    server = await asyncio.start_server(serve, "127.0.0.1", 443, ssl=context)
    print("ready", flush=True)
    async with server:
        await server.serve_forever()


asyncio.run(main())
PROXY

cat > "$work/secret.py" << 'SECRET'
import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

address, key = sys.argv[1:]
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
attributes = {"xdg:schema": "me.bojanowski.Harvest", "server": address}
properties = {
    "org.freedesktop.Secret.Item.Label": GLib.Variant("s", "Immich"),
    "org.freedesktop.Secret.Item.Attributes": GLib.Variant("a{ss}", attributes),
}
secret = ("/org/freedesktop/secrets/session/s1", b"", key.encode(), "text/plain")
bus.call_sync(
    "org.freedesktop.secrets", "/org/freedesktop/secrets/aliases/default",
    "org.freedesktop.Secret.Collection", "CreateItem",
    GLib.Variant("(a{sv}(oayays)b)", (properties, secret, True)),
    None, Gio.DBusCallFlags.NONE, -1, None,
)
SECRET

printf '%s\n' '<busconfig>' '  <type>session</type>' '  <listen>unix:tmpdir=/tmp</listen>' \
    '  <auth>EXTERNAL</auth>' '  <policy context="default">' \
    '    <allow send_destination="*" eavesdrop="true"/>' '    <allow eavesdrop="true"/>' \
    '    <allow own="*"/>' '  </policy>' '</busconfig>' > "$work/bus.conf"

# As root of a user namespace with a network of its own: the hidden cards,
# the image of the card, the names, the authority and the server; then the
# app as the user again, on a private bus with a key in a keyring in memory.
cat > "$work/inside.sh" << 'INSIDE'
set -eu
card=$1 user=$2 uid=$3 gid=$4 delay=$5; shift 5
ip link set lo up
mount --bind "$work/hosts" /etc/hosts
for trusted in /etc/pki/tls/certs /etc/pki/ca-trust/extracted/pem/directory-hash; do
    [ -d "$trusted" ] && mount --bind "$work/trusted" "$trusted"
done
bundle=/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem
[ -f "$bundle" ] && mount --bind "$work/ca.pem" "$bundle"
mount -t tmpfs tmpfs /run/media
[ -d /media ] && mount -t tmpfs tmpfs /media
[ -d /run/mount ] && mount -t tmpfs tmpfs /run/mount
mkdir -p "/run/media/$user/LUMIX"
fuse2fs -o rw "$card.img" "/run/media/$user/LUMIX"
rm -f "$HOME/immich" "$HOME/proxy" "$HOME/secrets"
python3 -I "$repo/tests/fake_immich.py" "$delay" > "$HOME/immich" & immich=$!
while ! [ -s "$HOME/immich" ]; do sleep 0.05; done
: > "$HOME/proxy"
python3 -I "$work/proxy.py" "$work/server.pem" "$work/server.key" \
    "$(sed 's/.*://' "$HOME/immich")" > "$HOME/proxy" & proxy=$!
while ! grep -q ready "$HOME/proxy"; do sleep 0.05; done
status=0
unshare --user --map-user="$uid" --map-group="$gid" \
    dbus-run-session --config-file="$work/bus.conf" -- sh -c '
        python3 -I "$repo/tests/fake_secrets.py" > "$HOME/secrets" & secrets=$!
        while ! grep -q ready "$HOME/secrets"; do sleep 0.05; done
        python3 -I "$work/secret.py" https://photos.example.org good-key
        "$@"; status=$?
        kill $secrets
        exit $status' sh "$@" || status=$?
kill $immich $proxy
umount "/run/media/$user/LUMIX"
exit $status
INSIDE

# The pointer of the X server rests in the middle of its screen: for a
# recorded run the screen is larger, so that it rests outside the window and
# no button looks pointed at.
screen=1920x1200
[ -z "${MOVIE:-}" ] || screen=3840x2400
Xvfb -displayfd 3 -screen 0 "${screen}x24" -nolisten tcp 3> "$work/display" 2> /dev/null &
xvfb=$!
trap 'kill $xvfb 2> /dev/null || true' EXIT
for _ in $(seq 100); do
    [ -s "$work/display" ] && break
    sleep 0.1
done
[ -s "$work/display" ] || { echo "Xvfb did not start"; exit 1; }
export work repo

style=${STYLE:-light}
# English without LANGUAGE: GNOME's clock-format follows the language, and
# en_US has the 12-hour clock.
# The folder of pictures has the name it has in the language.
case ${UI:-en} in
    pl) locale=pl_PL.UTF-8 language=pl folder=Obrazy ;;
    *) locale=en_US.UTF-8 language='' folder=Pictures ;;
esac
suffix=
[ "$style" = dark ] && suffix=-dark
[ "$language" = pl ] && suffix=$suffix-pl

# The home is in the cache of the run, where a debug build may rename.
home_of() {
    echo "$1/cache/harvest/home"
}

# run ROOT CARD SECONDS ACTIONS UPLOAD_DELAY PNG [VARIABLE=VALUE...]: the
# app until its screenshot, in the home of ROOT with the card CARD.
run() {
    root=$1 card=$2 seconds=$3 actions=$4 delay=$5 png=$6; shift 6
    home=$(home_of "$root")
    mkdir -p "$home/.config/gtk-4.0" "$home/.config/glib-2.0/settings" "$home/$folder" "$root/runtime"
    chmod 700 "$root/runtime"
    printf '%s\n' '[Settings]' 'gtk-font-name=Adwaita Sans 11' 'gtk-decoration-layout=:close' \
        > "$home/.config/gtk-4.0/settings.ini"
    printf 'XDG_PICTURES_DIR="$HOME/%s"\n' "$folder" > "$home/.config/user-dirs.dirs"
    env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS -u LANGUAGE ${language:+"LANGUAGE=$language"} \
        DISPLAY=":$(cat "$work/display")" \
        GDK_BACKEND=x11 ADW_DISABLE_PORTAL=1 GDK_DEBUG=no-portals GTK_A11Y=none \
        GSETTINGS_BACKEND=keyfile HOME="$home" XDG_RUNTIME_DIR="$root/runtime" \
        XDG_CONFIG_HOME="$home/.config" XDG_DATA_HOME="$home/.local/share" \
        XDG_CACHE_HOME="$root/cache" XDG_STATE_HOME="$home/.local/state" LC_ALL="$locale" \
        ADW_DEBUG_COLOR_SCHEME="prefer-$style" GSETTINGS_SCHEMA_DIR="$build/data" \
        HARVEST_LOCALEDIR="$build/po" HARVEST_DEBUG_SIZE=1210x810 \
        HARVEST_DEBUG_ACTION="$actions" HARVEST_DEBUG_ACTION_LEAD=$((seconds - 2)) \
        HARVEST_DEBUG_SCREENSHOT="$png" HARVEST_DEBUG_SCREENSHOT_DELAY="$seconds" "$@" \
        timeout 120 unshare --user --map-root-user --mount --net sh "$work/inside.sh" "$work/$card" \
        "$(id -un)" "$(id -u)" "$(id -g)" "$delay" "$build/src/harvest" \
        >> "$root/log" 2>&1 || true
    grep -E '(WARNING|CRITICAL) \*\*|harvest: (cannot|no question)' "$root/log" | grep -v -i 'radv\|vulkan' || true
}

# settings HOME KEY=VALUE...: the settings of the home, kept between runs.
settings() {
    root=$1; shift
    mkdir -p "$(home_of "$root")/.config/glib-2.0/settings"
    printf '%s\n' '[me/bojanowski/Harvest]' "$@" > "$(home_of "$root")/.config/glib-2.0/settings/keyfile"
}

import=win.import,win.start-import
# Every run in the same home, so that the paths in its database are the
# home: first the import of the days IMPORTED_DAYS, without uploading; each
# screenshot then starts from a copy of that.
live=$work/live
keys() {
    settings "$live" "immich-server='https://photos.example.org'" "immich-auto=$1" \
        "immich-album='Summer 2026'" "delete-after-upload=true" "rename-subfolders=true" \
        "session-break=360"
}
keys false
run "$live" card-first 9 "$import" 0 "$work/first.png"
cp -a "$live" "$work/after-first"
again() {
    rm -rf "$live"
    cp -a "$work/after-first" "$live"
    keys true
}
again
# MOVIE=1: instead of the screenshots, one run recorded by the app itself
# (HARVEST_DEBUG_FILM, src/application.rs: each frame it paints, with the
# time of the frame) into OUT/filmSUFFIX and OUT/filmSUFFIX.times, from
# which build-aux/kadry-strony.sh takes the frames of the website. The
# card is in from the start; two seconds on each stage, so that a visitor
# can read the window: the photos of the card, the import panel, the
# import (slowed down to about four seconds), the summary while the
# server of the tests takes each file in 0.4 s, the gate opened, the
# question, and the files deleted from the card.
if [ -n "${MOVIE:-}" ]; then
    film=$out/film$suffix
    rm -f "$film" "$film.times"
    # The card from inside the cache of the run, where a debug build may
    # delete (src/guard.rs): the same image, linked there.
    mkdir -p "$live/cache/harvest"
    ln -f "$work/card.img" "$live/cache/harvest/card.img"
    run "$live" live/cache/harvest/card 21 \
        "pause=1500,win.import,pause=1700,win.start-import,pause=9400,win.delete-from-card(int64 2),pause=2000,response=delete" \
        0.4 "$work/movie-end.png" HARVEST_DEBUG_FILM="$film" \
        HARVEST_DEBUG_IMPORT_DELAY="${IMPORT_DELAY:-120}"
    echo "$film: $(wc -l < "$film.times") frames"
    exit 0
fi
raw=$work/raw
mkdir -p "$raw"
run "$live" card 6 "" 0 "$raw/card.png" HARVEST_DEBUG_SCROLL="${SCROLL:-1}"
again
run "$live" card 14 "$import,pause=4000" 2 "$raw/uploading.png"
again
run "$live" card 16 "$import" 0 "$raw/free-space.png"
# The files of that import to rename, then renamed, and the Log. (An
# import opened in the Log is its summary again, without a list of files
# when nothing went wrong.)
pictures=$(home_of "$live")/$folder
year=$(ls "$pictures" | sort | tail -n 1)
run "$live" card 6 "" 0 "$raw/rename.png" HARVEST_DEBUG_RENAME="$pictures/$year"
run "$live" card 12 "pause=3000,rename.run" 0 "$raw/log.png" \
    HARVEST_DEBUG_RENAME="$pictures/$year" HARVEST_DEBUG_LOG=list

# finish NAME: the window with corners of 15 px, as libadwaita has them,
# and a shadow 32 px around it (NAME.png).
finish() {
    window=$raw/$1.png
    w=$(magick identify -format %w "$window") h=$(magick identify -format %h "$window")
    magick -size "${w}x$h" xc:black -fill white \
        -draw "roundrectangle 0,0 $((w - 1)),$((h - 1)) 15,15" "$work/mask.png"
    magick "$window" "$work/mask.png" -alpha off -compose CopyOpacity -composite "$work/window.png"
    magick "$work/window.png" -background none -gravity center \
        -extent "$((w + 64))x$((h + 64))" "$work/framed.png"
    magick "$work/framed.png" -alpha extract \
        \( +clone -blur 0x14 -evaluate multiply 0.28 -roll +0+6 \) \
        \( -clone 0 -blur 0x2 -evaluate multiply 0.20 -roll +0+1 \) \
        -delete 0 -compose lighten -composite "$work/shade.png"
    magick -size "$((w + 64))x$((h + 64))" xc:black "$work/shade.png" \
        -alpha off -compose CopyOpacity -composite "$work/shadow.png"
    magick "$work/framed.png" "$work/shadow.png" -compose DstOver -composite "$out/$1$suffix.png"
}
missing=
for shot in card uploading free-space rename log; do
    if [ -s "$raw/$shot.png" ]; then
        finish "$shot"
        echo "$out/$shot$suffix.png"
    else
        echo "no $shot.png"
        missing=1
    fi
done
[ -z "$missing" ] || exit 1
sh "$repo/build-aux/zrzuty-strony.sh" "$out"
