# SPDX-License-Identifier: GPL-3.0-or-later

# The desktop file and the metainfo carry the application ID of the profile
# and its name, which is not translated.
of_profile = [
  find_program('sed'),
  '-e', 's|@app_id@|@0@|'.format(app_id),
  '-e', 's|^Name=Harvest$|Name=@0@|'.format(app_name),
  '-e', 's|<name>Harvest</name>|<name>@0@</name>|'.format(app_name),
  '@INPUT@',
]

desktop_file = i18n.merge_file(
  input: configure_file(
    input: base_id + '.desktop.in',
    output: app_id + '.desktop.in',
    command: of_profile,
    capture: true,
  ),
  output: app_id + '.desktop',
  type: 'desktop',
  po_dir: '../po',
  install: true,
  install_dir: datadir / 'applications',
)

# A check whose tool is missing says so: it is skipped, but fails under
# HARVEST_TESTS_STRICT=1, as meson test runs it.
missing_tool = [
  '-c',
  'echo "$1 is missing (README.md)"; [ "${HARVEST_TESTS_STRICT:-}" = 1 ] && exit 1; exit 77',
  'missing',
]

desktop_file_validate = find_program('desktop-file-validate', required: false)
if desktop_file_validate.found()
  test('validate-desktop', desktop_file_validate, args: [desktop_file])
else
  test('validate-desktop', find_program('sh'), args: missing_tool + ['desktop-file-validate'], env: strict)
endif

metainfo_file = i18n.merge_file(
  input: configure_file(
    input: base_id + '.metainfo.xml.in',
    output: app_id + '.metainfo.xml.in',
    command: of_profile,
    capture: true,
  ),
  output: app_id + '.metainfo.xml',
  po_dir: '../po',
  install: true,
  install_dir: datadir / 'metainfo',
)

appstreamcli = find_program('appstreamcli', required: false)
if appstreamcli.found()
  test('validate-metainfo', appstreamcli,
    args: ['validate', '--pedantic', '--no-net', '--explain', metainfo_file],
  )
else
  test('validate-metainfo', find_program('sh'), args: missing_tool + ['appstreamcli'], env: strict)
endif

# The development icon, with stripes, is installed under its own ID; the
# symbolic icon is the same for both profiles, under the ID of each. The
# icon cache is refreshed after installing (gnome.post_install).
icons_dir = datadir / 'icons' / 'hicolor'
install_data(
  'icons/hicolor/scalable/apps/@0@.svg'.format(app_id),
  install_dir: icons_dir / 'scalable' / 'apps',
)
install_data(
  'icons/hicolor/symbolic/apps/@0@-symbolic.svg'.format(base_id),
  install_dir: icons_dir / 'symbolic' / 'apps',
  rename: '@0@-symbolic.svg'.format(app_id),
)

# One schema for both profiles: a development build uses the same settings.
install_data(base_id + '.gschema.xml', install_dir: datadir / 'glib-2.0' / 'schemas')

# Compiled into the build directory for `meson devenv`.
compiled_schemas = gnome.compile_schemas(build_by_default: true, depend_files: files(base_id + '.gschema.xml'))

glib_compile_schemas = find_program('glib-compile-schemas', required: false)
if glib_compile_schemas.found()
  test('validate-schema', glib_compile_schemas, args: ['--strict', '--dry-run', meson.current_source_dir()])
else
  test('validate-schema', find_program('sh'), args: missing_tool + ['glib-compile-schemas'], env: strict)
endif
