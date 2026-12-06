#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The trials on hardware before a release, one after another in the order
# they are best made: 3 (renaming a copy, by itself), 1 (deletion from the
# spare card in the development build), the installation of the release
# variant from the local repository, 4 (the camera card in the release
# variant), 2 (Immich), 5 (deletion in the release variant) and 6 (a card
# put in while Harvest is closed). Before each it says what to do in the
# window; after it, it reads the report of its script or the database of
# the release variant, asks about what only a person sees, and says
# "udana" or what is wrong.
#
# Cards are those mounted in /run/media/$USER; it asks which one only when
# there are more. On a card it writes only HARVEST-PROBA.TXT, after showing
# the card and the number of files on it and being told "tak"; the trials
# of deletion delete what they delete. The output of the release variant
# goes to a log.
#
# What was done is kept in ~/.cache/harvest/proby-VERSION/. "k" or Ctrl+C
# stops; the next run goes on from the first trial not done, or from the
# one given. At the end one file with all results goes to
# ~/.cache/harvest/raporty/ and onto the clipboard, and the screenshots
# taken since the first trial into one image.
#
# Usage: build-aux/proby.sh [3|1|wydanie|4|2|5|6]
# shellcheck disable=SC1111 # the quotation marks of Polish texts
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(dirname "$here")
version=$(sed -n "s/^ *version: *'\([^']*\)'.*/\1/p" "$repo/meson.build" | head -n 1)
app=me.bojanowski.Harvest
branch="test"
remote=harvest-proba
base=${XDG_CACHE_HOME:-$HOME/.cache}/harvest
flatrepo=$base/flatpak/repo
state=$base/proby-$version
media=/run/media/$(id -un)
pictures=$(xdg-user-dir PICTURES 2> /dev/null || echo "$HOME")
destination=$pictures/Harvest-proba-$version
database=$HOME/.var/app/$app/data/$app/harvest.sqlite3
order="3 1 wydanie 4 2 5 6"

start=${1:-}
case $start in
    "" | 3 | 1 | wydanie | 4 | 2 | 5 | 6) ;;
    *)
        echo "użycie: build-aux/proby.sh [3|1|wydanie|4|2|5|6]" >&2
        exit 2
        ;;
esac
if [ "$(id -u)" = 0 ]; then
    echo "nie jako root: uruchom bez sudo" >&2
    exit 2
fi
mkdir -p "$state" "$base/raporty"
[ -f "$state/poczatek" ] || date +%s > "$state/poczatek"
helper=$state/pomoc.py
cat > "$helper" << 'PY'
import os
import sqlite3
import stat
import sys

NO_ATIME = os.O_RDONLY | os.O_CLOEXEC | os.O_NOATIME


def entries(root):
    """(path, stat) of each entry under root, listed without a change of
    the times of access."""
    found = []

    def inside(fd, prefix):
        with os.scandir(fd) as it:
            listed = sorted(it, key=lambda e: e.name)
        for entry in listed:
            info = entry.stat(follow_symlinks=False)
            found.append((prefix + entry.name, info))
            if stat.S_ISDIR(info.st_mode):
                inner = os.open(entry.name, NO_ATIME | os.O_DIRECTORY, dir_fd=fd)
                try:
                    inside(inner, prefix + entry.name + "/")
                finally:
                    os.close(inner)

    top = os.open(root, NO_ATIME | os.O_DIRECTORY)
    try:
        inside(top, "")
    finally:
        os.close(top)
    return found


def count(root):
    print(sum(1 for _, info in entries(root) if stat.S_ISREG(info.st_mode)))


def shots(since):
    """The screenshots taken since the start of the trials, the oldest first."""
    folder = sys.argv[3]
    if not os.path.isdir(folder):
        return
    taken = [(info.st_mtime, path) for path, info in entries(folder)
             if "/" not in path and path.lower().endswith(".png") and info.st_mtime >= since]
    for _, path in sorted(taken):
        print(os.path.join(folder, path))


