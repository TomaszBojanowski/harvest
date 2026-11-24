#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A card cut off under its mounted file system, as when it is pulled out of
# a reader (D43): its reads fail first, and it is unmounted only later. A
# card image of this script's own, in ~/.cache/harvest/karty/, goes through
# a loop device and a device-mapper target of its own name, which is
# switched to one that fails every read, then back. The import is the one
# of build-aux/proba-importu.sh, which compares the copies with the card
# when its window closes.
#
# dmsetup, mount and umount need sudo; every such command is shown before
# the first one. The card is mounted at ~/HARVESTTEST, not as LUMIX. All
# of it is undone at the end, also after an error or Ctrl+C, and the end
# checks that nothing is left.
#
# Usage: build-aux/odciecie-karty.sh

# The prompts quote the window with Polish quotation marks.
# shellcheck disable=SC1111
set -eu
cd "$(dirname "$0")/.."

name=harvest-odciecie
label=HARVESTTEST
point=$HOME/$label
files=120
base=${XDG_CACHE_HOME:-$HOME/.cache}/harvest/karty

for tool in dmsetup mkfs.exfat udisksctl sudo python3; do
    if ! command -v "$tool" > /dev/null; then
        echo "brak programu $tool" >&2
        exit 2
    fi
done
if [ -e "$point" ]; then
    echo "$point już istnieje: nie montuję karty na czymś, co nie jest moje" >&2
    exit 2
fi
if [ -e "/dev/mapper/$name" ]; then
    echo "urządzenie /dev/mapper/$name już istnieje: nie jest z tego uruchomienia" >&2
    exit 2
fi

mkdir -p "$base"
work=$(mktemp -d -p "$base" odciecie.XXXXXX)
image=$work/karta.img
loop='' mapped='' made_point='' trial=''

