//! Multiple cursors and column selection: carets beside the view's own,
//! each typing, deleting, moving and selecting as the keys say, together,
//! as one change that Undo takes back.

use super::caret_view::{Caret, CaretView};
use super::EditorView;
use gtk4::prelude::*;
use sourceview5::prelude::*;

/// Where a caret is: its position, and where its selection starts.
#[derive(Clone, Copy, Debug)]
struct Spot {
    insert: i32,
    anchor: i32,
}

/// A caret to work on: the view's own, or one of the others.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Which {
    Primary,
    Extra(usize),
}

fn view_of(editor: &EditorView) -> Option<CaretView> {
    editor.source_view().and_then(|v| v.downcast::<CaretView>().ok())
}

/// How many carets the document has (1 without extra ones).
pub fn count(editor: &EditorView) -> usize {
    view_of(editor).map(|v| v.carets().len() + 1).unwrap_or(1)
}

/// Whether there are carets besides the view's own.
pub fn active(editor: &EditorView) -> bool {
    count(editor) > 1
}

fn spot(view: &CaretView, which: Which) -> Spot {
    let buffer = view.buffer();
    let (insert, anchor) = match which {
        Which::Primary => (buffer.get_insert(), buffer.selection_bound()),
        Which::Extra(i) => {
            let carets = view.carets();
            (carets[i].insert.clone(), carets[i].anchor.clone())
        }
    };
    Spot { insert: buffer.iter_at_mark(&insert).offset(), anchor: buffer.iter_at_mark(&anchor).offset() }
}

fn put(view: &CaretView, which: Which, insert: &gtk4::TextIter, anchor: &gtk4::TextIter) {
    let buffer = view.buffer();
    match which {
        Which::Primary => buffer.select_range(insert, anchor),
        Which::Extra(i) => {
            let carets = view.carets();
            buffer.move_mark(&carets[i].anchor, anchor);
            buffer.move_mark(&carets[i].insert, insert);
        }
    }
}

fn all(view: &CaretView) -> Vec<Which> {
    std::iter::once(Which::Primary).chain((0..view.carets().len()).map(Which::Extra)).collect()
}

fn x_memory(view: &CaretView, which: Which) -> Option<i32> {
    match which {
        Which::Primary => view.primary_x().get(),
        Which::Extra(i) => view.carets()[i].x.get(),
    }
}

fn remember_x(view: &CaretView, which: Which, x: Option<i32>) {
    match which {
        Which::Primary => view.primary_x().set(x),
        Which::Extra(i) => view.carets()[i].x.set(x),
    }
}

/// Add a caret at `insert`, selecting from `anchor`.
fn add(view: &CaretView, insert: &gtk4::TextIter, anchor: &gtk4::TextIter) {
    let buffer = view.buffer();
    let caret = Caret {
        insert: buffer.create_mark(None, insert, false),
        anchor: buffer.create_mark(None, anchor, false),
        x: std::cell::Cell::new(None),
    };
    view.carets_mut().push(caret);
}

/// Back to the view's own caret alone.
pub fn clear(editor: &EditorView) {
    let Some(view) = view_of(editor) else { return };
    let buffer = view.buffer();
    let carets: Vec<Caret> = view.carets_mut().drain(..).collect();
    for caret in carets {
        buffer.delete_mark(&caret.insert);
        buffer.delete_mark(&caret.anchor);
    }
    changed(editor);
}

/// After carets change: merge any that met, redraw, and tell the status bar.
fn changed(editor: &EditorView) {
    let Some(view) = view_of(editor) else { return };
    let buffer = view.buffer();
    // Carets that now overlap become one (the first of them).
    let mut taken: Vec<(i32, i32)> = Vec::new();
    let primary = spot(&view, Which::Primary);
    taken.push((primary.insert.min(primary.anchor), primary.insert.max(primary.anchor)));
    let mut index = 0;
    while index < view.carets().len() {
        let s = spot(&view, Which::Extra(index));
        let range = (s.insert.min(s.anchor), s.insert.max(s.anchor));
        let overlaps = taken.iter().any(|(a, b)| {
            range == (*a, *b) || (range.0 < *b && *a < range.1) || (range.0 == range.1 && range.0 >= *a && range.0 <= *b && a != b)
        });
        if overlaps {
            let caret = view.carets_mut().remove(index);
            buffer.delete_mark(&caret.insert);
            buffer.delete_mark(&caret.anchor);
        } else {
            taken.push(range);
            index += 1;
        }
    }
    editor.block_completion_for_cursors(!view.carets().is_empty());
    view.queue_draw();
    editor.notify_cursor_moved();
}