def database(path, since, kind):
    """The last import since the start of the trial, as the release variant
    wrote it down; a line "BŁĄD: …" for each thing that is wrong."""
    if not os.path.exists(path):
        print(f"BŁĄD: nie ma bazy wariantu wydania ({path})")
        return 1
    db = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
    row = db.execute(
        "SELECT id, source_label, destination, state, upload_server, upload_album, deleted_at"
        " FROM imports WHERE started_at >= ? ORDER BY id DESC LIMIT 1", (since,)).fetchone()
    if row is None:
        print("BŁĄD: od początku próby wariant wydania nie zapisał żadnego importu")
        return 1
    id, label, destination, state, server, album, deleted_at = row
    files = db.execute(
        "SELECT f.id, f.target_path, f.size, f.state, u.state, u.in_album FROM files f"
        " LEFT JOIN uploads u ON u.file_id = f.id WHERE f.import_id = ? ORDER BY f.position",
        (id,)).fetchall()
    wrong = []
    copied = [f for f in files if f[3] in ("verified", "uploaded", "deleted_from_card")]
    print(f"import z {label} do {destination}: {len(files)} plików, skopiowane i sprawdzone: "
          f"{len(copied)}, stan importu: {state}")
    if state != "finished":
        wrong.append(f"import się nie skończył (stan {state})")
    if len(copied) != len(files) or not files:
        wrong.append(f"skopiowane i sprawdzone {len(copied)} z {len(files)} plików")
    for f in copied:
        copy = os.path.join(destination, f[1])
        try:
            size = os.stat(copy).st_size
        except OSError:
            wrong.append(f"nie ma kopii {copy}")
            continue
        if size != f[2]:
            wrong.append(f"kopia {copy} ma {size} bajtów zamiast {f[2]}")
    if kind == "immich":
        sent = [f for f in files if f[4] == "done"]
        in_album = [f for f in files if f[5]]
        sidecars = [f for f in copied if os.path.exists(os.path.join(destination, f[1]) + ".xmp")]
        print(f"serwer: {server or 'brak'}, album: {album or 'brak'}; wysłane: {len(sent)} "
              f"z {len(files)}, w albumie: {len(in_album)}; kopie z .xmp: {len(sidecars)} "
              f"z {len(copied)}")
        if not server:
            wrong.append("import nie miał wysyłki do Immicha")
        if len(sent) != len(files):
            wrong.append(f"wysłane {len(sent)} z {len(files)} plików")
        if album and len(in_album) != len(files):
            wrong.append(f"w albumie {len(in_album)} z {len(files)} plików")
        if not album:
            wrong.append("import nie miał albumu")
        if len(sidecars) != len(copied):
            wrong.append(f"plik .xmp ma {len(sidecars)} z {len(copied)} kopii")
    if kind == "usuwanie":
        deleted = [f for f in files if f[3] == "deleted_from_card"]
        print(f"usunięte z karty: {len(deleted)}" + (", zapisane w Dzienniku" if deleted_at else ""))
        if not deleted or not deleted_at:
            wrong.append("z karty nic nie usunięto")
    for line in wrong:
        print(f"BŁĄD: {line}")
    return 1 if wrong else 0


def once(log):
    """The log with each line once, and how many times it came; the lines
    of the trials as they are."""
    lines = open(log, encoding="utf-8", errors="replace").read().splitlines()
    times = {}
    for line in lines:
        times[line] = times.get(line, 0) + 1
    shown = set()
    for line in lines:
        if line.startswith("=== "):
            print(line)
        elif line.strip() and line not in shown:
            shown.add(line)
            print(line + (f" (×{times[line]})" if times[line] > 1 else ""))


command = sys.argv[1]
if command == "count":
    count(sys.argv[2])
elif command == "shots":
    shots(float(sys.argv[2]))
elif command == "database":
    sys.exit(database(sys.argv[2], int(sys.argv[3]), sys.argv[4]))
elif command == "once":
    once(sys.argv[2])
PY