# shellcheck disable=SC2329 # called by the trap
cleanup() {
    status=$?
    trap - EXIT INT TERM HUP
    if [ -n "$trial" ] && kill -0 "$trial" 2> /dev/null; then
        kill "$trial" 2> /dev/null || true
        wait "$trial" 2> /dev/null || true
    fi
    if findmnt -n --mountpoint "$point" > /dev/null 2>&1; then
        sudo umount "$point" 2> /dev/null || sudo umount -l "$point" || true
    fi
    if [ -n "$mapped" ] && [ -e "/dev/mapper/$name" ]; then
        for _ in 1 2 3 4 5; do
            sudo dmsetup remove "$name" 2> /dev/null && break
            sleep 1
        done
    fi
    if [ -n "$made_point" ] && [ -d "$point" ]; then
        rmdir "$point" || true
    fi
    if [ -n "$loop" ]; then
        if findmnt -n -S "$loop" > /dev/null 2>&1; then
            udisksctl unmount --no-user-interaction -b "$loop" > /dev/null 2>&1 || true
        fi
        udisksctl loop-delete --no-user-interaction -b "$loop" > /dev/null 2>&1 || true
    fi
    rm -rf "$work"
    left=''
    findmnt -n --mountpoint "$point" > /dev/null 2>&1 && left="$left montowanie $point;"
    [ -e "/dev/mapper/$name" ] && left="$left /dev/mapper/$name;"
    [ -n "$made_point" ] && [ -e "$point" ] && left="$left katalog $point;"
    [ -n "$loop" ] && losetup -j "$image" 2> /dev/null | grep -q . && left="$left pętla $loop;"
    [ -e "$work" ] && left="$left $work;"
    if [ -n "$left" ]; then
        echo "== ZOSTAŁO:$left"
        echo "   zwolnij ręcznie: sudo umount $point; sudo dmsetup remove $name;" \
            "udisksctl loop-delete -b $loop; rmdir $point"
        exit 1
    fi
    echo "== sprzątnięte: nic nie zostało (montowanie, $name, pętla, obraz, $point)"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

ask() {
    printf '%s ' "$1"
    { read -r answer < /dev/tty; } 2> /dev/null || answer=''
}

echo "== karta testowa: $image ($files plików, ok. 1,5 GB)"
truncate -s 4G "$image"
mkfs.exfat -L "$label" "$image" > /dev/null
loop=$(udisksctl loop-setup --no-user-interaction -f "$image" |
    sed -n 's|.* as \(/dev/loop[0-9]*\)\.$|\1|p')
if [ -z "$loop" ]; then
    echo "udisksctl nie dał urządzenia pętli" >&2
    exit 1
fi
filled=''
for _ in $(seq 40); do
    filled=$(findmnt -n -o TARGET -S "$loop" || true)
    [ -n "$filled" ] && break
    udisksctl mount --no-user-interaction -b "$loop" > /dev/null 2>&1 || true
    sleep 0.2
done
if [ -z "$filled" ]; then
    echo "nie udało się zamontować obrazu do zapełnienia" >&2
    exit 1
fi
mkdir -p "$filled/DCIM/100LUMIX"
python3 -I - "$filled/DCIM/100LUMIX" "$files" tests/fixtures/karta/DCIM/100TEST/P1000001.JPG << 'PY'
import os
import sys

folder, count, photo = sys.argv[1], int(sys.argv[2]), sys.argv[3]
head = open(photo, "rb").read()
for n in range(count):
    with open(os.path.join(folder, f"P10{n + 30000}.JPG"), "wb") as f:
        f.write(head + os.urandom(12 * 1024 * 1024))
PY
sync
udisksctl unmount --no-user-interaction -b "$loop" > /dev/null

# Only this script's loop device, on this script's image.
backing=$(cat "/sys/block/${loop#/dev/}/loop/backing_file" 2> /dev/null || true)
if [ "$backing" != "$image" ]; then
    echo "$loop nie jest pętlą tego skryptu ($backing): odmawiam" >&2
    exit 1
fi
sectors=$(cat "/sys/block/${loop#/dev/}/size")
linear="0 $sectors linear $loop 0"
failing="0 $sectors error"
options="uid=$(id -u),gid=$(id -g),x-gvfs-show"

echo
echo "== polecenia z sudo, które wykonam:"
echo "   sudo dmsetup create $name --table \"$linear\""
echo "   sudo mount -t exfat -o $options /dev/mapper/$name $point"
echo "   # odcięcie: odczyty zwracają błąd, karta zostaje zamontowana"
echo "   sudo dmsetup suspend --noflush $name"
echo "   sudo dmsetup load $name --table \"$failing\""
echo "   sudo dmsetup resume $name"
echo "   # po 5 s: system odmontowuje kartę"
echo "   sudo umount -l $point"
echo "   # włożenie z powrotem"
echo "   sudo dmsetup suspend --noflush $name"
echo "   sudo dmsetup load $name --table \"$linear\""
echo "   sudo dmsetup resume $name"
echo "   sudo mount -t exfat -o $options /dev/mapper/$name $point"
echo "   # sprzątanie"
echo "   sudo umount $point"
echo "   sudo dmsetup remove $name"
echo
ask "Wykonać je? [t/N]"
case $answer in
    t | T | tak) ;;
    *)
        echo "nic nie wykonane"
        exit 0
        ;;
esac
sudo -v

table() {
    sudo dmsetup suspend --noflush "$name"
    sudo dmsetup load "$name" --table "$1"
    sudo dmsetup resume "$name"
}

sudo dmsetup create "$name" --table "$linear"
mapped=1
mkdir "$point"
made_point=1
sudo mount -t exfat -o "$options" "/dev/mapper/$name" "$point"

echo
echo "== okno próby otwiera się na karcie $label; import czyta ją powoli,"
echo "   żeby był czas na odcięcie"
HARVEST_DEBUG_IMPORT_DELAY=100 build-aux/proba-importu.sh "$point" < /dev/null &
trial=$!
sleep 3
echo
ask "1. Wybierz kartę $label, „Importuj”, „Rozpocznij import”. Gdy pasek dojdzie do ok. 30%, naciśnij tu Enter, żeby odciąć kartę."
table "$failing"
echo "   karta odcięta: odczyty zwracają błąd, karta jest jeszcze zamontowana"
sleep 5
sudo umount -l "$point"
echo "   karta odmontowana"
echo
ask "2. Okno powinno pokazać „Import przerwany: pozostało N plików” i „Karta $label została wyjęta…”, bez błędów. Naciśnij Enter, żeby włożyć kartę."
table "$linear"
sudo mount -t exfat -o "$options" "/dev/mapper/$name" "$point"
echo "   karta z powrotem"
echo
echo "3. Wybierz „Dokończ import” (albo „Dokończ” w pytaniu), a po podsumowaniu"
echo "   zamknij okno. Skrypt próby porówna kopie z kartą."
result=0
wait "$trial" || result=$?
trial=''
exit "$result"
