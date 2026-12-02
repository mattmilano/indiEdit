//! The languages a document can be highlighted as, in a popover opened from
//! the status bar (or Document ▸ Language): searchable, grouped in
//! GtkSourceView's sections as Kate groups its modes, with Plain Text first.
//! Its last row makes the document's language the one new documents start
//! with.

use crate::utils::WidgetMarginExt;
use gtk4::prelude::*;
use std::rc::Rc;

/// One language: its GtkSourceView id (`None` for plain text), name and
/// section.
#[derive(Debug, Clone, PartialEq)]
pub struct LanguageEntry {
    pub id: Option<String>,
    pub name: String,
    pub section: String,
}

/// Every language GtkSourceView offers, by section (Other last) and then
/// by name, after Plain Text.
pub fn languages() -> Vec<LanguageEntry> {
    let manager = sourceview5::LanguageManager::default();
    let mut list: Vec<LanguageEntry> = manager
        .language_ids()
        .iter()
        .filter_map(|id| manager.language(id))
        .filter(|language| !language.is_hidden())
        .map(|language| LanguageEntry {
            id: Some(language.id().to_string()),
            name: language.name().to_string(),
            section: language.section().to_string(),
        })
        .collect();
    list.sort_by_key(|l| (l.section == "Other", l.section.to_lowercase(), l.name.to_lowercase()));
    list.insert(0, LanguageEntry { id: None, name: "Plain Text".into(), section: String::new() });
    list
}

/// The name of the language `id` (empty for plain text).
pub fn language_name(id: &str) -> String {
    if id.is_empty() {
        return "Plain Text".into();
    }
    sourceview5::LanguageManager::default()
        .language(id)
        .map(|l| l.name().to_string())
        .unwrap_or_else(|| id.to_string())
}

/// Whether `entry` is one of the languages `query` asks for.
fn matches(entry: &LanguageEntry, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || entry.name.to_lowercase().contains(&query)
        || entry.id.as_deref().is_some_and(|id| id.contains(&query))
}

pub struct LanguagePicker {
    pub popover: gtk4::Popover,
    pub(crate) search: gtk4::SearchEntry,
    pub(crate) list: gtk4::ListBox,
    pub(crate) default_button: gtk4::Button,
    entries: Rc<Vec<LanguageEntry>>,
}