say() {
    printf '\n%s\n' "$*" | fold -s -w 78
}

yes_no() {
    while :; do
        printf '%s [tak/nie] ' "$1"
        read -r said || said=nie
        case $said in
            tak | t) return 0 ;;
            nie | n) return 1 ;;
        esac
    done
}

# What is wrong, as typed; the question goes to the terminal.
why() {
    printf 'Co się nie zgadza? ' >&2
    read -r what || what=
    printf '%s' "${what:-bez opisu}"
}

problem() {
    problems="$problems- $*
"
}

# Waits until no harvest process runs.
closed() {
    while pgrep -x harvest > /dev/null; do
        say "Działa Harvest. Zamknij go (wszystkie warianty) i naciśnij Enter."
        read -r _ || exit 1
    done
}

# The mounted cards, a path a line.
cards() {
    [ -d "$media" ] || return 0
    for found in "$media"/*/; do
        found=${found%/}
        if [ -d "$found" ] && findmnt -n --mountpoint "$found" > /dev/null 2>&1; then
            printf '%s\n' "$found"
        fi
    done
}

# Sets card to the one inserted, asking which only when there are more;
# $1 is the card to put in, $2 what it is.
choose_card() {
    while :; do
        list=$(cards)
        if [ -z "$list" ]; then
            say "Włóż $1 i naciśnij Enter."
            read -r _ || exit 1
            continue
        fi
        if [ "$(printf '%s\n' "$list" | wc -l)" -eq 1 ]; then
            card=$list
            echo "karta: $card"
            return
        fi
        say "Włożone karty:"
        printf '%s\n' "$list" | nl -w 2 -s '. '
        printf 'Która z nich to %s? Numer: ' "$2"
        read -r number || exit 1
        case $number in
            *[!0-9]* | "") continue ;;
        esac
        card=$(printf '%s\n' "$list" | sed -n "${number}p")
        [ -n "$card" ] && return
    done
}

# HARVEST-PROBA.TXT on the card, after a "tak" to its path and number of
# files.
mark_card() {
    if [ -e "$card/HARVEST-PROBA.TXT" ]; then
        echo "HARVEST-PROBA.TXT już jest na karcie"
        return 0
    fi
    files=$(python3 -I "$helper" count "$card")
    say "Karta: $card, plików na niej: $files. Próba usunie z niej zaimportowane pliki bezpowrotnie: mają na niej być tylko kopie zdjęć."
    yes_no "Utworzyć na tej karcie plik HARVEST-PROBA.TXT?" || return 1
    echo "Karta do prób Harvest: wolno z niej usuwać." > "$card/HARVEST-PROBA.TXT"
    sync
}

camera() {
    say "Teraz aparat: włóż do niego kartę, przejrzyj zdjęcia, zrób jedno nowe i włóż kartę z powrotem do czytnika."
    yes_no "Aparat pokazał to, co zostało na karcie, i zapisał nowe zdjęcie bez błędu karty?" ||
        problem "aparat: $(why)"
}

# The release variant of the user installation, never another one; its
# output goes to the terminal and to the log.
run_release() {
    printf '\n=== próba %s, %s\n' "$1" "$(date '+%F %T')" >> "$state/wydanie.log"
    echo "uruchamiam $app//$branch; jego wyjście idzie też do $state/wydanie.log"
    flatpak run --user "$app//$branch" < /dev/null 2>&1 | tee -a "$state/wydanie.log" || true
}

# The last import of the release variant since $2, checked for trial $1.
check_database() {
    out=$state/baza-$1.txt
    python3 -I "$helper" database "$database" "$2" "$1" > "$out" || true
    cat "$out"
    while IFS= read -r line; do
        case $line in
            "BŁĄD: "*) problem "${line#BŁĄD: }" ;;
        esac
    done < "$out"
    details=$out
}

trial_3() {
    say "Próba 3: zmiana nazw na kopii katalogu. Program sam, bez okna, ustawia preset „Data i godzina”, zmienia nazwy w kopii, cofa to i zmienia je znowu; katalog jest tylko czytany, bez zmiany czasów dostępu. Wybierz katalog z kilkudziesięcioma zdjęciami prosto z aparatu, najlepiej z RW2, plikami .xmp i filmem."
    last=$(cat "$state/katalog-3" 2> /dev/null || true)
    printf 'Katalog%s: ' "${last:+ [$last]}"
    read -r folder || exit 1
    folder=${folder:-$last}
    if [ -z "$folder" ] || ! [ -d "$folder" ]; then
        problem "nie ma katalogu „$folder”"
        return
    fi
    printf '%s\n' "$folder" > "$state/katalog-3"
    closed
    sh "$here/proba-zmiany-nazw.sh" --auto "$folder" < /dev/null 2>&1 | tee "$state/proba-3.log" || true
    report=$(sed -n 's/^raport: //p' "$state/proba-3.log" | tail -n 1)
    details=$state/proba-3.log
    if [ -z "$report" ] || ! [ -f "$report" ]; then
        problem "skrypt nie napisał raportu"
        return
    fi
    details=$report
    grep -qx 'wynik: udana' "$report" || problem "raport próby nie kończy się „wynik: udana”"
}

trial_1() {
    say "Próba 1: usuwanie i wysuwanie na zapasowej karcie z kopiami, w buildzie debug. W oknie: Importuj, po imporcie „Usuń N plików z karty”, potwierdź, „Wysuń kartę” i zamknij okno; gdy skrypt poprosi, włóż kartę z powrotem i naciśnij Enter."
    closed
    choose_card "zapasową kartę z kopiami zdjęć (nigdy z jedynymi oryginałami)" \
        "zapasowa karta z kopiami zdjęć"
    if ! mark_card; then
        problem "bez HARVEST-PROBA.TXT próba się nie odbyła"
        return
    fi
    sh "$here/proba-usuwania.sh" "$card" 2>&1 | tee "$state/proba-1.log" || true
    report=$(sed -n 's/^raport: \([^;]*\);.*/\1/p' "$state/proba-1.log" | tail -n 1)
    details=$state/proba-1.log
    if [ -z "$report" ] || ! [ -f "$report" ]; then
        problem "skrypt nie napisał raportu"
        return
    fi
    details=$report
    grep -qx 'wszystko się zgadza' "$report" || problem "raport próby nie kończy się „wszystko się zgadza”"
    camera
}

