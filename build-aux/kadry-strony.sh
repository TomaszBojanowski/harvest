#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The four windows of the steps of the website, from the photos in FOLDER,
# by build-aux/zrzuty-sklepu.sh with STEPS=1, in the light and the dark
# style, in English and in Polish. In OUT, as the screenshots of the
# website are (build-aux/zrzuty-strony.sh), 1400 px wide, with transparent
# corners:
#
#   harvest-stillSUFFIX.webp  the photos of the card, by the first step and
#                             at the top of the README;
#   importSUFFIX.webp         the import under way;
#   uploadSUFFIX.webp         the summary while it uploads;
#   free-spaceSUFFIX.webp     the deletion offered.
#
# Usage: build-aux/kadry-strony.sh FOLDER OUT (OUT is website/animation)
set -eu
photos=$(cd "$1" && pwd)
out=$(mkdir -p "$2" && cd "$2" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for ui in en pl; do
    for style in light dark; do
        STEPS=1 STYLE=$style UI=$ui sh "$(dirname "$0")/zrzuty-sklepu.sh" "$photos" "$work" > /dev/null
        echo "$out: the windows of the steps, $style, $ui"
    done
done
cp "$work"/*.webp "$out/"
