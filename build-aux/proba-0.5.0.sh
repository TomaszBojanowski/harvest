#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The trials of 0.5.0 by hand, on a real card. The author runs it; nothing
# else may insert the card.
#
# It installs the Flatpak me.bojanowski.Harvest.Devel of the branch test
# from the repository of trials in ~/.cache/harvest/flatpak/repo, or updates
# it, into the installation of trials in ~/.cache/harvest/flatpak/user, and
# runs it with a home and folders of XDG of its own in
# ~/.cache/harvest/proby-0.5.0: its settings, database, key and copies are
# there, and the clock of the camera of the trials (CAMERA, DC-S5M2 by
# default) is corrected by +01:00:00 before the first one. The pictures
# folder of that home is in its .cache/harvest: a debug build renames the
# files of a folder the portal gives only there. It makes sure first that the
# sandbox sees the folder on the disk: in its memory the copies would be gone
# with the window. The installed
# me.bojanowski.Harvest, its settings and its Log stay as they are. Before
# each of the three trials it says what to do and what is to be seen, starts
# the app and, once its window is closed, asks whether it worked and for a
# remark, whatever the answer; they go with their time to
# ~/.cache/harvest/raporty/proby-0.5.0.md. What the app prints goes to the
# terminal and to a file for each run, proby-0.5.0/proba-N-TIME.log. With
# --proba N it goes through that one trial. At the end it asks whether the
# folder of the trials, with the copies, may go; with anything but "tak" it
# stays. With --dry-run it prints the steps and the commands, and runs, asks
# and writes nothing.
#
# Usage: build-aux/proba-0.5.0.sh [--dry-run] [--proba 1|2|3]
# shellcheck disable=SC1111 # the quotation marks of Polish texts
set -eu

dry='' only=''
usage() {
    echo "użycie: build-aux/proba-0.5.0.sh [--dry-run] [--proba 1|2|3]" >&2
    exit 2
}
while [ $# -gt 0 ]; do
    case $1 in
        --dry-run) dry=1 ;;
        --proba)
            case ${2:-} in
                1 | 2 | 3) only=$2 ;;
                *) usage ;;
            esac
            shift
            ;;
        *) usage ;;
    esac
    shift
done

cache=${XDG_CACHE_HOME:-$HOME/.cache}/harvest
app=me.bojanowski.Harvest.Devel
camera=${CAMERA:-DC-S5M2}
ref=$app//test
repo=$cache/flatpak/repo
trial=$cache/proby-0.5.0
home=$trial/home
# The copies: where a debug build may rename files (src/guard.rs).
copies=.cache/harvest/Pictures
report=$cache/raporty/proby-0.5.0.md
# The installation of trials; the runtime comes from the installation of the
# user, which is only read.
export FLATPAK_USER_DIR="$cache/flatpak/user"
export FLATPAK_SYSTEM_DIR="$HOME/.local/share/flatpak"

# step COMMAND...: runs it, or with --dry-run prints it.
step() {
    if [ -n "$dry" ]; then
        printf '  $ %s\n' "$*"
    else
        "$@"
    fi
}

say() {
    printf '%s\n' "$@"
}

# ask TRIAL: whether it worked, and a remark, written down with the time.
ask() {
    if [ -n "$dry" ]; then
        say "  (pyta „działa? [t/n]” i o uwagę, zapisuje obie z czasem w $report)"
        return
    fi
    answer=
    while [ "$answer" != t ] && [ "$answer" != n ]; do
        printf 'działa? [t/n] '
        read -r answer || answer=n
    done
    printf 'uwaga (jedna linia, Enter pomija): '
    read -r note || note=
    result=działa
    [ "$answer" = t ] || result="nie działa"
    result=$result${note:+. Uwaga: $note}
    printf -- '- %s, %s: %s\n' "$(date '+%F %T')" "$1" "$result" >> "$report"
}

# in_home COMMAND...: with the home and the folders of XDG of the trials; in
# the sandbox they are under $home/.var/app/$app.
in_home() {
    HOME=$home XDG_CONFIG_HOME=$home/.config XDG_DATA_HOME=$home/.local/share \
        XDG_CACHE_HOME=$home/.cache XDG_STATE_HOME=$home/.local/state "$@"
}

# wanted N: the trial N is gone through.
wanted() {
    [ -z "$only" ] || [ "$only" = "$1" ]
}