impl LanguagePicker {
    /// A picker showing `current` (a language id, `None` for plain text) as
    /// the document's language and `default` as new documents', which calls
    /// `choose` with the language picked and `make_default` with the
    /// document's language when that is made new documents' language.
    pub fn new(
        current: Option<&str>,
        default: Option<&str>,
        choose: impl Fn(Option<String>) + 'static,
        make_default: impl Fn(Option<String>) + 'static,
    ) -> Self {
        let entries = Rc::new(languages());
        let popover = gtk4::Popover::new();
        popover.add_css_class("menu");
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        content.set_margin_all(6);

        let search = gtk4::SearchEntry::new();
        search.set_placeholder_text(Some("Find a language"));
        content.append(&search);

        let list = gtk4::ListBox::new();
        list.set_selection_mode(gtk4::SelectionMode::Single);
        list.add_css_class("navigation-sidebar");
        for entry in entries.iter() {
            let label = gtk4::Label::new(Some(&entry.name));
            label.set_xalign(0.0);
            label.set_margin_start(6);
            let row = gtk4::ListBoxRow::new();
            row.set_child(Some(&label));
            list.append(&row);
        }
        // A heading above the first language of each section.
        let headings = entries.clone();
        list.set_header_func(move |row, before| {
            let section = &headings[row.index() as usize].section;
            let previous = before.map(|b| headings[b.index() as usize].section.as_str());
            if section.is_empty() || previous == Some(section.as_str()) {
                row.set_header(None::<&gtk4::Widget>);
                return;
            }
            let heading = gtk4::Label::new(Some(section));
            heading.set_xalign(0.0);
            heading.add_css_class("heading");
            heading.add_css_class("dim-label");
            heading.set_margin_start(6);
            heading.set_margin_top(8);
            heading.set_margin_bottom(2);
            row.set_header(Some(&heading));
        });
        let filtered = entries.clone();
        let query = search.clone();
        list.set_filter_func(move |row| matches(&filtered[row.index() as usize], &query.text()));

        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        scrolled.set_min_content_height(360);
        scrolled.set_min_content_width(240);
        scrolled.set_propagate_natural_width(true);
        scrolled.set_child(Some(&list));
        content.append(&scrolled);

        content.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        let default_button = gtk4::Button::new();
        default_button.add_css_class("flat");
        content.append(&default_button);
        popover.set_child(Some(&content));

        let picker = LanguagePicker { popover, search, list, default_button, entries };
        let current_name = picker.name_of(current);
        if current == default {
            picker.default_button.set_label(&format!("New documents start as {}", current_name));
            picker.default_button.set_sensitive(false);
        } else {
            picker.default_button.set_label(&format!("Start New Documents as {}", current_name));
        }
        let current_id = current.map(str::to_string);
        let popover = picker.popover.clone();
        picker.default_button.connect_clicked(move |button| {
            make_default(current_id.clone());
            button.set_label(&format!("New documents start as {}", current_name));
            button.set_sensitive(false);
            popover.popdown();
        });

        // The document's language, selected and in view.
        if let Some(index) = picker.entries.iter().position(|e| e.id.as_deref() == current) {
            if let Some(row) = picker.list.row_at_index(index as i32) {
                picker.list.select_row(Some(&row));
                let scrolled = scrolled.clone();
                let list = picker.list.clone();
                picker.popover.connect_map(move |_| {
                    let (scrolled, list, row) = (scrolled.clone(), list.clone(), row.clone());
                    gtk4::glib::idle_add_local_once(move || {
                        if let Some(bounds) = row.compute_bounds(&list) {
                            let adjustment = scrolled.vadjustment();
                            adjustment.set_value(bounds.y() as f64 - adjustment.page_size() / 3.0);
                        }
                    });
                });
            }
        }

        // Picking one: a click, or Enter on a row or in the search.
        let choose = Rc::new(choose);
        let chosen = picker.entries.clone();
        let (pick, popover) = (choose.clone(), picker.popover.clone());
        picker.list.connect_row_activated(move |_, row| {
            pick(chosen[row.index() as usize].id.clone());
            popover.popdown();
        });
        let (list, popover) = (picker.list.clone(), picker.popover.clone());
        let chosen = picker.entries.clone();
        picker.search.connect_activate(move |_| {
            if let Some(row) = first_shown(&list) {
                choose(chosen[row.index() as usize].id.clone());
                popover.popdown();
            }
        });
        // At once, not after the search's usual pause, so Enter straight
        // after typing picks from what was typed.
        let list = picker.list.clone();
        picker.search.connect_changed(move |_| {
            list.invalidate_filter();
            list.invalidate_headers();
        });
        // Down goes from the search to the list.
        let keys = gtk4::EventControllerKey::new();
        let list = picker.list.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk4::gdk::Key::Down {
                if let Some(row) = first_shown(&list) {
                    row.grab_focus();
                    return gtk4::glib::Propagation::Stop;
                }
            }
            gtk4::glib::Propagation::Proceed
        });
        picker.search.add_controller(keys);
        // Typing anywhere in the popover searches.
        picker.search.set_key_capture_widget(Some(&picker.popover));
        picker
    }

    fn name_of(&self, id: Option<&str>) -> String {
        self.entries
            .iter()
            .find(|e| e.id.as_deref() == id)
            .map(|e| e.name.clone())
            .unwrap_or_else(|| language_name(id.unwrap_or("")))
    }

    /// The names of the languages listed now, for tests.
    #[cfg(test)]
    pub(crate) fn shown(&self) -> Vec<String> {
        let mut names = Vec::new();
        let mut index = 0;
        while let Some(row) = self.list.row_at_index(index) {
            if row.is_child_visible() {
                names.push(self.entries[index as usize].name.clone());
            }
            index += 1;
        }
        names
    }
}

/// The first row the search leaves in the list.
fn first_shown(list: &gtk4::ListBox) -> Option<gtk4::ListBoxRow> {
    let mut index = 0;
    while let Some(row) = list.row_at_index(index) {
        if row.is_child_visible() {
            return Some(row);
        }
        index += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: Option<&str>, name: &str) -> LanguageEntry {
        LanguageEntry { id: id.map(str::to_string), name: name.into(), section: "Source".into() }
    }

    #[test]
    fn search_matches_names_and_ids() {
        assert!(matches(&entry(Some("rust"), "Rust"), "rus"));
        assert!(matches(&entry(Some("cpp"), "C++"), "CPP"));
        assert!(matches(&entry(Some("js"), "JavaScript"), "script"));
        assert!(matches(&entry(None, "Plain Text"), "plain"));
        assert!(matches(&entry(Some("c"), "C"), "  "));
        assert!(!matches(&entry(Some("python3"), "Python 3"), "rust"));
    }
}
