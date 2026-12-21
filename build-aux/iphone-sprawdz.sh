#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# How an iPhone on a USB cable shows on this computer, for the plan of
# importing from one: the tools there are; whether USB, usbmuxd and GIO see
# the phone; its version of iOS and its pairing; its volumes and their gvfs
# addresses (afc://, gphoto2://); and, for a mount, what its DCIM holds: the
# folders, the files by extension with a name of each, the size, the photos
# with a video of the same name (Live Photos), the .AAE files and the dates
# of a few files. DCIM is at the root of the files of the phone,
# afc://UDID/, and one folder down in its camera, gphoto2://…/store_…/;
# afc://UDID:3/ holds the documents of its apps. GNOME mounts the camera
# and the documents, not the files: the script says how to mount them.
# Only the author runs it, by hand, with the phone plugged in.
#
# It only reads, on the phone and on the computer: it mounts, copies,
# changes and pairs nothing and writes no file. Of libimobiledevice it runs
# idevice_id -l, ideviceinfo -s (without a session, so without the pairing
# that makes the phone ask "Trust This Computer?") and idevicepair list
# (the pairings kept on the computer); idevicepair validate would pair. The
# files of DCIM are listed with their sizes and dates, never read, in the
# folders gvfs-fuse keeps in $XDG_RUNTIME_DIR/gvfs. A phone it does not find
# mounted it leaves so, and says what to click in Files.
#
# The output can be pasted as it is: UDIDs, serial numbers and other long
# hexadecimal numbers keep their last 4 characters, and the names of the
# volumes, which are the name of the phone and often that of its owner,
# are left out.
#
# Usage: build-aux/iphone-sprawdz.sh. Needs gio and lsusb (usbutils), and
# libimobiledevice-utils for the version of iOS and the pairing, which are
# left out without it.
set -u
# Run without a terminal, by a tool or another script, it stops at once:
# it reads the phone of the author.
[ -t 0 ] || { echo "only by hand, in a terminal" >&2; exit 1; }
# The output of the tools as their code has it, not translated.
export LC_ALL=C.UTF-8 LANGUAGE=

# UDIDs and serial numbers: 8 and 16 hexadecimal digits with a dash, or 24
# and more without, keep their last 4.
mask() {
    awk '
    BEGIN {
        h = "[0-9A-Fa-f]"; h8 = h h h h h h h h; h16 = h8 h8
        id = h8 "-" h16 "|" h16 h8 h "*"
    }
    {
        line = $0; out = ""
        while (match(line, id)) {
            out = out substr(line, 1, RSTART - 1) "***" substr(line, RSTART + RLENGTH - 4, 4)
            line = substr(line, RSTART + RLENGTH)
        }
        print out line
    }'
}

