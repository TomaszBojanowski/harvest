project(
  'harvest',
  version: '0.1.0',
  license: 'GPL-3.0-or-later',
  meson_version: '>= 1.0.0',
)

i18n = import('i18n')
gnome = import('gnome')

base_id = 'me.bojanowski.Harvest'
# The development profile is another application: its own ID and icon, and
# later its own database. The settings stay shared.
if get_option('profile') == 'development'
  app_id = base_id + '.Devel'
else
  app_id = base_id
endif

# GNOME 50 is the minimum.
gtk_dep = dependency('gtk4', version: '>= 4.22')
adw_dep = dependency('libadwaita-1', version: '>= 1.9')
# EXIF; linked by build.rs, checked here so that a missing one shows at setup.
dependency('gexiv2-0.16', version: ['>= 0.16', '< 0.17'])
# Thumbnails: JPEG decoding at a reduced scale, the first frame of a video.
dependency('libturbojpeg')
dependency('gstreamer-1.0', version: '>= 1.24')

# The widgets and properties of GNOME 51 (the `gnome_51` Cargo feature):
# on by default when libadwaita 1.10 and GTK 4.24 are found.
gnome51 = get_option('gnome51').require(
  adw_dep.version().version_compare('>= 1.10') and gtk_dep.version().version_compare('>= 4.24'),
  error_message: 'the GNOME 51 features need libadwaita 1.10 and GTK 4.24',
).allowed()

cargo = find_program('cargo')
# Used by build.rs to build the resource bundle.
find_program('glib-compile-resources')

prefix = get_option('prefix')
bindir = prefix / get_option('bindir')
datadir = prefix / get_option('datadir')
localedir = prefix / get_option('localedir')

subdir('data')
subdir('po')
subdir('src')

# `meson devenv -C build ./src/harvest` runs the app without installing it,
# with the settings schema and the translations of the build directory.
devenv = environment()
devenv.set('GSETTINGS_SCHEMA_DIR', meson.project_build_root() / 'data')
devenv.set('HARVEST_LOCALEDIR', meson.project_build_root() / 'po')
meson.add_devenv(devenv)

gnome.post_install(
  glib_compile_schemas: true,
  gtk_update_icon_cache: true,
  update_desktop_database: true,
)

summary({
  'Application ID': app_id,
  'GTK': gtk_dep.version(),
  'libadwaita': adw_dep.version(),
  'GNOME 51 features': gnome51,
})
