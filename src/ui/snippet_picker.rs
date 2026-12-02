//! Insert Snippet: pick one of the snippets for the current language by
//! typing part of its name or trigger, and insert it at the cursor.

use super::picker::Picker;
use crate::editor::snippet_view;
use crate::editor::snippets::{self, Snippet};
use crate::editor::EditorView;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

pub struct SnippetPicker {
    picker: Rc<Picker>,
    editor: glib::WeakRef<EditorView>,
    /// The snippets for the document's language, all of them.
    all: Vec<Snippet>,
    /// Those shown, matching what is typed.
    shown: RefCell<Vec<Snippet>>,
}

impl SnippetPicker {
    pub fn new(parent: &impl IsA<gtk4::Window>, editor: &EditorView) -> Rc<Self> {
        let picker = Picker::new(parent, "Insert Snippet", "Snippet name or trigger");
        let language = editor.language_id();
        let all: Vec<Snippet> = snippet_view::library().for_language(language.as_deref()).into_iter().cloned().collect();
        let search = Rc::new(SnippetPicker {
            picker: picker.clone(),
            editor: editor.downgrade(),
            all,
            shown: RefCell::new(Vec::new()),
        });
        let weak = Rc::downgrade(&search);
        picker.connect_query(move |text| {
            if let Some(search) = weak.upgrade() {
                search.filter(text);
            }
        });
        let weak = Rc::downgrade(&search);
        picker.connect_choose(move |index| {
            if let Some(search) = weak.upgrade() {
                search.insert(index);
            }
        });
        picker.keep_alive(search.clone());
        search.filter("");
        search
    }

    pub fn present(&self) {
        self.picker.present();
    }

    /// Show the snippets matching `query`: its trigger first, then those
    /// whose trigger or name starts with it, then those containing it.
    pub fn filter(&self, query: &str) {
        let query = query.trim().to_lowercase();
        let mut found: Vec<(u8, &Snippet)> = self
            .all
            .iter()
            .filter_map(|s| {
                let (trigger, name) = (s.trigger.to_lowercase(), s.name.to_lowercase());
                if query.is_empty() || trigger == query {
                    Some((0, s))
                } else if trigger.starts_with(&query) {
                    Some((1, s))
                } else if name.starts_with(&query) {
                    Some((2, s))
                } else if name.contains(&query) || trigger.contains(&query) {
                    Some((3, s))
                } else {
                    None
                }
            })
            .collect();
        found.sort_by_key(|(rank, _)| *rank);
        let shown: Vec<Snippet> = found.into_iter().map(|(_, s)| s.clone()).collect();
        let rows = shown.iter().map(|s| row(s).upcast()).collect();
        self.picker.set_status(&match shown.len() {
            0 if self.all.is_empty() => "No snippets for this language. Edit \u{25b8} Snippets \u{25b8} Edit Snippets adds some.".to_string(),
            0 => "No snippet matches".to_string(),
            1 => "1 snippet".to_string(),
            n => format!("{} snippets", n),
        });
        self.shown.replace(shown);
        self.picker.set_rows(rows, Some(0));
    }

    fn insert(&self, index: usize) {
        let Some(snippet) = self.shown.borrow().get(index).cloned() else { return };
        self.picker.close();
        if let Some(editor) = self.editor.upgrade() {
            snippet_view::insert(&editor, &snippet);
            editor.focus_text();
        }
    }

    #[cfg(test)]
    pub fn rows(&self) -> Vec<String> {
        self.shown.borrow().iter().map(|s| format!("{} ({})", s.name, s.trigger)).collect()
    }

    /// Type `query` (filtering now, not after the search field's pause).
    #[cfg(test)]
    pub fn set_query(&self, query: &str) {
        self.picker.set_query(query);
        self.filter(query);
    }

    #[cfg(test)]
    pub fn choose(&self, index: usize) {
        self.insert(index);
    }

    #[cfg(test)]
    pub fn window(&self) -> gtk4::Window {
        self.picker.window.clone()
    }
}

/// The first line of `body`, as it reads once inserted.
fn preview(body: &str) -> String {
    let plain = snippets::plain(&snippets::parse(body));
    let line = plain.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let mut preview: String = line.chars().take(60).collect();
    if line.chars().count() > 60 || plain.trim().lines().count() > 1 {
        preview.push('\u{2026}');
    }
    preview
}

