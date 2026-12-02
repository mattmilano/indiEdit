//! Multiple cursors and column selection: adding carets, every caret typing,
//! deleting and moving together (as one undo), occurrences, lines, columns,
//! and the clipboard.

use super::widget_tests::pump;
use crate::config::Settings;
use crate::editor::cursors;
use crate::editor::EditorView;
use gtk4::gdk::{Key, ModifierType};
use gtk4::prelude::*;

fn press(editor: &EditorView, key: Key, state: ModifierType) -> bool {
    cursors::key_pressed(editor, key, state)
}

fn typed(editor: &EditorView, text: &str) {
    for c in text.chars() {
        let key: Key = unsafe { glib::translate::from_glib(gtk4::gdk::unicode_to_keyval(c as u32)) };
        assert!(press(editor, key, ModifierType::empty()), "typing {c:?}");
    }
}

pub(super) fn check_cursors() {
    let mut settings = Settings::default();
    settings.auto_indent = true;
    settings.auto_close_brackets = true;
    let window = gtk4::Window::new();
    window.set_default_size(600, 400);
    let editor = EditorView::new(&settings);
    window.set_child(Some(&editor));
    window.present();
    pump(100);
    let view = editor.source_view().unwrap();
    view.grab_focus();
    let buffer = editor.text_buffer().unwrap();
    let none = ModifierType::empty();

    // Carets below, at the same place across; typing goes in at each.
    editor.set_text("alpha\nbeta\ngamma\n");
    buffer.place_cursor(&buffer.iter_at_line_offset(0, 2).unwrap());
    cursors::add_vertical(&editor, true);
    cursors::add_vertical(&editor, true);
    assert_eq!(editor.cursor_count(), 3);
    typed(&editor, "X");
    assert_eq!(editor.text(), "alXpha\nbeXta\ngaXmma\n");
    // One undo takes it all back (with one caret again).
    editor.undo();
    assert_eq!(editor.text(), "alpha\nbeta\ngamma\n");
    assert_eq!(editor.cursor_count(), 1);
    editor.redo();
    assert_eq!(editor.text(), "alXpha\nbeXta\ngaXmma\n");
    buffer.place_cursor(&buffer.iter_at_line_offset(0, 3).unwrap());
    cursors::add_vertical(&editor, true);
    cursors::add_vertical(&editor, true);
    // Backspace, and moving: End then typing.
    assert!(press(&editor, Key::BackSpace, none));
    assert_eq!(editor.text(), "alpha\nbeta\ngamma\n");
    assert!(press(&editor, Key::End, none));
    typed(&editor, ";");
    assert_eq!(editor.text(), "alpha;\nbeta;\ngamma;\n");
    // Selecting with Shift, then typing over the selections.
    assert!(press(&editor, Key::Home, none));
    assert!(press(&editor, Key::Right, ModifierType::SHIFT_MASK | ModifierType::CONTROL_MASK));
    typed(&editor, "w");
    assert_eq!(editor.text(), "w;\nw;\nw;\n");
    // Brackets close themselves at each caret; Return indents like the line.
    typed(&editor, "(");
    assert_eq!(editor.text(), "w();\nw();\nw();\n");
    typed(&editor, "a)");
    assert_eq!(editor.text(), "w(a);\nw(a);\nw(a);\n", "the closing one is stepped over");
    // Over a selection at each caret, the pair goes around it, still selected.
    assert!(press(&editor, Key::Left, none));
    assert!(press(&editor, Key::Left, ModifierType::SHIFT_MASK));
    typed(&editor, "[");
    assert_eq!(editor.text(), "w([a]);\nw([a]);\nw([a]);\n");
    typed(&editor, "b");
    assert_eq!(editor.text(), "w([b]);\nw([b]);\nw([b]);\n", "the selection was still there");
    // Escape: back to one caret.
    assert!(press(&editor, Key::Escape, none));
    assert_eq!(editor.cursor_count(), 1);
    assert!(!press(&editor, Key::a, none), "one caret: keys go on as usual");

    editor.set_text("    if x {\n    if y {\n");
    buffer.place_cursor(&buffer.iter_at_line_offset(0, 10).unwrap());
    cursors::add_vertical(&editor, true);
    assert!(press(&editor, Key::Return, none));
    typed(&editor, "z");
    assert_eq!(editor.text(), "    if x {\n    z\n    if y {\n    z\n");
    cursors::clear(&editor);

    // Occurrences: the word first, then each next one, then type over all.
    editor.set_text("foo bar foo baz foo\n");
    buffer.place_cursor(&buffer.iter_at_offset(1));
    cursors::add_next_occurrence(&editor);
    assert_eq!(editor.cursor_count(), 1, "the first selects the word");
    cursors::add_next_occurrence(&editor);
    cursors::add_next_occurrence(&editor);
    assert_eq!(editor.cursor_count(), 3);
    cursors::add_next_occurrence(&editor);
    assert_eq!(editor.cursor_count(), 3, "no more to add");
    typed(&editor, "q");
    assert_eq!(editor.text(), "q bar q baz q\n");
    cursors::clear(&editor);
    editor.set_text("ab x ab y ab\n");
    buffer.select_range(&buffer.iter_at_offset(5), &buffer.iter_at_offset(7));
    cursors::select_all_occurrences(&editor);
    assert_eq!(editor.cursor_count(), 3);
    assert_eq!(cursors::selected_texts(&editor), ["ab", "ab", "ab"]);
    // With nothing selected, the word at the cursor.
    cursors::clear(&editor);
    buffer.place_cursor(&buffer.iter_at_offset(1));
    cursors::select_all_occurrences(&editor);
    assert_eq!(editor.cursor_count(), 3);
    // Copy: a line each; paste: a line to each caret when they match.
    assert!(cursors::copy(&editor));
    cursors::paste_text(&editor, "1\n2\n3");
    assert_eq!(editor.text(), "1 x 2 y 3\n");
    cursors::paste_text(&editor, "!");
    assert_eq!(editor.text(), "1! x 2! y 3!\n");
    cursors::clear(&editor);

    // Split a selection into lines: a caret at each line's end.
    editor.set_text("one\ntwo\nthree\n");
    buffer.select_range(&buffer.start_iter(), &buffer.iter_at_line(2).unwrap());
    cursors::split_into_lines(&editor);
    assert_eq!(editor.cursor_count(), 2, "the line the selection ends at the start of is left out");
    typed(&editor, ",");
    assert_eq!(editor.text(), "one,\ntwo,\nthree\n");
    cursors::clear(&editor);

    // Carets that meet become one.
    editor.set_text("abcdef\n");
    buffer.place_cursor(&buffer.iter_at_offset(2));
    cursors::toggle_at(&editor, &buffer.iter_at_offset(4));
    assert_eq!(editor.cursor_count(), 2);
    assert!(press(&editor, Key::Home, none));
    assert_eq!(editor.cursor_count(), 1);
    // A click with Ctrl+Shift at a caret takes it away again.
    cursors::toggle_at(&editor, &buffer.iter_at_offset(3));
    cursors::toggle_at(&editor, &buffer.iter_at_offset(3));
    assert_eq!(editor.cursor_count(), 1);

    // Column selection, by dragging between two points.
    editor.set_text("abcdef\nab\nabcdefgh\n");
    pump(50);
    let point = |line: i32, column: i32| {
        let rect = view.iter_location(&buffer.iter_at_line_offset(line, column).unwrap());
        (rect.x() + 1, rect.y() + rect.height() / 2)
    };
    cursors::select_column(&editor, point(0, 1), point(2, 4));
    assert_eq!(editor.cursor_count(), 3);
    assert_eq!(cursors::selected_texts(&editor), ["bcd", "b", "bcd"], "a short line gives what it has");
    typed(&editor, "-");
    assert_eq!(editor.text(), "a-ef\na-\na-efgh\n");
    window.destroy();
    pump(50);
}