// ------------------------------------------------------ adding carets --

/// Add a caret on the line above the topmost caret (or below the
/// bottommost), at the same place across.
pub fn add_vertical(editor: &EditorView, below: bool) {
    let Some(view) = view_of(editor) else { return };
    let buffer = view.buffer();
    let carets = all(&view);
    let edge = carets
        .iter()
        .map(|w| (*w, buffer.iter_at_offset(spot(&view, *w).insert)))
        .reduce(|a, b| if (b.1.offset() > a.1.offset()) == below { b } else { a });
    let Some((which, from)) = edge else { return };
    let x = x_memory(&view, which).unwrap_or_else(|| view.iter_location(&from).x());
    let mut line = from;
    let moved = if below { view.forward_display_line(&mut line) } else { view.backward_display_line(&mut line) };
    if !moved || line.line() == from.line() && line.offset() == from.offset() {
        return;
    }
    let target = at_x(&view, &line, x);
    add(&view, &target, &target);
    let last = view.carets().len() - 1;
    view.carets()[last].x.set(Some(x));
    remember_x(&view, which, Some(x));
    changed(editor);
    view.scroll_to_iter(&mut target.clone(), 0.0, false, 0.0, 0.0);
}

/// The place on the display line starting at `line` nearest to `x`. (By
/// each place's own position, which the view works out when asked, rather
/// than by height down the text, which it may not have yet.)
fn at_x(view: &CaretView, line: &gtk4::TextIter, x: i32) -> gtk4::TextIter {
    let mut end = *line;
    if !view.forward_display_line_end(&mut end) || end.line() != line.line() {
        end = *line;
        if !end.ends_line() {
            end.forward_to_line_end();
        }
    }
    let (mut best, mut distance) = (*line, i32::MAX);
    let mut at = *line;
    loop {
        let across = view.iter_location(&at).x();
        if (across - x).abs() < distance {
            best = at;
            distance = (across - x).abs();
        }
        if across > x || at.offset() >= end.offset() || !at.forward_cursor_position() {
            break;
        }
    }
    best
}

/// The text the newest caret selects, or the word at the view's caret
/// (selected first, when nothing is).
fn wanted_text(editor: &EditorView, view: &CaretView) -> Option<String> {
    let buffer = view.buffer();
    let newest = view.carets().len().checked_sub(1).map(Which::Extra).unwrap_or(Which::Primary);
    let s = spot(view, newest);
    if s.insert != s.anchor {
        let (a, b) = (buffer.iter_at_offset(s.insert), buffer.iter_at_offset(s.anchor));
        return Some(buffer.text(&a, &b, false).to_string());
    }
    if newest != Which::Primary {
        return None;
    }
    // Nothing selected: select the word at the caret.
    let at = buffer.iter_at_offset(s.insert);
    let (mut start, mut end) = (at, at);
    if !start.starts_word() {
        start.backward_word_start();
    }
    if !end.ends_word() {
        end.forward_word_end();
    }
    if start.offset() >= end.offset() || !(start.inside_word() || start.starts_word()) {
        editor.notice_for_cursors("Put the cursor in a word, or select text, first");
        return None;
    }
    buffer.select_range(&end, &start);
    changed(editor);
    None
}

