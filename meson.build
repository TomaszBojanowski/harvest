# SPDX-License-Identifier: GPL-3.0-or-later

project(
  'harvest',
  version: '0.9.0',
  license: 'GPL-3.0-or-later',
  meson_version: '>= 1.6.0',
)

i18n = import('i18n')
gnome = import('gnome')
python = find_program('python3')

# One version in meson.build, Cargo.toml, Cargo.lock and the newest release
# of the metainfo (tests/versions.py, also the test versions).
run_command(python, 'tests' / 'versions.py', meson.project_source_root(), check: true)

base_id = 'me.bojanowski.Harvest'
# The development profile is another application: its own ID, icon and
# database. The settings stay shared.
if get_option('profile') == 'development'
  app_id = base_id + '.Devel'
  app_name = 'Harvest (Devel)'
else
  app_id = base_id
  app_name = 'Harvest'
endif

# GNOME 51 is the minimum.
gtk_dep = dependency('gtk4', version: '>= 4.24')
adw_dep = dependency('libadwaita-1', version: '>= 1.10')
# EXIF; linked by build.rs, checked here so that a missing one shows at setup.
dependency('gexiv2-0.16', version: ['>= 0.16', '< 0.17'])
# Thumbnails: JPEG decoding at a reduced scale, the first frame of a video.
dependency('libturbojpeg')
dependency('gstreamer-1.0', version: '>= 1.24')

cargo = find_program('cargo')
# Used by build.rs to build the resource bundle.
find_program('glib-compile-resources')

prefix = get_option('prefix')
bindir = prefix / get_option('bindir')
datadir = prefix / get_option('datadir')
localedir = prefix / get_option('localedir')

# Under HARVEST_TESTS_STRICT=1 a missing tool fails a check instead of
# skipping it.
strict = ['HARVEST_TESTS_STRICT=1']

subdir('data')
subdir('po')
subdir('src')

# Checks of the source tree; each script says what it checks.
foreach check : ['versions', 'screenshots', 'gettext_extract', 'resources', 'options', 'history', 'spdx', 'work_status', 'pl_spaces', 'plain_pub', 'hidden_cards', 'own_home', 'real_card', 'flatpak_manifests', 'description', 'website', 'phone_paths', 'phone_mask', 'immich_trial', 'gdb_lost_threads']
  test(check.replace('_', '-'), python,
    args: [meson.project_source_root() / 'tests' / check + '.py', meson.project_source_root()],
    env: strict,
  )
endforeach
test('third-party-licenses', python,
  args: [meson.project_source_root() / 'build-aux' / 'third-party-licenses.py', '--check', meson.project_source_root()],
  env: strict,
)
test('translations', find_program('sh'),
  args: [meson.project_source_root() / 'tests' / 'translations.sh', meson.project_source_root() / 'po'],
  env: strict,
)

# The tour of the window on an invisible X server (tests/tour.sh); only
# debug builds have it. It needs the app, its settings schema and its
# translations.
if rust_target == 'debug'
  test('tour', find_program(meson.project_source_root() / 'tests' / 'tour.sh'),
    args: [harvest],
    depends: [harvest, compiled_schemas, translations[0]],
    env: strict + [
      'GSETTINGS_SCHEMA_DIR=' + meson.project_build_root() / 'data',
      'HARVEST_LOCALEDIR=' + meson.project_build_root() / 'po',
    ],
    timeout: 300,
  )
endif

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
})
