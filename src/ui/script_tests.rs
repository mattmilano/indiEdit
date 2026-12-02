//! Scripts, plugins and filters in a window: their menu and shortcuts,
//! each kind of output, a failing script, scripts run on saving, Apply
//! Filter, and the command palette's list.

use super::widget_tests::{pump, pump_until};
use super::MainWindow;
use crate::config::Settings;
use gtk4::prelude::*;
use std::os::unix::fs::PermissionsExt;

fn script(name: &str, text: &str) {
    let folder = crate::scripts::scripts_folder();
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(name);
    std::fs::write(&path, text).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub(super) fn check_scripts() {
    // (The configuration folder is a test's own by now: see check_projects.)
    let tree = super::test_support::TempTree::new(&[]);
    let marker = tree.path().join("saved-marker");
    let _ = std::fs::remove_dir_all(crate::scripts::scripts_folder());
    let _ = std::fs::remove_dir_all(crate::scripts::plugins_folder());
    script("upper.sh", "#!/bin/sh\n# indiedit-name: Upper Case\ntr a-z A-Z\n");
    script("lines.sh", "#!/bin/sh\n# indiedit-name: Count Lines\n# indiedit-input: document\n# indiedit-output: notice\nwc -l | tr -d ' '\n");
    script("copy.sh", "#!/bin/sh\n# indiedit-name: Copy Out\n# indiedit-output: new\ncat; echo copied\n");
    script("fail.sh", "#!/bin/sh\n# indiedit-name: Fails\necho broken >&2\nexit 2\n");
    script("where.sh", "#!/bin/sh\n# indiedit-name: Where\n# indiedit-input: none\n# indiedit-output: insert\nprintf '%s:%s' \"$INDIEDIT_FILE_NAME\" \"$INDIEDIT_LINE\"\n");
    script(
        "onsave.sh",
        &format!("#!/bin/sh\n# indiedit-name: Mark Saved\n# indiedit-on: save\n# indiedit-output: nothing\ncat > '{}'\n", marker.display()),
    );
    let plugin = crate::scripts::plugins_folder().join("shout");
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::write(
        plugin.join("plugin.toml"),
        "name = \"Shout\"\n[[command]]\nname = \"Report\"\nrun = \"sh -c 'echo report for $INDIEDIT_LANGUAGE'\"\ninput = \"none\"\noutput = \"panel\"\nshortcut = \"<Control><Alt>y\"\nlanguages = [\"c\"]\n",
    )
    .unwrap();

    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.scripttest");
    app.set_flags(gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let window = MainWindow::new(&app, &Settings::default());
    window.present();
    pump(200);
    tree.write("main.c", "hello\nworld\n");
    window.open_file(&tree.path().join("main.c"));
    let editor = window.current_editor().unwrap();
    let buffer = editor.text_buffer().unwrap();
    let run = |id: &str| gio::prelude::ActionGroupExt::activate_action(&window, "run-script", Some(&id.to_variant()));

    // Listed in the palette (and the Tools menu), with the plugin's shortcut.
    let labels: Vec<String> = super::main_window::palette_entries(&window).into_iter().map(|e| e.label).collect();
    assert!(labels.contains(&"Tools \u{25b8} Scripts \u{25b8} Upper Case".to_string()), "{labels:?}");
    assert!(labels.contains(&"Tools \u{25b8} Scripts \u{25b8} Shout \u{25b8} Report".to_string()));
    assert!(labels.contains(&"Edit \u{25b8} Toggle Comment".to_string()));
    assert!(labels.contains(&"Text \u{25b8} Lines \u{25b8} Sort Lines\u{2026}".to_string()), "commands that ask first keep their ellipsis");
    let detailed = gio::Action::print_detailed_name("win.run-script", Some(&"Shout/Report".to_variant()));
    assert_eq!(app.accels_for_action(&detailed), ["<Control><Alt>y"]);

    // A filter: the selection replaced (keeping its lack of a final line break).
    buffer.select_range(&buffer.start_iter(), &buffer.iter_at_offset(5));
    run("Upper Case");
    assert!(pump_until(|| editor.text() == "HELLO\nworld\n", 5000), "{:?}", editor.text());
    // Undone in one step.
    editor.undo();
    assert_eq!(editor.text(), "hello\nworld\n");
    // Nothing selected: the whole document.
    buffer.place_cursor(&buffer.start_iter());
    run("Upper Case");
    assert!(pump_until(|| editor.text() == "HELLO\nWORLD\n", 5000));
    // Inserting at the cursor, from the document's details.
    buffer.place_cursor(&buffer.iter_at_line(1).unwrap());
    run("Where");
    assert!(pump_until(|| editor.text() == "HELLO\nmain.c:2WORLD\n", 5000), "{:?}", editor.text());
    // A new document.
    run("Copy Out");
    assert!(pump_until(|| window.current_editor().is_some_and(|e| e.text().ends_with("copied\n")), 5000));
    assert_eq!(window.current_editor().unwrap().language_id().as_deref(), Some("c"));
    window.open_file(&tree.path().join("main.c"));
    // The plugin's report, in the Output tab.
    run("Shout/Report");
    assert!(pump_until(|| window.script_output_text().is_some_and(|t| t.contains("report for c")), 5000));
    // A failure changes nothing, and says why.
    let before = editor.text();
    run("Fails");
    assert!(pump_until(|| window.script_output_text().is_some_and(|t| t.contains("broken")), 5000));
    assert_eq!(editor.text(), before);

    // Run on saving.
    gio::prelude::ActionGroupExt::activate_action(&window, "save-file", None);
    assert!(pump_until(|| std::fs::read_to_string(&marker).is_ok_and(|t| t == editor.text()), 5000));

    // Apply Filter, with any shell command.
    editor.set_text("b\nc\na");
    buffer.place_cursor(&buffer.start_iter());
    window.apply_filter("sort");
    assert!(pump_until(|| editor.text() == "a\nb\nc", 5000), "{:?}", editor.text());

    // A script added later is picked up.
    script("later.sh", "#!/bin/sh\n# indiedit-name: Added Later\ncat\n");
    window.load_scripts();
    assert!(super::main_window::palette_entries(&window).iter().any(|e| e.label.ends_with("Added Later")));
    window.destroy();
    pump(50);
}