/// Add a caret selecting the next place the selected text (or the word at
/// the cursor) appears, round to the start at the end.
pub fn add_next_occurrence(editor: &EditorView) {
    let Some(view) = view_of(editor) else { return };
    let Some(wanted) = wanted_text(editor, &view) else { return };
    let buffer = view.buffer();
    let newest = view.carets().len().checked_sub(1).map(Which::Extra).unwrap_or(Which::Primary);
    let s = spot(&view, newest);
    let after = buffer.iter_at_offset(s.insert.max(s.anchor));
    let taken: Vec<i32> = all(&view).into_iter().map(|w| spot(&view, w)).map(|s| s.insert.min(s.anchor)).collect();
    let search = |from: &gtk4::TextIter, limit: Option<&gtk4::TextIter>| {
        let mut from = *from;
        while let Some((start, end)) = from.forward_search(&wanted, gtk4::TextSearchFlags::empty(), limit) {
            if !taken.contains(&start.offset()) {
                return Some((start, end));
            }
            from = end;
        }
        None
    };
    let found = search(&after, None).or_else(|| search(&buffer.start_iter(), Some(&after)));
    match found {
        Some((start, end)) => {
            add(&view, &end, &start);
            changed(editor);
            view.scroll_to_iter(&mut end.clone(), 0.1, false, 0.0, 0.0);
        }
        None => editor.notice_for_cursors("No more places to add"),
    }
}

/// A caret selecting every place the selected text (or the word at the
/// cursor) appears.
pub fn select_all_occurrences(editor: &EditorView) {
    let Some(view) = view_of(editor) else { return };
    let buffer = view.buffer();
    if buffer.selection_bounds().is_none() {
        // Nothing selected: the word at the cursor, selected first.
        wanted_text(editor, &view);
        if buffer.selection_bounds().is_none() {
            return;
        }
    }
    let s = spot(&view, Which::Primary);
    let (a, b) = (buffer.iter_at_offset(s.insert.min(s.anchor)), buffer.iter_at_offset(s.insert.max(s.anchor)));
    let wanted = buffer.text(&a, &b, false).to_string();
    if wanted.is_empty() {
        return;
    }
    let primary_start = a.offset();
    clear(editor);
    let mut from = buffer.start_iter();
    while let Some((start, end)) = from.forward_search(&wanted, gtk4::TextSearchFlags::empty(), None) {
        if start.offset() != primary_start {
            add(&view, &end, &start);
        }
        from = end;
    }
    changed(editor);
}

/// A caret at the end of each line the selection covers.
pub fn split_into_lines(editor: &EditorView) {
    let Some(view) = view_of(editor) else { return };
    let buffer = view.buffer();
    let Some((start, end)) = buffer.selection_bounds() else {
        editor.notice_for_cursors("Select some lines first");
        return;
    };
    if start.line() == end.line() {
        return;
    }
    clear(editor);
    let last = if end.starts_line() { end.line() - 1 } else { end.line() };
    let mut first_end = start;
    if !first_end.ends_line() {
        first_end.forward_to_line_end();
    }
    buffer.place_cursor(&first_end);
    for line in start.line() + 1..=last {
        let Some(mut at) = buffer.iter_at_line(line) else { continue };
        if !at.ends_line() {
            at.forward_to_line_end();
        }
        add(&view, &at, &at);
    }
    changed(editor);
}

/// A caret added (or, if one is there, taken away) at `at`.
pub fn toggle_at(editor: &EditorView, at: &gtk4::TextIter) {
    let Some(view) = view_of(editor) else { return };
    let buffer = view.buffer();
    let existing = (0..view.carets().len()).find(|i| spot(&view, Which::Extra(*i)).insert == at.offset());
    match existing {
        Some(i) => {
            let caret = view.carets_mut().remove(i);
            buffer.delete_mark(&caret.insert);
            buffer.delete_mark(&caret.anchor);
        }
        None if spot(&view, Which::Primary).insert == at.offset() => return,
        None => add(&view, at, at),
    }
    changed(editor);
}

/// Column selection, from one point to another (in the view's buffer
/// coordinates): a caret on each line between, selecting across between the
/// two points.
pub fn select_column(editor: &EditorView, from: (i32, i32), to: (i32, i32)) {
    let Some(view) = view_of(editor) else { return };
    let (Some(top), Some(bottom)) = (view.iter_at_location(from.0, from.1.min(to.1)), view.iter_at_location(from.0, from.1.max(to.1))) else { return };
    clear(editor);
    let mut line = top;
    line.set_line_offset(0);
    let mut first = true;
    loop {
        let anchor = at_x(&view, &line, from.0);
        let insert = at_x(&view, &line, to.0);
        if first {
            view.buffer().select_range(&insert, &anchor);
            first = false;
        } else {
            add(&view, &insert, &anchor);
        }
        if line.line() >= bottom.line() || !view.forward_display_line(&mut line) {
            break;
        }
    }
    changed(editor);
}

