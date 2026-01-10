project(
  'inditext',
  'rust',
  version: '0.1.0',
  license: 'GPL-3.0-or-later',
  meson_version: '>= 1.0.0',
)

i18n = import('i18n')
gnome = import('gnome')

base_id = 'org.inditext.IndiText'
version = meson.project_version()

dependency('gtk4', version: '>= 4.14')
dependency('libadwaita-1', version: '>= 1.5')
dependency('gtksourceview-5', version: '>= 5.10')
dependency('vte-2.91-gtk4', version: '>= 0.74')

prefix = get_option('prefix')
bindir = prefix / get_option('bindir')
datadir = prefix / get_option('datadir')
localedir = prefix / get_option('localedir')
iconsdir = datadir / 'icons'
pkgdatadir = datadir / meson.project_name()

cargo = find_program('cargo')
cargo_env = environment()
cargo_env.set('CARGO_HOME', meson.project_build_root() / 'cargo-home')

if get_option('buildtype') == 'release'
  rust_target = 'release'
  cargo_args = ['--release']
else
  rust_target = 'debug'
  cargo_args = []
endif

cargo_build = custom_target(
  'cargo-build',
  build_by_default: true,
  build_always_stale: true,
  output: 'inditext',
  console: true,
  command: [
    'env', cargo_env,
    cargo, 'build',
    cargo_args,
    '--manifest-path', meson.project_source_root() / 'Cargo.toml',
    '--target-dir', meson.project_build_root() / 'target',
    '&&',
    'cp', meson.project_build_root() / 'target' / rust_target / 'inditext', '@OUTPUT@',
  ],
)

install_data(
  meson.project_build_root() / 'inditext',
  install_dir: bindir,
  install_mode: 'rwxr-xr-x',
)

subdir('data')
subdir('po')

gnome.post_install(
  gtk_update_icon_cache: true,
  glib_compile_schemas: true,
  update_desktop_database: true,
)
