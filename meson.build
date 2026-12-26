project(
  'indiedit',
  'rust',
  version: '0.7.2',
  license: 'GPL-3.0-or-later',
  meson_version: '>= 1.0.0',
)

i18n = import('i18n')
gnome = import('gnome')

base_id = 'com.indomitusgroup.indiedit'
version = meson.project_version()

dependency('gtk4', version: '>= 4.14')
dependency('gtksourceview-5', version: '>= 5.10')
dependency('vte-2.91-gtk4', version: '>= 0.74')

prefix = get_option('prefix')
bindir = prefix / get_option('bindir')
datadir = prefix / get_option('datadir')
localedir = prefix / get_option('localedir')
iconsdir = datadir / 'icons'
pkgdatadir = datadir / meson.project_name()

cargo = find_program('cargo')

if get_option('buildtype') == 'release'
  rust_target = 'release'
  cargo_args = '--release'
else
  rust_target = 'debug'
  cargo_args = ''
endif

# Meson installs the binary itself, so a staged install (DESTDIR, as package
# builds use) puts it under the staging root like everything else.
cargo_build = custom_target(
  'cargo-build',
  build_by_default: true,
  build_always_stale: true,
  output: 'indiedit',
  console: true,
  install: true,
  install_dir: bindir,
  install_mode: 'rwxr-xr-x',
  env: {'CARGO_HOME': meson.project_build_root() / 'cargo-home'},
  command: [
    find_program('sh'), '-c',
    # --locked: exactly the versions in Cargo.lock, which is committed, or
    # no build (rather than whatever is newest when it runs).
    'cargo build --locked ' + cargo_args + ' --manifest-path "$1" --target-dir "$2" && cp "$2"/' + rust_target + '/indiedit "$3"',
    '--',
    meson.project_source_root() / 'Cargo.toml',
    meson.project_build_root() / 'target',
    '@OUTPUT@',
  ],
)

subdir('data')
subdir('po')

gnome.post_install(
  gtk_update_icon_cache: true,
  glib_compile_schemas: true,
  update_desktop_database: true,
)
