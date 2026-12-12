#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The trials of 0.3.0 by hand, on real cards and a real Immich server. The
# author runs it; nothing else may insert the cards or reach the server.
#
# It installs the Flatpak me.bojanowski.Harvest.Devel of the branch test
# from the repository of trials in ~/.cache/harvest/flatpak/repo, or updates
# it, into the installation of trials in ~/.cache/harvest/flatpak/user, and
# runs it with a home and folders of XDG of its own in
# ~/.cache/harvest/proby-0.3.0: its settings, database, key and copies are
# there. The sandbox has the pictures folder of that home only because
# user-dirs.dirs names it: without that, the copies would go to a folder in
# the memory of the sandbox and be gone with the window, so the script makes
# sure first that the sandbox sees the folder on the disk. The installed
# me.bojanowski.Harvest, its settings and its Log stay as they are. Before
# each of the four trials it says what to do and what is to be seen, starts
# the app and, once its window is closed, asks whether it worked; the answers
# go with their time to ~/.cache/harvest/raporty/proby-0.3.0.md.
#
# The label of a card with "&" in its name is not set here: the command is
# only printed. With --dry-run it prints the steps and the commands, and
# runs, asks and writes nothing.
#
# Usage: build-aux/proba-0.3.0.sh [--dry-run]
# shellcheck disable=SC1111 # the quotation marks of Polish texts
set -eu

dry=
case ${1:-} in
    --dry-run) dry=1 ;;
    '') ;;
    *)
        echo "użycie: build-aux/proba-0.3.0.sh [--dry-run]" >&2
        exit 2
        ;;
esac

cache=${XDG_CACHE_HOME:-$HOME/.cache}/harvest
app=me.bojanowski.Harvest.Devel
ref=$app//test
repo=$cache/flatpak/repo
trial=$cache/proby-0.3.0
home=$trial/home
report=$cache/raporty/proby-0.3.0.md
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

# ask TRIAL: whether it worked, written down with the time.
ask() {
    if [ -n "$dry" ]; then
        say "  (pyta „działa? [t/n]” i zapisuje odpowiedź z czasem w $report)"
        return
    fi
    answer=
    while [ "$answer" != t ] && [ "$answer" != n ]; do
        printf 'działa? [t/n] '
        read -r answer || answer=n
    done
    note=
    if [ "$answer" = n ]; then
        printf 'co nie działa (jedna linia, Enter pomija): '
        read -r note || note=
    fi
    if [ "$answer" = t ]; then
        result=działa
    else
        result="nie działa${note:+: $note}"
    fi
    printf -- '- %s, %s: %s\n' "$(date '+%F %T')" "$1" "$result" >> "$report"
}

# in_home COMMAND...: with the home and the folders of XDG of the trials; in
# the sandbox they are under $home/.var/app/$app.
in_home() {
    HOME=$home XDG_CONFIG_HOME=$home/.config XDG_DATA_HOME=$home/.local/share \
        XDG_CACHE_HOME=$home/.cache XDG_STATE_HOME=$home/.local/state "$@"
}

# run: the app of the trials until its window is closed.
run() {
    if [ -n "$dry" ]; then
        say "  $ HOME=$home XDG_CONFIG_HOME=$home/.config XDG_DATA_HOME=$home/.local/share" \
            "    XDG_CACHE_HOME=$home/.cache XDG_STATE_HOME=$home/.local/state flatpak run --user $ref"
        return
    fi
    printf 'Enter uruchamia Harvest (Devel); po próbie zamknij jego okno. '
    read -r _ || true
    in_home flatpak run --user "$ref" || true
}