// ------------------------------------------------------------ editing --

/// The text indenting the line `at` is on, up to `at`.
fn leading_space(buffer: &gtk4::TextBuffer, at: &gtk4::TextIter) -> String {
    let mut start = *at;
    start.set_line_offset(0);
    buffer.text(&start, at, false).chars().take_while(|c| *c == ' ' || *c == '\t').collect()
}

/// Replace each caret's selection by what `edit` puts at it, and put the
/// caret after it (or as `edit` says).
fn edit_each(editor: &EditorView, view: &CaretView, edit: impl Fn(&gtk4::TextBuffer, gtk4::TextIter, gtk4::TextIter) -> Option<(i32, i32)>) {
    let buffer = view.buffer();
    buffer.begin_user_action();
    for which in all(view) {
        let s = spot(view, which);
        let (start, end) = (buffer.iter_at_offset(s.insert.min(s.anchor)), buffer.iter_at_offset(s.insert.max(s.anchor)));
        if let Some((insert, anchor)) = edit(&buffer, start, end) {
            let (i, a) = (buffer.iter_at_offset(insert), buffer.iter_at_offset(anchor));
            put(view, which, &i, &a);
        }
        remember_x(view, which, None);
    }
    buffer.end_user_action();
    changed(editor);
    view.scroll_mark_onscreen(&buffer.get_insert());
}

/// Insert `text` at each caret, in place of its selection.
pub fn insert_each(editor: &EditorView, text: &str) {
    let Some(view) = view_of(editor) else { return };
    edit_each(editor, &view, |buffer, mut start, mut end| {
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut start, text);
        None
    });
}

/// Type `c` at each caret, closing brackets and quotes as typing does
/// (see [`super::brackets`]).
fn type_each(editor: &EditorView, view: &CaretView, c: char) {
    use super::brackets::Typed;
    let closing = editor.closing();
    let language = editor.language_id();
    edit_each(editor, view, |buffer, mut start, mut end| {
        let had_selection = start != end;
        // An opening one typed over a selection goes around it, which stays
        // selected.
        if let Some(close) = closing.surround(c).filter(|_| had_selection) {
            let (from, to) = (start.offset(), end.offset());
            buffer.insert(&mut buffer.iter_at_offset(to), &close.to_string());
            buffer.insert(&mut buffer.iter_at_offset(from), &c.to_string());
            return Some((to + 1, from + 1));
        }
        buffer.delete(&mut start, &mut end);
        let mut line_start = start;
        line_start.set_line_offset(0);
        let line_before = buffer.text(&line_start, &start, false);
        let after = (!start.is_end()).then(|| start.char());
        let what = if had_selection {
            Typed::Plain
        } else {
            super::brackets::typed(c, &line_before, after, language.as_deref(), &closing)
        };
        match what {
            Typed::StepOver => {
                let over = start.offset() + 1;
                Some((over, over))
            }
            Typed::Pair(close) => {
                let at = start.offset();
                buffer.insert(&mut start, &format!("{}{}", c, close));
                Some((at + 1, at + 1))
            }
            Typed::Plain => {
                buffer.insert(&mut start, &c.to_string());
                None
            }
        }
    });
}

fn newline_each(editor: &EditorView, view: &CaretView) {
    let indent_too = view.is_auto_indent();
    edit_each(editor, view, |buffer, mut start, mut end| {
        buffer.delete(&mut start, &mut end);
        let indent = if indent_too { leading_space(buffer, &start) } else { String::new() };
        buffer.insert(&mut start, &format!("\n{}", indent));
        None
    });
}

fn tab_each(editor: &EditorView, view: &CaretView) {
    let (use_tabs, width) = editor.indentation();
    edit_each(editor, view, |buffer, mut start, mut end| {
        buffer.delete(&mut start, &mut end);
        let text = if use_tabs {
            "\t".to_string()
        } else {
            let column = start.line_offset() as u32;
            " ".repeat((width - column % width.max(1)) as usize)
        };
        buffer.insert(&mut start, &text);
        None
    });
}