fn row(snippet: &Snippet) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    row.set_margin_start(6);
    row.set_margin_end(6);
    row.set_margin_top(4);
    row.set_margin_bottom(4);
    let name = gtk4::Label::new(None);
    name.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(&snippet.name)));
    name.set_xalign(0.0);
    row.append(&name);
    if !snippet.trigger.is_empty() {
        let trigger = gtk4::Label::new(Some(&snippet.trigger));
        trigger.add_css_class("monospace");
        trigger.add_css_class("dim-label");
        trigger.set_tooltip_text(Some("Type this, then Tab, to insert the snippet"));
        row.append(&trigger);
    }
    let text = gtk4::Label::new(Some(&preview(&snippet.body)));
    text.add_css_class("dim-label");
    text.add_css_class("monospace");
    text.set_xalign(1.0);
    text.set_hexpand(true);
    text.set_ellipsize(pango::EllipsizeMode::End);
    row.append(&text);
    row
}

/// A small window asking for a name and trigger for a new snippet whose
/// text is `text`, adding it to the user's snippets when confirmed.
/// `done` gets the result (an error to report, or nothing).
pub fn new_snippet_dialog(
    parent: &impl IsA<gtk4::Window>,
    text: &str,
    language: Option<(String, String)>,
    done: impl Fn(Result<Snippet, String>) + 'static,
) -> gtk4::Window {
    let window = gtk4::Window::builder()
        .title("New Snippet")
        .modal(true)
        .transient_for(parent)
        .default_width(420)
        .resizable(false)
        .build();
    let grid = gtk4::Grid::new();
    grid.set_row_spacing(8);
    grid.set_column_spacing(12);
    grid.set_margin_start(16);
    grid.set_margin_end(16);
    grid.set_margin_top(16);
    grid.set_margin_bottom(16);
    let label = |text: &str| {
        let l = gtk4::Label::new(Some(text));
        l.set_xalign(1.0);
        l
    };
    let name = gtk4::Entry::new();
    let first_line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    name.set_text(&first_line.chars().take(40).collect::<String>());
    name.set_hexpand(true);
    name.set_activates_default(true);
    grid.attach(&label("Name"), 0, 0, 1, 1);
    grid.attach(&name, 1, 0, 1, 1);
    let trigger = gtk4::Entry::new();
    trigger.set_placeholder_text(Some("Optional: type it, then Tab"));
    trigger.set_activates_default(true);
    grid.attach(&label("Trigger"), 0, 1, 1, 1);
    grid.attach(&trigger, 1, 1, 1, 1);
    let only = language.as_ref().map(|(_, title)| {
        let check = gtk4::CheckButton::with_label(&format!("Only in {} documents", title));
        check.set_active(true);
        grid.attach(&check, 1, 2, 1, 1);
        check
    });
    let hint = gtk4::Label::new(Some(
        "The text is inserted as it is. To add places to type, edit the snippet later (Edit Snippets).",
    ));
    hint.set_wrap(true);
    hint.set_xalign(0.0);
    hint.set_max_width_chars(50);
    hint.add_css_class("dim-label");
    grid.attach(&hint, 0, 3, 2, 1);

    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    buttons.set_halign(gtk4::Align::End);
    buttons.set_margin_top(8);
    let cancel = gtk4::Button::with_label("Cancel");
    let add = gtk4::Button::with_label("Add Snippet");
    add.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&add);
    grid.attach(&buttons, 0, 4, 2, 1);
    window.set_child(Some(&grid));
    window.set_default_widget(Some(&add));

    let w = window.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(w) = w.upgrade() {
            w.close();
        }
    });
    let w = window.downgrade();
    let text = text.to_string();
    add.connect_clicked(move |_| {
        let snippet_name = name.text().trim().to_string();
        if snippet_name.is_empty() {
            name.add_css_class("error");
            name.grab_focus();
            return;
        }
        let snippet_trigger = trigger.text().trim().to_string();
        if let Some(bad) = snippet_trigger.chars().find(|c| !crate::editor::snippets::is_trigger_char(*c)) {
            trigger.add_css_class("error");
            trigger.set_tooltip_text(Some(&format!("A trigger cannot contain \u{201c}{}\u{201d}", bad)));
            trigger.grab_focus();
            return;
        }
        let language = match (&language, &only) {
            (Some((id, _)), Some(check)) if check.is_active() => Some(id.as_str()),
            _ => None,
        };
        let snippet = snippet_view::from_text(&snippet_name, &snippet_trigger, language, &text);
        done(snippet_view::add(snippet.clone()).map(|_| snippet));
        if let Some(w) = w.upgrade() {
            w.close();
        }
    });
    window
}