# run N: the app of the trials until its window is closed; what it prints
# goes to a file too.
run() {
    log=$trial/proba-$1-$(date +%Y%m%d-%H%M%S).log
    if [ -n "$dry" ]; then
        say "  $ HOME=$home XDG_CONFIG_HOME=$home/.config XDG_DATA_HOME=$home/.local/share" \
            "    XDG_CACHE_HOME=$home/.cache XDG_STATE_HOME=$home/.local/state flatpak run --user $ref" \
            "    (to, co wypisze, także do $trial/proba-$1-CZAS.log)"
        return
    fi
    printf 'Enter uruchamia Harvest (Devel); po próbie zamknij jego okno. '
    read -r _ || true
    in_home flatpak run --user "$ref" 2>&1 | tee "$log" || true
    say "Dziennik programu: $log" \
        "  ostrzeżenia „exceeds”: $(grep -c ' exceeds ' "$log" || true)," \
        "  „without a current allocation”: $(grep -c 'without a current allocation' "$log" || true)"
}

# pictures: the destination of the trials, on the disk and seen by the
# sandbox; it ends the script when the sandbox does not see it.
pictures() {
    dirs=$home/.config/user-dirs.dirs seen=$home/$copies/.proba
    if [ -n "$dry" ]; then
        say "  $ mkdir -p $home/$copies $home/.config" \
            "  $ echo 'XDG_PICTURES_DIR=\"\$HOME/$copies\"' > $dirs" \
            "  $ touch $seen" \
            "  $ flatpak run --user --command=test $ref -e $seen    (z HOME i XDG jak niżej; bez tego koniec)" \
            "  $ rm $seen"
        return
    fi
    mkdir -p "$home/$copies" "$home/.config"
    # shellcheck disable=SC2016 # $HOME stays as it is in user-dirs.dirs
    printf 'XDG_PICTURES_DIR="$HOME/%s"\n' "$copies" > "$dirs"
    touch "$seen"
    sees=1
    in_home flatpak run --user --command=test "$ref" -e "$seen" || sees=
    rm "$seen"
    if [ -z "$sees" ]; then
        say "Piaskownica nie widzi $home/$copies z dysku: kopie znikłyby" \
            "po zamknięciu programu. Prób nie ma, dopóki to nie działa." >&2
        exit 1
    fi
}

# clock: the correction of the camera in the settings of the trials.
clock() {
    shift_of="{'$camera': int64 3600}"
    if [ -n "$dry" ]; then
        say "  $ flatpak run --user --command=gsettings $ref set me.bojanowski.Harvest clock-shifts \"$shift_of\"" \
            "    (w domu prób; Twoich ustawień nie zmienia)"
        return
    fi
    in_home flatpak run --user --command=gsettings "$ref" \
        set me.bojanowski.Harvest clock-shifts "$shift_of"
    say "Zegar $camera w ustawieniach prób: $(in_home flatpak run --user --command=gsettings "$ref" \
        get me.bojanowski.Harvest clock-shifts)"
}

# clean: the folder of the trials goes once the author says so.
clean() {
    if [ -n "$dry" ]; then
        say "  (pyta, czy usunąć $trial; usuwa tylko po „tak”)"
        return
    fi
    say "" "W $trial są kopie z prób: $(find "$home/$copies" -type f | wc -l) plików," \
        "baza, ustawienia i dzienniki programu. Na karcie wszystko zostało, a wyniki są w $report."
    printf 'Wpisz „tak”, żeby usunąć ten katalog (cokolwiek innego go zostawia): '
    read -r answer || answer=
    if [ "$answer" = tak ]; then
        rm -rf "$trial"
        say "usunięty"
    else
        say "zostaje; później: rm -rf $trial"
    fi
}

if [ "$(id -u)" = 0 ]; then
    echo "nie jako root: uruchom bez sudo" >&2
    exit 2
fi
if [ -z "$dry" ] && ! [ -d "$repo" ]; then
    echo "nie ma repozytorium prób $repo" >&2
    exit 2
fi
if [ -z "$dry" ] && pgrep -x harvest > /dev/null; then
    say "Uwaga: działa już jakiś Harvest. Próby dotyczą okna „Harvest (Devel)”;" \
        "Twojego Harvest skrypt nie zamyka ani nie zmienia."
fi

say "== Flatpak prób: $ref z $repo"
if [ -z "$dry" ]; then
    say "zbudowany: $(ostree --repo="$repo" show "app/$app/x86_64/test" 2> /dev/null |
        sed -n 's/^Date: *//p')"
fi
# Installed before, it is updated from where it came from.
if [ -n "$dry" ]; then
    say "  $ flatpak --user update -y --noninteractive $ref    (gdy jest zainstalowany)" \
        "  $ flatpak --user remote-add --if-not-exists --no-gpg-verify harvest-test file://$repo" \
        "  $ flatpak --user install -y --noninteractive harvest-test $ref    (gdy go nie ma)"