/// Take one level of indentation off each caret's line.
fn unindent_each(editor: &EditorView, view: &CaretView) {
    let (_, width) = editor.indentation();
    edit_each(editor, view, |buffer, start, _| {
        let mut line = start;
        line.set_line_offset(0);
        let mut stop = line;
        let mut taken = 0;
        while taken < width && (stop.char() == ' ' || stop.char() == '\t') {
            let was_tab = stop.char() == '\t';
            stop.forward_char();
            taken += 1;
            if was_tab {
                break;
            }
        }
        if stop.offset() > line.offset() {
            buffer.delete(&mut line, &mut stop);
        }
        None
    });
}

/// Delete at each caret: its selection, or else what is before it (or
/// after it), a character or a word.
fn delete_each(editor: &EditorView, view: &CaretView, forward: bool, word: bool) {
    edit_each(editor, view, |buffer, mut start, mut end| {
        if start == end {
            if forward {
                if word { end.forward_word_end(); } else { end.forward_cursor_position(); }
            } else if word {
                start.backward_word_start();
            } else {
                start.backward_cursor_position();
            }
        }
        buffer.delete(&mut start, &mut end);
        None
    });
}

/// Move each caret as `key` says, selecting as it goes with `extend`.
fn move_each(editor: &EditorView, view: &CaretView, key: gtk4::gdk::Key, word: bool, extend: bool) {
    use gtk4::gdk::Key;
    let buffer = view.buffer();
    for which in all(view) {
        let s = spot(view, which);
        let mut at = buffer.iter_at_offset(s.insert);
        let anchor = buffer.iter_at_offset(s.anchor);
        let selected = s.insert != s.anchor;
        let mut keep_x = false;
        match key {
            Key::Left | Key::KP_Left => {
                if selected && !extend {
                    at = if s.insert < s.anchor { at } else { anchor };
                } else if word {
                    at.backward_word_start();
                } else {
                    at.backward_cursor_position();
                }
            }
            Key::Right | Key::KP_Right => {
                if selected && !extend {
                    at = if s.insert > s.anchor { at } else { anchor };
                } else if word {
                    at.forward_word_end();
                } else {
                    at.forward_cursor_position();
                }
            }
            Key::Up | Key::KP_Up | Key::Down | Key::KP_Down => {
                let x = x_memory(view, which).unwrap_or_else(|| view.iter_location(&at).x());
                let down = matches!(key, Key::Down | Key::KP_Down);
                let mut line = at;
                let moved = if down { view.forward_display_line(&mut line) } else { view.backward_display_line(&mut line) };
                if moved {
                    at = at_x(view, &line, x);
                } else if down {
                    at = buffer.end_iter();
                } else {
                    at = buffer.start_iter();
                }
                remember_x(view, which, Some(x));
                keep_x = true;
            }
            Key::Home | Key::KP_Home => {
                // To the first character of the line, or (from there) its start.
                let mut first = at;
                first.set_line_offset(0);
                let start = first;
                while !first.ends_line() && (first.char() == ' ' || first.char() == '\t') {
                    first.forward_char();
                }
                at = if at.offset() == first.offset() { start } else { first };
            }
            Key::End | Key::KP_End => {
                if !at.ends_line() {
                    at.forward_to_line_end();
                }
            }
            _ => return,
        }
        if !keep_x {
            remember_x(view, which, None);
        }
        let anchor = if extend { anchor } else { at };
        put(view, which, &at, &anchor);
    }
    changed(editor);
    view.scroll_mark_onscreen(&buffer.get_insert());
}