trial_wydanie() {
    say "Instalacja wariantu wydania ($app, gałąź $branch) z lokalnego repozytorium $flatrepo. To inne ID niż Devel: ma osobne ustawienia, bazę i klucz Immicha w ~/.var/app/$app/."
    built=$(ostree --repo="$flatrepo" show "app/$app/x86_64/$branch" 2> /dev/null |
        sed -n 's/^Date: *//p')
    if [ -z "$built" ]; then
        problem "w $flatrepo nie ma app/$app/x86_64/$branch"
        return
    fi
    flatpak --user remote-add --if-not-exists --no-gpg-verify "$remote" "$flatrepo"
    flatpak --user install -y --noninteractive --or-update "$remote" "$app//$branch" ||
        problem "instalacja się nie udała"
    commit=$(flatpak --user info --show-commit "$app//$branch" 2> /dev/null) ||
        problem "wariant wydania nie jest zainstalowany"
    printf 'zbudowany: %s\nzainstalowany: %s, zatwierdzenie %s\n' "$built" "$app//$branch" "$commit" \
        | tee "$state/instalacja.txt"
    details=$state/instalacja.txt
}

trial_4() {
    say "Próba 4: karta z aparatu w wariancie wydania. W Preferencjach → Ogólne ustaw miejsce docelowe na nowy, pusty katalog $destination. Włóż kartę z aparatu, zaznacz część zdjęć i importuj (nic z niej nie usuwaj, to oryginały), potem „Wysuń kartę”, włóż ją ponownie i zamknij okno. Zrzuty ekranu: siatka karty, podsumowanie, karta po ponownym włożeniu, Dziennik."
    closed
    since=$(date +%s)
    run_release 4
    check_database import "$since"
    yes_no "Karta pojawiła się sama w panelu bocznym, z nazwą, rozmiarem i wolnym miejscem?" ||
        problem "panel boczny: $(why)"
    yes_no "Miniatury, pary JPG+RW2 jako jedno ujęcie i pierwsza klatka filmu pokazały się płynnie?" ||
        problem "miniatury: $(why)"
    yes_no "„Wysuń kartę” odmontował kartę, a po ponownym włożeniu zaimportowane miały „Już zaimportowane”?" ||
        problem "wysuwanie i ponowne włożenie: $(why)"
}