# Of gio mount -li, the drives, volumes and mounts of the monitors of
# Apple devices (afc) and cameras (gphoto2), or with such an address: the
# lines that say what they are and where, with the names left out.
apple_volumes() {
    awk '
    function flush() { if (keep) printf "%s", block; block = ""; keep = 0 }
    /^ *(Drive|Volume|Mount)\([0-9]+\): / {
        flush()
        match($0, /^ */); indent = substr($0, 1, RLENGTH)
        rest = substr($0, RLENGTH + 1)
        head = substr(rest, 1, index(rest, ": ") + 1)
        address = ""
        if ((at = index(rest, " -> ")) > 0) address = substr(rest, at)
        if (address ~ /(afc|gphoto2):\/\//) keep = 1
        block = "  " indent head "<nazwa>" address "\n"
        next
    }
    /^ *Type: .*GProxyVolumeMonitor(Afc|GPhoto2)/ { keep = 1 }
    /^ *label: / { sub(/: .*/, ": <nazwa>") }
    /^ *(Type: |ids:|(uuid|class|unix-device|label): |uuid=|activation_root=|default_location=|x_content_types:|can_mount=|should_automount=|can_unmount=|is_shadowed=)/ {
        block = block "  " $0 "\n"
    }
    END { flush() }'
}

# The gvfs address of the folder gvfs-fuse keeps a mount in: afc:host=X
# for afc://X, afc:host=X,port=3 for afc://X:3.
address_of() {
    printf '%s\n' "$1" | sed -e 's|^\([a-z0-9]*\):host=\([^,]*\),port=\(.*\)$|\1://\2:\3|' \
        -e 's|^\([a-z0-9]*\):host=\(.*\)$|\1://\2|'
}

# The times gvfs gives for the file at the gvfs address $1, read where the
# folder of gvfs-fuse $2 has it when the address is not answered.
times_of() {
    info=$(gio info -a time::modified,time::created,time::access "$1" 2>/dev/null) ||
        info=$(gio info -a time::modified,time::created,time::access "$2" 2>/dev/null) ||
        { echo "      (gio info nie odpowiada)"; return; }
    printf '%s\n' "$info" | sed -n 's/^ *\(time::[a-z]*\): \([0-9][0-9]*\)$/\1 \2/p' |
        while read -r name seconds; do
            printf '      %-15s %s\n' "$name" "$(date -d "@$seconds" '+%F %T %z' 2>/dev/null || echo "$seconds")"
        done
}

# What the folder DCIM $1 of gvfs-fuse holds; $2 is its gvfs address.
describe() {
    dcim=$1 address=$2
    folders=0 shown=
    for folder in "$dcim"/*/; do
        [ -d "$folder" ] || continue
        folders=$((folders + 1))
        folder=${folder%/}
        [ "$folders" -le 8 ] && shown="$shown ${folder##*/}"
    done
    [ "$folders" -gt 8 ] && shown="$shown …"
    echo "    podkatalogi DCIM: $folders:$shown"
    echo "    (liczę pliki, przy tysiącach zdjęć to może potrwać)"
    # ls -n only stats: the sizes and names, without reading a file.
    summary=$(find "$dcim" -type f -exec ls -ln {} + 2>/dev/null | awk -v dcim="$dcim/" '
        {
            path = $9; for (i = 10; i <= NF; i++) path = path " " $i
            name = substr(path, length(dcim) + 1)
            files++; total += $5
            if ($5 == 0) empty++
            ext = ""; base = name
            if (match(name, /\.[^.\/]*$/)) {
                ext = toupper(substr(name, RSTART + 1)); base = substr(name, 1, RSTART - 1)
            }
            if (ext == "") ext = "(bez)"
            if (!(ext in count)) example[ext] = name
            count[ext]++
            base = toupper(base)
            if (ext == "MOV") video[base] = 1
            if (ext ~ /^(HEIC|HEIF|JPG|JPEG)$/) photo[base] = 1
            parts = split(name, part, "/")
            if (part[parts] ~ /^IMG_E/) edited++
            if (ext ~ /^(HEIC|HEIF)$/ && heic == "") heic = name
            if (ext == "MOV" && mov == "") mov = name
            if (ext ~ /^(JPG|JPEG|PNG)$/ && jpg == "") jpg = name
        }
        END {
            printf "    pliki: %d, razem %.2f GB\n", files, total / 1e9
            if (files == 0) print "    DCIM jest pusty: telefon zablokowany albo nie ufa temu komputerowi"
            fflush()
            sort = "sort -k2,2nr"
            for (ext in count) printf "      %-6s %6d  np. %s\n", ext, count[ext], example[ext] | sort
            close(sort)
            for (base in video) if (base in photo) live++
            printf "    zdjęcia z filmem MOV o tej samej nazwie (Live Photos): %d\n", live
            printf "    pliki .AAE: %d\n", count["AAE"]
            printf "    IMG_E… (wersje po edycji): %d\n", edited
            printf "    pliki 0 B: %d\n", empty
            if (heic != "") print "@" heic
            if (mov != "") print "@" mov
            if (jpg != "") print "@" jpg
        }')
    printf '%s\n' "$summary" | grep -v '^@'
    printf '%s\n' "$summary" | sed -n 's/^@//p' | while read -r name; do
        echo "    daty z gio info: $name"
        times_of "$address/$name" "$dcim/$name"
    done
}

seen=0

echo "== Narzędzia"
for tool in gio lsusb idevice_id ideviceinfo idevicepair; do
    printf '  %-12s %s\n' "$tool" "$(command -v "$tool" || echo brak)"
done

echo "== USB (Apple, 05ac)"
if command -v lsusb > /dev/null; then
    usb=$(lsusb -d 05ac: 2>/dev/null)
    if [ -n "$usb" ]; then
        seen=1
        printf '%s\n' "$usb" | sed 's/^/  /' | mask
    else
        echo "  brak urządzeń Apple"
    fi
else
    echo "  pomijam: brak lsusb (pakiet usbutils)"
fi

echo "== libimobiledevice (usbmuxd)"
if command -v idevice_id > /dev/null; then
    if udids=$(idevice_id -l 2>&1); then
        [ -n "$udids" ] || echo "  usbmuxd nie widzi telefonu"
        for udid in $udids; do
            seen=1
            printf '  urządzenie %s\n' "$udid" | mask
            if command -v ideviceinfo > /dev/null; then
                for key in ProductType ProductVersion BuildVersion; do
                    value=$(ideviceinfo -s -u "$udid" -k "$key" 2>&1) || value="błąd: $value"
                    printf '    %-15s %s\n' "$key" "$value" | mask
                done
            fi
            if command -v idevicepair > /dev/null; then
                if idevicepair list 2>/dev/null | grep -qxF "$udid"; then
                    echo "    zapis parowania na tym komputerze: jest"
                else
                    echo "    zapis parowania na tym komputerze: brak"
                fi
            fi
        done
    else
        printf '  idevice_id: %s\n' "$udids" | mask
    fi
else
    echo "  pomijam wersję iOS i parowanie: brak libimobiledevice-utils"
fi

echo "== GIO: woluminy i adresy gvfs (afc://, gphoto2://)"
mounted_in_gio=0
if command -v gio > /dev/null; then
    volumes=$(gio mount -li 2>&1 | apple_volumes | mask)
    if [ -n "$volumes" ]; then
        seen=1
        printf '%s\n' "$volumes"
        printf '%s\n' "$volumes" | grep -q -E 'Mount\([0-9]+\): .* -> (afc|gphoto2)://' &&
            mounted_in_gio=1
    else
        echo "  brak woluminów afc i gphoto2"
    fi
else
    echo "  pomijam: brak gio"
fi

echo "== Zamontowane: DCIM"
gvfs=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/gvfs
mounted=0 files=0
for root in "$gvfs"/afc:host=* "$gvfs"/gphoto2:host=*; do
    [ -d "$root" ] || continue
    mounted=1
    name=${root##*/}
    printf '  %s (%s)\n' "$name" "$(address_of "$name")" | mask
    case $name in
        afc:host=*,port=*)
            echo "    dokumenty aplikacji, bez zdjęć: pomijam"
            continue
            ;;
        afc:host=*) files=1 ;;
    esac
    found=0
    # The files of the phone have DCIM at their root, its camera one folder
    # down, in each of its stores.
    for dcim in "$root/DCIM" "$root"/*/DCIM; do
        [ -d "$dcim" ] || continue
        found=1
        inside=${dcim#"$root"}
        echo "    ${inside#/}"
        describe "$dcim" "$(address_of "$name")$inside" | mask
    done
    if [ "$found" = 0 ]; then
        echo "    bez DCIM: telefon zablokowany albo nie ufa temu komputerowi"
    fi
done
if [ "$mounted" = 0 ] && [ "$mounted_in_gio" = 1 ]; then
    echo "Telefon jest zamontowany, ale nie ma go w $gvfs (gvfs-fuse), więc DCIM pomijam."
elif [ "$files" = 0 ] && [ "$mounted" = 1 ]; then
    # The UDID stays in the command, which the shell fills in.
    echo 'Pliki telefonu nie są zamontowane (GNOME montuje tylko aparat i dokumenty aplikacji); zamontuj je i uruchom skrypt jeszcze raz:'
    # shellcheck disable=SC2016 # a command to paste, as it is
    printf '  %s\n' 'gio mount "afc://$(ls "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/gvfs" | sed -n "s/^afc:host=\([^,]*\),port=.*$/\1/p" | head -n 1)/"'
elif [ "$mounted" = 0 ] && [ "$seen" = 1 ]; then
    echo 'Telefon nie jest zamontowany: odblokuj go, kliknij go w panelu bocznym Plików, na telefonie stuknij „Zaufaj”, jeśli zapyta, i uruchom skrypt jeszcze raz.'
elif [ "$mounted" = 0 ]; then
    echo "Nie widzę iPhone'a: podłącz go kablem, odblokuj i uruchom skrypt jeszcze raz."
fi
