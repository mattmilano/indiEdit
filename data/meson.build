desktop_conf = configuration_data()
desktop_conf.set('icon', base_id)

desktop_file = i18n.merge_file(
  input: configure_file(
    input: '@0@.desktop.in.in'.format(base_id),
    output: '@0@.desktop.in'.format(base_id),
    configuration: desktop_conf,
  ),
  output: '@0@.desktop'.format(base_id),
  type: 'desktop',
  po_dir: meson.project_source_root() / 'po',
  install: true,
  install_dir: datadir / 'applications',
)

desktop_utils = find_program('desktop-file-validate', required: false)
if desktop_utils.found()
  test('Validate desktop file', desktop_utils, args: [desktop_file])
endif

appstream_file = i18n.merge_file(
  input: '@0@.metainfo.xml.in'.format(base_id),
  output: '@0@.metainfo.xml'.format(base_id),
  po_dir: meson.project_source_root() / 'po',
  install: true,
  install_dir: datadir / 'metainfo',
)

appstreamcli = find_program('appstreamcli', required: false)
if appstreamcli.found()
  test(
    'Validate appstream file',
    appstreamcli,
    args: ['validate', '--no-net', '--explain', appstream_file],
  )
endif

# The notices of the libraries built into indiEdit (shown in About too).
install_data(
  'THIRD-PARTY-NOTICES.txt',
  install_dir: datadir / 'doc' / 'indiedit',
)

install_data(
  '@0@.gschema.xml'.format(base_id),
  install_dir: datadir / 'glib-2.0' / 'schemas',
)

compile_schemas = find_program('glib-compile-schemas', required: false)
if compile_schemas.found()
  test(
    'Validate schema file',
    compile_schemas,
    args: ['--strict', '--dry-run', meson.current_source_dir()],
  )
endif

man_conf = configuration_data()
man_conf.set('VERSION', meson.project_version())
install_man(configure_file(
  input: 'indiedit.1.in',
  output: 'indiedit.1',
  configuration: man_conf,
))

subdir('icons')