trial_2() {
    say "Próba 2: album i pliki .xmp na serwerze Immich, w wariancie wydania. W Preferencjach → Immich wpisz adres serwera i klucz API (asset.upload, album.read, album.create, albumAsset.create), album „Harvest próba {date}” i włącz wysyłanie po imporcie; w Metadanych włącz plik .xmp i wypełnij szablon. Zaimportuj 2–3 zdjęcia z nazwą sesji, poczekaj na „Wysłano N plików” i zamknij okno. Zrzuty: album w Immichu, panel informacji zdjęcia, podsumowanie."
    closed
    since=$(date +%s)
    run_release 2
    check_database immich "$since"
    yes_no "W Immichu jest album „Harvest próba …” z tymi zdjęciami, a w panelu informacji zdjęcia opis z szablonu?" ||
        problem "Immich: $(why)"
}

trial_5() {
    say "Próba 5: usuwanie z karty w wariancie wydania, tylko na zapasowej karcie z kopiami (tej z próby 1); karta z oryginałami wyjęta. W Preferencjach wyłącz wysyłanie do Immicha po imporcie, „Usuwaj dopiero po wysłaniu do Immicha” i „Wysuwaj kartę automatycznie”. Zaimportuj kilka plików, „Usuń N plików z karty”, potwierdź, „Wysuń kartę” i zamknij okno. Zrzuty: bramka przed usunięciem, podsumowanie po nim, wpis w Dzienniku."
    closed
    choose_card "zapasową kartę z kopiami zdjęć (tę z próby 1)" "zapasowa karta z próby 1"
    if ! [ -e "$card/HARVEST-PROBA.TXT" ]; then
        say "Na $card nie ma HARVEST-PROBA.TXT z próby 1."
        if ! yes_no "To na pewno zapasowa karta z samymi kopiami?"; then
            problem "próba się nie odbyła: to nie jest karta z próby 1"
            return
        fi
    fi
    since=$(date +%s)
    run_release 5
    check_database usuwanie "$since"
    yes_no "Przed usunięciem bramka pokazywała „Kopie sprawdzone”, a po nim podsumowanie i Dziennik „Usunięto z karty”?" ||
        problem "usuwanie w oknie: $(why)"
    camera
}

trial_6() {
    say "Próba 6: włożenie karty przy zamkniętym programie. Najpierw sprawdzenie pliku .desktop wariantu wydania i tego, co GNOME ma dla zdjęć z karty."
    desktop=${FLATPAK_USER_DIR:-$HOME/.local/share/flatpak}/exports/share/applications/$app.desktop
    out=$state/desktop.txt
    {
        grep -H '^MimeType=\|^Exec=' "$desktop" 2>&1 || true
        gio mime x-content/image-dcf 2>&1 || true
    } > "$out"
    cat "$out"
    details=$out
    grep -q 'x-content/image-dcf;' "$desktop" 2> /dev/null ||
        problem "plik .desktop nie ma typu x-content/image-dcf"
    grep -v "^$desktop:" "$out" | grep -qF "$app.desktop" ||
        problem "gio mime nie wymienia $app.desktop"
    say "Zamknij Harvest, wyjmij kartę z aparatu i włóż ją znowu. Przy „Pytaj, co zrobić” GNOME ma zaproponować Harvest; gdy dla zdjęć z karty jest ustawiony inny program, otwiera ten program, a Harvest jest na liście w Ustawieniach → Aplikacje → Domyślne aplikacje."
    yes_no "Po włożeniu karty GNOME zaproponował Harvest (albo otworzył ustawiony program), a Harvest otworzył się na tej karcie?" ||
        problem "włożenie karty: $(why)"
}

