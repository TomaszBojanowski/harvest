# Harvest

Import photos and videos from camera cards on GNOME. The files stay byte for
byte as the camera wrote them.

## Building

Harvest needs GTK 4.22 and libadwaita 1.9 (GNOME 50) or newer, gexiv2 0.16,
GStreamer 1.24 with a decoder for the videos of the camera, libjpeg-turbo,
Rust 1.92 and Meson. With libadwaita 1.10 and GTK 4.24 (GNOME 51) it also uses
their newer widgets.

    meson setup build -Dprofile=development
    ninja -C build
    meson devenv -C build ./src/harvest

## License

The program is licensed under the GNU General Public License, version 3 or
later (GPL-3.0-or-later). The application icons in `data/icons/` are licensed
under the Creative Commons Attribution-ShareAlike 4.0 International license
(CC-BY-SA-4.0).
