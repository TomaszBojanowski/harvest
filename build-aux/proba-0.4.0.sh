#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The trials of 0.4.0 by hand, on a real card. The author runs it; nothing
# else may insert the card.
#
# It installs the Flatpak me.bojanowski.Harvest.Devel of the branch test
# from the repository of trials in ~/.cache/harvest/flatpak/repo, or updates
# it, into the installation of trials in ~/.cache/harvest/flatpak/user, and
# runs it with a home and folders of XDG of its own in
# ~/.cache/harvest/proby-0.4.0: its settings, database, key and copies are
# there. The sandbox has the pictures folder of that home only because
# user-dirs.dirs names it: without that, the copies would go to a folder in
# the memory of the sandbox and be gone with the window, so the script makes
# sure first that the sandbox sees the folder on the disk. The installed
# me.bojanowski.Harvest, its settings and its Log stay as they are. Before
# each of the three trials it says what to do and what is to be seen, starts
# the app and, once its window is closed, asks whether it worked and for a
# remark, whatever the answer; they go with their time to
# ~/.cache/harvest/raporty/proby-0.4.0.md. With --dry-run it prints the steps
# and the commands, and runs, asks and writes nothing.
#
# Usage: build-aux/proba-0.4.0.sh [--dry-run]
# shellcheck disable=SC1111 # the quotation marks of Polish texts
set -eu

dry=
case ${1:-} in
    --dry-run) dry=1 ;;
    '') ;;
    *)
        echo "użycie: build-aux/proba-0.4.0.sh [--dry-run]" >&2
        exit 2
        ;;
esac

cache=${XDG_CACHE_HOME:-$HOME/.cache}/harvest
app=me.bojanowski.Harvest.Devel
ref=$app//test
repo=$cache/flatpak/repo
trial=$cache/proby-0.4.0
home=$trial/home
report=$cache/raporty/proby-0.4.0.md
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
    printf '# Próby 0.4.0 na sprzęcie autora\n\n' > "$report"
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
    "Potrzebna: karta z S5II, na której są zdjęcia i filmy z tego samego dnia." \
    "Skrypt niczego z karty nie usuwa; nie klikaj „Usuń z karty”."

say "" "== Próba 1 z 3: zegar aparatu, zdjęcia i filmy z S5II" \
    "Zrób: włóż kartę i zapamiętaj godziny kilku kolejnych zdjęć i filmów. W Preferencjach →" \
    "Ogólne → „Zegar aparatu” wpisz przy swoim aparacie +01:00:00 (zegar w aparacie zostaw)." \
    "Masz zobaczyć: godziny zdjęć i filmów na karcie są o godzinę późniejsze, filmy stoją" \
    "między zdjęciami w tej samej kolejności co przedtem, a podział na sesje jest ten sam;" \
    "podpowiedź kafelka mówi „Zegar … przesunięty o +01:00:00”." \
    "Potem zaznacz kilka zdjęć i film i zaimportuj je." \
    "Masz zobaczyć: to samo zdanie w podsumowaniu i w szczegółach importu w Dzienniku," \
    "a po powrocie do karty te zdjęcia jako już zaimportowane." \
    "Jeśli na karcie są zdjęcia także z innego aparatu, filmy się nie przesuwają: napisz" \
    "to w uwadze. Zamknij okno."
run
ask "Próba 1: zegar aparatu, zdjęcia i filmy z S5II"

say "" "== Próba 2 z 3: „Zmień nazwy” po zmianie zegara" \
    "Zrób: „Zmień nazwy” → wybierz katalog z próby 1 (w ~/Pictures), gotowy wzorzec" \
    "„Data i godzina”. Przesunięcie +01:00:00 zostało z próby 1." \
    "Masz zobaczyć: nowe nazwy zdjęć z godziną późniejszą o godzinę i uwagę „Zegar …" \
    "przesunięty o +01:00:00”; filmy mają godzinę z aparatu, bez uwagi." \
    "Potem wpisz w Preferencjach z powrotem +00:00:00: nazwy wracają do godzin z aparatu," \
    "a uwaga znika. Zmień nazwy i cofnij zmianę. Zamknij okno."
run
ask "Próba 2: „Zmień nazwy” po zmianie zegara"

say "" "== Próba 3 z 3: nowy pasek tytułowy" \
    "Zrób: obejrzyj okno szerokie, zwężone do około połowy ekranu i najwęższe; przejdź" \
    "przez Import, Zmień nazwy, Dziennik i szczegóły importu; otwórz menu ☰." \
    "Masz zobaczyć: przełącznik z ikonami na środku, menu przed przyciskami okna; w wąskim" \
    "oknie przełącznik na dole, a na środku tytuł; w szczegółach w Dzienniku „Wstecz”" \
    "i tytuł; nic na nic nie nachodzi, także z przyciskiem „Cofnij ostatnią zmianę”." \
    "Napisz w uwadze, czy brakuje Ci nazwy karty i liczby zdjęć w szerokim oknie."
run
ask "Próba 3: nowy pasek tytułowy"

say "" "Wyniki: $report" \
    "Po próbach: rm -rf $trial"