# pictures: the destination of the trials, on the disk and seen by the
# sandbox; it ends the script when the sandbox does not see it.
pictures() {
    dirs=$home/.config/user-dirs.dirs seen=$home/Pictures/.proba
    if [ -n "$dry" ]; then
        say "  $ mkdir -p $home/Pictures $home/.config" \
            "  $ echo 'XDG_PICTURES_DIR=\"\$HOME/Pictures\"' > $dirs" \
            "  $ touch $seen" \
            "  $ flatpak run --user --command=test $ref -e $seen    (z HOME i XDG jak niżej; bez tego koniec)" \
            "  $ rm $seen"
        return
    fi
    mkdir -p "$home/Pictures" "$home/.config"
    # shellcheck disable=SC2016 # $HOME stays as it is in user-dirs.dirs
    echo 'XDG_PICTURES_DIR="$HOME/Pictures"' > "$dirs"
    touch "$seen"
    sees=1
    in_home flatpak run --user --command=test "$ref" -e "$seen" || sees=
    rm "$seen"
    if [ -z "$sees" ]; then
        say "Piaskownica nie widzi $home/Pictures z dysku: kopie znikłyby" \
            "po zamknięciu programu. Prób nie ma, dopóki to nie działa." >&2
        exit 1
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
step mkdir -p "$(dirname "$report")"
if [ -z "$dry" ] && ! [ -f "$report" ]; then
    printf '# Próby 0.3.0 na sprzęcie autora\n\n' > "$report"
fi
if [ -z "$dry" ]; then
    printf '\n## Seria %s, %s\n\n' "$(date '+%F %T')" \
        "$(flatpak --user info --show-commit "$ref" | cut -c1-12)" >> "$report"
fi

say "" \
    "Kopie trafiają na dysk, do $home/Pictures, nie do ~/Obrazy." \
    "Miejsce docelowe w panelu pokazuje „~/Pictures” i tyle wolnego, ile ma dysk domowy." \
    "Jeśli pulpit po włożeniu karty uruchomi Twój zainstalowany Harvest, zamknij go," \
    "zanim cokolwiek zaimportuje (albo na czas prób ustaw sam w Ustawieniach → Nośniki" \
    "wymienne „Pytaj, co zrobić”); skrypt tych ustawień nie zmienia." \
    "Potrzebne: dwie karty z kilkoma nowymi zdjęciami (A i B) i czytnik albo dwa."

say "" "== Próba 1 z 4: dwie karty naraz" \
    "Zrób: w Preferencjach → Karta włącz „Importuj automatycznie po włożeniu karty”," \
    "zamknij Preferencje, włóż kartę A, a w trakcie jej importu kartę B; wybierz B w panelu." \
    "Masz zobaczyć: nad zdjęciami B baner „Czeka na koniec trwającego importu”; po końcu" \
    "importu A powiadomienie w oknie „Zakończono import z karty A” i import B bez kliknięcia;" \
    "„Pokaż” w tym powiadomieniu otwiera import A w Dzienniku. Potem wyjmij obie karty" \
    "i zamknij okno."
run
ask "Próba 1: dwie karty naraz"

say "" "== Próba 2 z 4: karta sprzed startu" \
    "Zrób: przy zamkniętym oknie włóż kartę z nowymi zdjęciami (inną niż w próbie 1 albo z" \
    "nowym zdjęciem), poczekaj, aż system ją zamontuje, dopiero potem uruchom program." \
    "Import automatyczny jest włączony od próby 1 (ustawienia zostają w domu prób)." \
    "Masz zobaczyć: nad jej zdjęciami baner „Nowe zdjęcia na karcie …” z przyciskiem" \
    "„Importuj”; nic nie rusza samo. „Importuj” zaczyna import nowych zdjęć, a baner znika."
run
ask "Próba 2: karta sprzed startu"

say "" "== Próba 3 z 4: zmiana adresu między https a Tailscale w trakcie wysyłki" \
    "Zrób: Preferencje → Immich: adres https Twojego serwera, klucz API, „Sprawdź połączenie”;" \
    "włącz „Wysyłaj automatycznie po imporcie”; zaimportuj kartę z co najmniej kilkunastoma" \
    "nowymi zdjęciami. W trakcie wysyłki („Wysyłanie N z M”) w Preferencjach wpisz adres" \
    "Tailscale tego samego serwera i zatwierdź go Enterem albo przyciskiem przy polu." \
    "Potem wróć tak samo do adresu https." \
    "Masz zobaczyć: dopóki nie zatwierdzisz, wysyłka idzie dalej; po zatwierdzeniu bieżący plik" \
    "się kończy, a reszta idzie pod nowy adres bez kliknięcia; w Immichu każde zdjęcie raz." \
    "Klucz zapisuje się w domu prób ($trial), nie w Twoim Harvest."
run
ask "Próba 3: zmiana adresu https ↔ Tailscale w trakcie wysyłki"

say "" "== Próba 4 z 4: karta z „&” w nazwie (gdy da się ją ustawić)" \
    "Na karcie zapasowej, odmontowanej, ale w czytniku, nazwę ustawiasz sam," \
    "na przykład (sprawdź urządzenie w lsblk; FAT32 albo exFAT):" \
    "  sudo fatlabel /dev/sdX1 'R&D'" \
    "  sudo exfatlabel /dev/sdX1 'R&D'" \
    "Zrób: z oknem otwartym i importem automatycznym włączonym włóż tę kartę, potem drugą" \
    "kartę w trakcie jej importu; po imporcie wysuń kartę z „&” przyciskiem w panelu." \
    "Masz zobaczyć: „R&D” w panelu bocznym, w powiadomieniu „Zakończono import z karty R&D”" \
    "i w powiadomieniu o wysunięciu, nigdzie „&amp;” ani pustego powiadomienia." \
    "Gdy nie ustawisz takiej nazwy, zamknij okno i odpowiedz n z uwagą „pominięta”."
run
ask "Próba 4: karta z „&” w nazwie"

say "" "Wyniki: $report" \
    "Po próbach: rm -rf $trial"