/// Handle `key` for every caret, when there are several. Returns whether
/// it was handled (otherwise it goes on as usual).
pub fn key_pressed(editor: &EditorView, key: gtk4::gdk::Key, state: gtk4::gdk::ModifierType) -> bool {
    use gtk4::gdk::{Key, ModifierType};
    let Some(view) = view_of(editor) else { return false };
    if view.carets().is_empty() || !view.is_focus() {
        return false;
    }
    let ctrl = state.contains(ModifierType::CONTROL_MASK);
    let shift = state.contains(ModifierType::SHIFT_MASK);
    let other = state.intersects(ModifierType::ALT_MASK | ModifierType::SUPER_MASK | ModifierType::META_MASK);
    if other {
        return false;
    }
    match key {
        Key::Escape => clear(editor),
        Key::Return | Key::KP_Enter | Key::ISO_Enter if !ctrl => newline_each(editor, &view),
        Key::Tab | Key::KP_Tab if !ctrl && !shift => tab_each(editor, &view),
        Key::ISO_Left_Tab if !ctrl => unindent_each(editor, &view),
        Key::BackSpace => delete_each(editor, &view, false, ctrl),
        Key::Delete | Key::KP_Delete => delete_each(editor, &view, true, ctrl),
        Key::Left | Key::KP_Left | Key::Right | Key::KP_Right => move_each(editor, &view, key, ctrl, shift),
        Key::Up | Key::KP_Up | Key::Down | Key::KP_Down | Key::Home | Key::KP_Home | Key::End | Key::KP_End if !ctrl => {
            move_each(editor, &view, key, false, shift)
        }
        // Whole-document and page moves leave one caret.
        Key::Home | Key::End | Key::KP_Home | Key::KP_End | Key::Page_Up | Key::Page_Down | Key::KP_Page_Up | Key::KP_Page_Down => {
            clear(editor);
            return false;
        }
        _ => match key.to_unicode().filter(|c| !c.is_control()) {
            Some(c) if !ctrl => type_each(editor, &view, c),
            _ => return false,
        },
    }
    true
}

// ------------------------------------------------------------ clipboard --

/// The text each caret selects, in the order they come in the document.
pub fn selected_texts(editor: &EditorView) -> Vec<String> {
    let Some(view) = view_of(editor) else { return Vec::new() };
    let buffer = view.buffer();
    let mut spots: Vec<Spot> = all(&view).into_iter().map(|w| spot(&view, w)).collect();
    spots.sort_by_key(|s| s.insert.min(s.anchor));
    spots
        .iter()
        .map(|s| buffer.text(&buffer.iter_at_offset(s.insert.min(s.anchor)), &buffer.iter_at_offset(s.insert.max(s.anchor)), false).to_string())
        .collect()
}

/// Copy what the carets select, a line each. Returns whether there was any.
pub fn copy(editor: &EditorView) -> bool {
    let texts = selected_texts(editor);
    if texts.iter().all(String::is_empty) {
        return false;
    }
    if let Some(view) = editor.source_view() {
        view.clipboard().set_text(&texts.join("\n"));
    }
    true
}

pub fn cut(editor: &EditorView) {
    if !copy(editor) {
        return;
    }
    let Some(view) = view_of(editor) else { return };
    edit_each(editor, &view, |buffer, mut start, mut end| {
        buffer.delete(&mut start, &mut end);
        None
    });
}

/// Paste `text` at the carets: a line to each when it has one per caret,
/// otherwise all of it at each.
pub fn paste_text(editor: &EditorView, text: &str) {
    editor.as_paste(|| paste_at_carets(editor, text));
}

fn paste_at_carets(editor: &EditorView, text: &str) {
    let Some(view) = view_of(editor) else { return };
    let lines: Vec<&str> = text.strip_suffix('\n').unwrap_or(text).split('\n').collect();
    let carets = view.carets().len() + 1;
    if lines.len() != carets {
        insert_each(editor, text);
        return;
    }
    // In the document's order.
    let mut order: Vec<(i32, Which)> = all(&view).into_iter().map(|w| (spot(&view, w).insert, w)).collect();
    order.sort_by_key(|(offset, _)| *offset);
    let buffer = view.buffer();
    buffer.begin_user_action();
    for (line, (_, which)) in lines.iter().zip(order) {
        let s = spot(&view, which);
        let (mut start, mut end) = (buffer.iter_at_offset(s.insert.min(s.anchor)), buffer.iter_at_offset(s.insert.max(s.anchor)));
        buffer.delete(&mut start, &mut end);
        // The caret moves along, past what is put in at it.
        buffer.insert(&mut start, line);
    }
    buffer.end_user_action();
    changed(editor);
}

pub fn paste(editor: &EditorView) {
    let Some(view) = editor.source_view() else { return };
    let target = editor.downgrade();
    view.clipboard().read_text_async(gio::Cancellable::NONE, move |result| {
        if let (Some(editor), Ok(Some(text))) = (target.upgrade(), result) {
            paste_text(&editor, &text);
        }
    });
}