title() {
    case $1 in
        3) echo "Próba 3: zmiana nazw na kopii katalogu" ;;
        1) echo "Próba 1: usuwanie i wysuwanie na zapasowej karcie" ;;
        wydanie) echo "Instalacja wariantu wydania" ;;
        4) echo "Próba 4: karta z aparatu w wariancie wydania" ;;
        2) echo "Próba 2: album i .xmp w Immichu" ;;
        5) echo "Próba 5: usuwanie w wariancie wydania" ;;
        6) echo "Próba 6: włożenie karty przy zamkniętym programie" ;;
    esac
}

summary() {
    out=$base/raporty/proby-$version-$(date +%Y%m%d-%H%M%S).txt
    {
        echo "Harvest $version, próby na sprzęcie, $(date '+%F %T')"
        for trial in $order; do
            echo
            cat "$state/wynik-$trial" 2> /dev/null || echo "$(title "$trial"): nie zrobiona"
        done
        if [ -f "$state/wydanie.log" ]; then
            echo
            echo "--- wyjście wariantu wydania, każda linia raz"
            python3 -I "$helper" once "$state/wydanie.log"
        fi
    } > "$out"
    say "Wyniki wszystkich prób: $out"
    if wl-copy < "$out" 2> /dev/null; then
        echo "są w schowku"
    fi
    shots=$state/zrzuty.txt
    python3 -I "$helper" shots "$(cat "$state/poczatek")" "$pictures/Zrzuty ekranu" > "$shots"
    python3 -I "$helper" shots "$(cat "$state/poczatek")" "$pictures/Screenshots" >> "$shots"
    if [ -s "$shots" ]; then
        image=$base/raporty/proby-$version-zrzuty.png
        # shellcheck disable=SC2016 # the arguments of the inner shell
        tr '\n' '\0' < "$shots" | xargs -0 sh -c 'magick "$@" -resize "1600x>" -append "$0"' "$image"
        say "Zrzuty ekranu z prób ($(wc -l < "$shots")) w jednym obrazie. Do schowka:"
        echo "wl-copy -t image/png < '$image'"
    fi
    say "Sprzątanie po próbach: sh $here/sprzatanie-po-probach.sh"
}

if [ -z "$start" ]; then
    for trial in $order; do
        if ! [ -f "$state/wynik-$trial" ]; then
            start=$trial
            break
        fi
    done
fi
trial=
trap 'echo; echo "przerwane; dalej: sh $here/proby.sh $trial"; exit 130' INT
if [ -n "$start" ]; then
    going=
    for trial in $order; do
        [ "$trial" = "$start" ] && going=yes
        [ -n "$going" ] || continue
        heading=$(title "$trial")
        printf '\n=== %s\n' "$heading"
        printf '[Enter] zaczynam, p: pomijam, k: kończę na razie '
        read -r go || go=k
        case $go in
            p) continue ;;
            k)
                echo "dalej: sh $here/proby.sh $trial"
                exit 0
                ;;
        esac
        problems='' details=''
        "trial_$trial"
        {
            if [ -z "$problems" ]; then
                echo "$heading: udana"
            else
                echo "$heading: NIEUDANA"
                printf '%s' "$problems"
            fi
            if [ -n "$details" ] && [ -f "$details" ]; then
                echo "--- $details"
                cat "$details"
            fi
        } > "$state/wynik-$trial"
        if [ -z "$problems" ]; then
            say "$heading: udana"
        else
            say "$heading: coś się nie zgadza:"
            printf '%s' "$problems"
        fi
    done
fi
summary
