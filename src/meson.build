# SPDX-License-Identifier: GPL-3.0-or-later

# The same folder as plain cargo uses (.cargo/config.toml), so that
# nothing is built twice.
cargo_options = [
  '--manifest-path', meson.project_source_root() / 'Cargo.toml',
  '--target-dir', meson.project_build_root() / 'cargo',
]

if get_option('buildtype') == 'release'
  cargo_options += ['--release']
  rust_target = 'release'
else
  rust_target = 'debug'
endif

cargo_env = ['HARVEST_LOCALEDIR=' + localedir, 'HARVEST_APP_ID=' + app_id]

harvest = custom_target(
  'cargo-build',
  build_by_default: true,
  build_always_stale: true,
  output: meson.project_name(),
  console: true,
  install: true,
  install_dir: bindir,
  command: [
    'env', cargo_env,
    cargo, 'build', cargo_options,
    '&&',
    'cp', 'cargo' / rust_target / meson.project_name(), '@OUTPUT@',
  ],
)

test(
  'cargo-test',
  cargo,
  args: ['test', cargo_options],
  env: cargo_env + ['HARVEST_TESTS_STRICT=1'],
  timeout: 600,
)

test(
  'portal',
  find_program(meson.project_source_root() / 'tests' / 'portal.sh'),
  args: [cargo, cargo_options],
  env: cargo_env + ['HARVEST_TESTS_STRICT=1'],
  timeout: 600,
)

test(
  'keyring',
  find_program(meson.project_source_root() / 'tests' / 'keyring.sh'),
  args: [cargo, cargo_options],
  env: cargo_env + ['HARVEST_TESTS_STRICT=1'],
  timeout: 600,
)