elif flatpak --user info "$ref" > /dev/null 2>&1; then
    flatpak --user update -y --noninteractive "$ref"
else
    flatpak --user remote-add --if-not-exists --no-gpg-verify harvest-test "file://$repo"
    flatpak --user install -y --noninteractive harvest-test "$ref"
fi
if [ -z "$dry" ]; then
    say "zainstalowany: $(flatpak --user info "$ref" | grep -E '^ *(Version|Wersja):' | tr -s ' ')," \
        "commit $(flatpak --user info --show-commit "$ref" | cut -c1-12)"
else
    say "  $ flatpak --user info --show-commit $ref"
fi
pictures
clock
step mkdir -p "$(dirname "$report")"
if [ -z "$dry" ] && ! [ -f "$report" ]; then
    printf '# Próby 0.5.0 na sprzęcie autora\n\n' > "$report"
fi
if [ -z "$dry" ]; then
    printf '\n## Seria %s, %s\n\n' "$(date '+%F %T')" \
        "$(flatpak --user info --show-commit "$ref" | cut -c1-12)" >> "$report"
fi

say "" \
    "Potrzebna jest jedna karta z S5II, na której są zdjęcia i filmy z tego samego dnia." \
    "Całość zajmuje około 10 minut." \
    "Zegar $camera jest już przesunięty o +01:00:00, tylko w ustawieniach prób." \
    "Kopie trafiają na dysk, do $home/$copies, nie do ~/Obrazy." \
    "Jeśli pulpit po włożeniu karty uruchomi Twój zainstalowany Harvest, zamknij go," \
    "zanim cokolwiek zaimportuje (albo na czas prób ustaw sam w Ustawieniach → Nośniki" \
    "wymienne „Pytaj, co zrobić”); skrypt tych ustawień nie zmienia." \
    "Skrypt niczego z karty nie usuwa; nie klikaj „Usuń z karty”."

if wanted 1; then
    say "" "== Próba 1 z 3: filmy przy zmianie nazw z poprawionym zegarem" \
        "Zrób: włóż kartę, zaznacz kilka zdjęć i filmów zrobionych na przemian jednego dnia" \
        "(„Zaznaczenie” → „Odznacz wszystko”, potem klikaj) i zaimportuj je." \
        "Potem „Zmień nazwy” → wybierz katalog Pictures z próby, gotowy wzorzec „Data i godzina”." \
        "Masz zobaczyć: filmy stoją między zdjęciami tak, jak je robiłeś(-aś), a przy zdjęciach" \
        "i filmach jest uwaga „Zegar $camera przesunięty o +01:00:00”." \
        "Zmień nazwy, cofnij zmianę i zamknij okno."
    run 1
    ask "Próba 1: filmy przy zmianie nazw z poprawionym zegarem"
fi

if wanted 2; then
    say "" "== Próba 2 z 3: import samych filmów" \
        "Zrób: na tej samej karcie zaznacz tylko jeden albo dwa filmy, których jeszcze nie" \
        "zaimportowano, i zaimportuj je." \
        "Masz zobaczyć: w podsumowaniu i w szczegółach w Dzienniku zdanie" \
        "„Zegar $camera przesunięty o +01:00:00”. Zamknij okno."
    run 2
    ask "Próba 2: import samych filmów"
fi

if wanted 3; then
    say "" "== Próba 3 z 3: wygląd i duży podgląd" \
        "Zrób: przejdź przez Import, Zmień nazwy i Dziennik; zwężaj i rozszerzaj okno." \
        "Masz zobaczyć: panel boczny od góry do dołu, przełącznik w tym samym miejscu we" \
        "wszystkich widokach, w wąskim oknie na dole; nic nie jest ucięte." \
        "Karta otwiera się na pierwszych zdjęciach, których jeszcze nie zaimportowano." \
        "Potem kliknij zdjęcie dwa razy albo naciśnij na nim Enter: ma się pokazać duże." \
        "Strzałki przechodzą dalej, Spacja zaznacza, Escape zamyka. Sprawdź też film." \
        "Napisz w uwadze, czy duże zdjęcie pojawia się od razu i czy czegoś Ci brakuje." \
        "Zamknij okno."
    run 3
    ask "Próba 3: wygląd i duży podgląd"
fi

say "" "Wyniki: $report" "Dzienniki programu: $trial/proba-*.log"
clean