/// The place in `view`'s text nearest buffer position (`x`, `y`): the
/// character there, or, past the end of a line or the text (or in an empty
/// document), the end of the line beside it.
fn nearest(view: &CaretView, x: i32, y: i32) -> gtk4::TextIter {
    if let Some(at) = view.iter_at_location(x, y) {
        return at;
    }
    let (mut at, _) = view.line_at_y(y);
    if x > 0 && !at.ends_line() {
        at.forward_to_line_end();
    }
    at
}

/// Paste what is selected elsewhere (the primary selection) at `at`, as a
/// middle click does on X: cleaned as other pastes are.
pub fn paste_selection_at(editor: &EditorView, at: &gtk4::TextIter) {
    let Some(view) = view_of(editor) else { return };
    view.buffer().place_cursor(at);
    let target = editor.downgrade();
    view.primary_clipboard().read_text_async(gio::Cancellable::NONE, move |result| {
        let (Some(editor), Ok(Some(text))) = (target.upgrade(), result) else { return };
        if let Some(buffer) = editor.text_buffer() {
            editor.as_paste(|| buffer.insert_interactive_at_cursor(&text, true));
        }
    });
}

// ---------------------------------------------------------------- mouse --

/// Ctrl+Shift+click adds a caret (or takes one away); a plain click goes
/// back to one caret. Dragging with the middle button selects a column (a
/// plain middle click still pastes).
pub fn setup_mouse(editor: &EditorView, view: &CaretView) {
    let click = gtk4::GestureClick::new();
    click.set_button(gtk4::gdk::BUTTON_PRIMARY);
    click.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let target = editor.downgrade();
    click.connect_pressed(move |gesture, _, x, y| {
        let Some(editor) = target.upgrade() else { return };
        let Some(view) = view_of(&editor) else { return };
        let state = gesture.current_event_state();
        use gtk4::gdk::ModifierType;
        if state.contains(ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK) {
            let (bx, by) = view.window_to_buffer_coords(gtk4::TextWindowType::Widget, x as i32, y as i32);
            if let Some(at) = view.iter_at_location(bx, by) {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                view.grab_focus();
                toggle_at(&editor, &at);
            }
        } else if !view.carets().is_empty() {
            clear(&editor);
        }
    });
    view.add_controller(click);

    let drag = gtk4::GestureDrag::new();
    drag.set_button(gtk4::gdk::BUTTON_MIDDLE);
    drag.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let target = editor.downgrade();
    let start: std::rc::Rc<std::cell::Cell<Option<(i32, i32)>>> = Default::default();
    let begun = start.clone();
    drag.connect_drag_begin(move |gesture, x, y| {
        let Some(editor) = target.upgrade() else { return };
        let Some(view) = view_of(&editor) else { return };
        // Taken from the text view, which would paste at once.
        gesture.set_state(gtk4::EventSequenceState::Claimed);
        view.grab_focus();
        begun.set(Some(view.window_to_buffer_coords(gtk4::TextWindowType::Widget, x as i32, y as i32)));
    });
    let target = editor.downgrade();
    let begun = start.clone();
    drag.connect_drag_update(move |gesture, dx, dy| {
        let (Some(editor), Some(from)) = (target.upgrade(), begun.get()) else { return };
        if dx.abs() < 4.0 && dy.abs() < 4.0 {
            return;
        }
        let Some(view) = view_of(&editor) else { return };
        let Some((sx, sy)) = gesture.start_point() else { return };
        let to = view.window_to_buffer_coords(gtk4::TextWindowType::Widget, (sx + dx) as i32, (sy + dy) as i32);
        select_column(&editor, from, to);
    });
    let target = editor.downgrade();
    drag.connect_drag_end(move |_, dx, dy| {
        let (Some(editor), Some(from)) = (target.upgrade(), start.take()) else { return };
        if dx.abs() >= 4.0 || dy.abs() >= 4.0 {
            return;
        }
        // A click, not a drag: paste what is selected elsewhere, as X does.
        let Some(view) = view_of(&editor) else { return };
        let enabled = gtk4::Settings::default().map(|s| s.is_gtk_enable_primary_paste()).unwrap_or(true);
        if !enabled {
            return;
        }
        paste_selection_at(&editor, &nearest(&view, from.0, from.1));
    });
    view.add_controller(drag);
}
