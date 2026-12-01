//! Macros: playing steps back in a document (typing, keys, commands,
//! pasting, repeats, one undo), and recording, saving, and playing them in a
//! window.

use super::widget_tests::{line_text, pump, pump_until};
use super::MainWindow;
use crate::config::Settings;
use crate::editor::macros::{self, Repeat, Step};
use crate::editor::EditorView;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

fn typed(text: &str) -> Step {
    Step::Type { typed: text.into() }
}

fn key(name: &str) -> Step {
    Step::Key { key: name.into() }
}

/// Play `steps` (`repeat` times) in `editor`, carrying out commands with
/// `run`, and wait for it to finish.
fn play(
    editor: &EditorView,
    steps: &[Step],
    repeat: Repeat,
    run: impl Fn(&str, Option<&glib::Variant>) -> bool + 'static,
) -> Result<u32, String> {
    let result: Rc<RefCell<Option<Result<u32, String>>>> = Rc::default();
    let (editor, steps, slot) = (editor.clone(), steps.to_vec(), result.clone());
    glib::MainContext::default().spawn_local(async move {
        slot.replace(Some(macros::play_repeatedly(&editor, &steps, repeat, &run).await));
    });
    assert!(pump_until(|| result.borrow().is_some(), 5000), "the macro never finished");
    let finished = result.borrow_mut().take().unwrap();
    finished
}

pub(super) fn check_macro_playback() {
    let mut settings = Settings::default();
    settings.auto_indent = true;
    let window = gtk4::Window::new();
    let editor = EditorView::new(&settings);
    window.set_child(Some(&editor));
    window.present();
    editor.set_text("fn main() {\n    let x = 1;\n}\n");
    editor.set_language("rust");
    let buffer = editor.text_buffer().unwrap();
    let none = |_: &str, _: Option<&glib::Variant>| false;

    // Typing closes brackets as the keyboard does; Return indents like the
    // line; Ctrl+Shift+Left selects a word; Delete, Backspace, Home, End.
    buffer.place_cursor(&buffer.iter_at_line_offset(1, 14).unwrap());
    let steps = [typed("\nfoo(1"), key("End"), typed(";"), key("Ctrl+Shift+Left"), typed("bar"), key("Home"), key("Delete"), key("Backspace")];
    assert_eq!(play(&editor, &steps, Repeat::Times(1), none), Ok(1));
    // Return indented the new line; "(" brought ")"; Ctrl+Shift+Left took
    // ");" (a word to GTK); Home went to the start, so Backspace joined.
    assert_eq!(editor.text(), "fn main() {\n    let x = 1;   foo(1bar\n}\n");
    // One undo takes the whole run back.
    editor.undo();
    assert_eq!(editor.text(), "fn main() {\n    let x = 1;\n}\n");

    // Commands run as the window would run them; a missing one stops it.
    let commented: Rc<RefCell<Vec<String>>> = Rc::default();
    let seen = commented.clone();
    let target = editor.clone();
    let run = move |name: &str, _: Option<&glib::Variant>| -> bool {
        seen.borrow_mut().push(name.to_string());
        match name {
            "toggle-comment" => target.toggle_comment(),
            "duplicate-line" => target.duplicate_line(),
            _ => return false,
        }
        true
    };
    editor.set_text("one\ntwo\nthree\nfour\n");
    buffer.place_cursor(&buffer.start_iter());
    // To the end: comment each line and step down, as often as it takes.
    let steps = [Step::Action { action: "toggle-comment".into(), parameter: None }, key("Down")];
    // (Stopping on reaching the end: the empty last line is left alone.)
    assert_eq!(play(&editor, &steps, Repeat::ToEnd, run.clone()), Ok(4));
    assert_eq!(editor.text(), "// one\n// two\n// three\n// four\n");
    editor.undo();
    assert_eq!(editor.text(), "one\ntwo\nthree\nfour\n");
    // A number of times.
    buffer.place_cursor(&buffer.start_iter());
    let steps = [key("End"), typed("!"), key("Down")];
    assert_eq!(play(&editor, &steps, Repeat::Times(2), none), Ok(2));
    assert_eq!(line_text(&editor, 0), "one!");
    assert_eq!(line_text(&editor, 1), "two!");
    assert_eq!(line_text(&editor, 2), "three");
    let wrong = [Step::Action { action: "no-such-thing".into(), parameter: None }];
    assert!(play(&editor, &wrong, Repeat::Times(1), run).unwrap_err().contains("no-such-thing"));
    assert!(play(&editor, &[key("Ctrl+Nowhere")], Repeat::Times(1), none).is_err());

    // Tab indents to the next stop; Shift+Tab takes it back.
    editor.set_text("ab\n");
    buffer.place_cursor(&buffer.iter_at_line_offset(0, 2).unwrap());
    assert_eq!(play(&editor, &[key("Tab"), typed("c")], Repeat::Times(1), none), Ok(1));
    assert_eq!(line_text(&editor, 0), "ab  c");
    assert_eq!(play(&editor, &[key("Home"), key("Tab"), key("Shift+Tab")], Repeat::Times(1), none), Ok(1));
    assert_eq!(line_text(&editor, 0), "ab  c");

    // Pasting waits for the clipboard before going on.
    editor.set_text("copy me|");
    let target = editor.clone();
    let clipboard = move |name: &str, _: Option<&glib::Variant>| -> bool {
        match name {
            "select-all" => target.select_all(),
            "copy" => target.copy(),
            "paste" => target.paste(),
            _ => return false,
        }
        true
    };
    let action = |name: &str| Step::Action { action: name.into(), parameter: None };
    let steps = [action("select-all"), action("copy"), key("Ctrl+End"), action("paste"), typed("!")];
    assert_eq!(play(&editor, &steps, Repeat::Times(1), clipboard), Ok(1));
    assert_eq!(editor.text(), "copy me|copy me|!");
    window.destroy();
    pump(50);
}

/// In a window: recording commands (not file ones), the status bar, saving
/// a macro, and playing it from the menu.
pub(super) fn check_macro_window() {
    let tree = super::test_support::TempTree::new(&[]);
    macros::use_library_path(tree.path().join("macros.toml"));
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.macrotest");
    app.set_flags(gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let window = MainWindow::new(&app, &Settings::default());
    window.present();
    pump(200);
    let editor = window.current_editor().unwrap();
    editor.set_text("alpha\nbeta\n");
    let buffer = editor.text_buffer().unwrap();
    buffer.place_cursor(&buffer.start_iter());

    window.set_macro_recording(true);
    assert!(macros::is_recording());
    assert!(window.status_bar_for_test().shows_recording());
    gio::prelude::ActionGroupExt::activate_action(&window, "toggle-comment", None);
    gio::prelude::ActionGroupExt::activate_action(&window, "toggle-sidebar", None);
    gio::prelude::ActionGroupExt::activate_action(&window, "duplicate-line", None);
    window.set_macro_recording(false);
    assert!(!window.status_bar_for_test().shows_recording());
    let recorded = macros::last();
    assert_eq!(
        recorded,
        [
            Step::Action { action: "toggle-comment".into(), parameter: None },
            Step::Action { action: "duplicate-line".into(), parameter: None },
        ],
        "editing commands only"
    );
    assert_eq!(editor.text(), "// alpha\n// alpha\nbeta\n");

    // Saved, listed, and played from the menu.
    assert_eq!(window.saved_macro_labels(), ["No Saved Macros"]);
    window.save_macro("Comment and copy", recorded);
    assert_eq!(window.saved_macro_labels(), ["Comment and copy"]);
    assert!(std::fs::read_to_string(tree.path().join("macros.toml")).unwrap().contains("Comment and copy"));
    editor.set_text("gamma\n");
    buffer.place_cursor(&buffer.start_iter());
    gio::prelude::ActionGroupExt::activate_action(&window, "play-saved-macro", Some(&"Comment and copy".to_variant()));
    assert!(pump_until(|| editor.text() == "// gamma\n// gamma\n", 3000), "{:?}", editor.text());
    // Play Macro plays the one recorded last.
    macros::set_last(vec![key("Ctrl+Home"), typed("> ")]);
    gio::prelude::ActionGroupExt::activate_action(&window, "play-macro", None);
    assert!(pump_until(|| editor.text().starts_with("> // gamma"), 3000), "{:?}", editor.text());
    window.destroy();
    pump(50);
}
