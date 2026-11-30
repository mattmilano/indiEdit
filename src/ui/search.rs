use crate::utils::WidgetMarginExt;
use gdk4;
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use regex::Regex;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

glib::wrapper! {
    pub struct SearchBar(ObjectSubclass<imp::SearchBar>)
        @extends gtk4::Box, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::Orientable;
}

impl SearchBar {
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn setup_ui(&self) {
        self.set_orientation(gtk4::Orientation::Vertical);
        self.set_visible(false);
        self.add_css_class("search-bar");

        let search_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        search_row.set_margin_all(4);

        let search_entry = gtk4::SearchEntry::new();
        search_entry.set_hexpand(true);
        search_entry.set_placeholder_text(Some("Find..."));
        search_row.append(&search_entry);

        let prev_btn = gtk4::Button::from_icon_name("go-up-symbolic");
        prev_btn.set_tooltip_text(Some("Previous Match (Shift+Enter)"));
        prev_btn.add_css_class("flat");
        search_row.append(&prev_btn);

        let next_btn = gtk4::Button::from_icon_name("go-down-symbolic");
        next_btn.set_tooltip_text(Some("Next Match (Enter)"));
        next_btn.add_css_class("flat");
        search_row.append(&next_btn);

        let case_btn = gtk4::ToggleButton::new();
        case_btn.set_icon_name("format-text-uppercase-symbolic");
        case_btn.set_tooltip_text(Some("Match Case"));
        case_btn.add_css_class("flat");
        search_row.append(&case_btn);

        let regex_btn = gtk4::ToggleButton::new();
        regex_btn.set_label(".*");
        regex_btn.set_tooltip_text(Some("Use Regular Expression"));
        regex_btn.add_css_class("flat");
        search_row.append(&regex_btn);

        let word_btn = gtk4::ToggleButton::new();
        word_btn.set_icon_name("format-text-underline-symbolic");
        word_btn.set_tooltip_text(Some("Match Whole Word"));
        word_btn.add_css_class("flat");
        search_row.append(&word_btn);

        let close_btn = gtk4::Button::from_icon_name("window-close-symbolic");
        close_btn.set_tooltip_text(Some("Close (Escape)"));
        close_btn.add_css_class("flat");
        search_row.append(&close_btn);

        self.append(&search_row);

        let replace_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        replace_row.set_margin_start(4);
        replace_row.set_margin_end(4);
        replace_row.set_margin_bottom(4);
        replace_row.set_visible(false);

        let replace_entry = gtk4::Entry::new();
        replace_entry.set_hexpand(true);
        replace_entry.set_placeholder_text(Some("Replace with..."));
        replace_row.append(&replace_entry);

        let replace_btn = gtk4::Button::with_label("Replace");
        replace_btn.add_css_class("flat");
        replace_row.append(&replace_btn);

        let replace_all_btn = gtk4::Button::with_label("Replace All");
        replace_all_btn.add_css_class("flat");
        replace_row.append(&replace_all_btn);

        self.append(&replace_row);

        let match_label = gtk4::Label::new(None);
        match_label.set_halign(gtk4::Align::Start);
        match_label.set_margin_start(8);
        match_label.set_margin_bottom(4);
        match_label.add_css_class("dim-label");
        self.append(&match_label);

        self.imp().search_entry.replace(Some(search_entry.clone()));
        self.imp().replace_entry.replace(Some(replace_entry));
        self.imp().replace_row.replace(Some(replace_row));
        self.imp().match_label.replace(Some(match_label));
        self.imp().case_sensitive.replace(Some(case_btn));
        self.imp().use_regex.replace(Some(regex_btn));
        self.imp().whole_word.replace(Some(word_btn));

        self.connect_signals(
            &search_entry,
            &prev_btn,
            &next_btn,
            &close_btn,
            &replace_btn,
            &replace_all_btn,
        );
    }

    fn connect_signals(
        &self,
        search_entry: &gtk4::SearchEntry,
        prev_btn: &gtk4::Button,
        next_btn: &gtk4::Button,
        close_btn: &gtk4::Button,
        replace_btn: &gtk4::Button,
        replace_all_btn: &gtk4::Button,
    ) {
        let bar = self.clone();
        search_entry.connect_search_changed(move |entry| {
            bar.search_changed(&entry.text());
        });

        let bar = self.clone();
        search_entry.connect_activate(move |entry| {
            bar.push_history(entry.text().as_str());
            bar.find_next();
        });

        let bar = self.clone();
        prev_btn.connect_clicked(move |_| {
            bar.find_prev();
        });

        let bar = self.clone();
        next_btn.connect_clicked(move |_| {
            bar.find_next();
        });

        let bar = self.clone();
        close_btn.connect_clicked(move |_| {
            bar.hide_search();
        });

        let bar = self.clone();
        replace_btn.connect_clicked(move |_| {
            bar.replace_current();
        });

        let bar = self.clone();
        replace_all_btn.connect_clicked(move |_| {
            bar.replace_all();
        });

        let bar = self.clone();
        let key_controller = gtk4::EventControllerKey::new();
        key_controller.connect_key_pressed(move |_, key, _, modifier| {
            if key == gdk4::Key::Escape {
                bar.hide_search();
                return glib::Propagation::Stop;
            }
            if key == gdk4::Key::Return && modifier.contains(gdk4::ModifierType::SHIFT_MASK) {
                bar.find_prev();
                return glib::Propagation::Stop;
            }
            if key == gdk4::Key::Up {
                bar.recall_history(true);
                return glib::Propagation::Stop;
            }
            if key == gdk4::Key::Down {
                bar.recall_history(false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        search_entry.add_controller(key_controller);
    }

    pub fn show_search(&self, with_replace: bool) {
        self.set_visible(true);
        *self.imp().history_index.borrow_mut() = None;

        if let Some(replace_row) = self.imp().replace_row.borrow().as_ref() {
            replace_row.set_visible(with_replace);
        }

        if let Some(entry) = self.imp().search_entry.borrow().as_ref() {
            entry.grab_focus();
        }
    }

    fn hide_search(&self) {
        self.set_visible(false);
        self.clear_highlights();
    }

    /// Record a committed search query at the top of the history (most recent
    /// last), de-duplicated and capped.
    fn push_history(&self, query: &str) {
        if query.is_empty() {
            return;
        }
        {
            let mut hist = self.imp().history.borrow_mut();
            hist.retain(|q| q != query);
            hist.push(query.to_string());
            let len = hist.len();
            if len > 50 {
                hist.drain(0..len - 50);
            }
        }
        *self.imp().history_index.borrow_mut() = None;
    }

    /// Recall a previous (`older`) or more recent search into the entry, cycling
    /// with the Up/Down arrow keys. Recalling past the newest clears the entry.
    fn recall_history(&self, older: bool) {
        let text = {
            let hist = self.imp().history.borrow();
            if hist.is_empty() {
                return;
            }
            let mut index = self.imp().history_index.borrow_mut();
            let new_index = match *index {
                None => {
                    if older {
                        Some(hist.len() - 1)
                    } else {
                        None
                    }
                }
                Some(i) => {
                    if older {
                        Some(i.saturating_sub(1))
                    } else if i + 1 < hist.len() {
                        Some(i + 1)
                    } else {
                        None
                    }
                }
            };
            *index = new_index;
            new_index.map(|i| hist[i].clone())
        };

        if let Some(entry) = self.imp().search_entry.borrow().as_ref() {
            match text {
                Some(t) => {
                    entry.set_text(&t);
                    entry.set_position(-1);
                }
                None => entry.set_text(""),
            }
        }
    }

    fn search_changed(&self, query: &str) {
        if query.is_empty() {
            self.update_match_count(0, 0);
            self.clear_highlights();
            return;
        }

        if let Some(callback) = self.imp().search_callback.borrow().as_ref() {
            let case_sensitive = self.is_case_sensitive();
            let use_regex = self.is_regex();
            let whole_word = self.is_whole_word();

            callback(query.to_string(), case_sensitive, use_regex, whole_word);
        }
    }

    fn find_next(&self) {
        if let Some(callback) = self.imp().find_next_callback.borrow().as_ref() {
            callback();
        }
    }

    fn find_prev(&self) {
        if let Some(callback) = self.imp().find_prev_callback.borrow().as_ref() {
            callback();
        }
    }

    fn replace_current(&self) {
        if let (Some(callback), Some(entry)) = (
            self.imp().replace_callback.borrow().as_ref(),
            self.imp().replace_entry.borrow().as_ref(),
        ) {
            callback(entry.text().to_string());
        }
    }

    fn replace_all(&self) {
        if let (Some(callback), Some(entry)) = (
            self.imp().replace_all_callback.borrow().as_ref(),
            self.imp().replace_entry.borrow().as_ref(),
        ) {
            callback(entry.text().to_string());
        }
    }

    fn clear_highlights(&self) {
        if let Some(callback) = self.imp().clear_callback.borrow().as_ref() {
            callback();
        }
    }

    fn is_case_sensitive(&self) -> bool {
        self.imp().case_sensitive.borrow()
            .as_ref()
            .map(|b| b.is_active())
            .unwrap_or(false)
    }

    fn is_regex(&self) -> bool {
        self.imp().use_regex.borrow()
            .as_ref()
            .map(|b| b.is_active())
            .unwrap_or(false)
    }

    fn is_whole_word(&self) -> bool {
        self.imp().whole_word.borrow()
            .as_ref()
            .map(|b| b.is_active())
            .unwrap_or(false)
    }

    pub fn update_match_count(&self, current: usize, total: usize) {
        if let Some(label) = self.imp().match_label.borrow().as_ref() {
            if total == 0 {
                label.set_text("No matches");
            } else {
                label.set_text(&format!("{} of {} matches", current, total));
            }
        }
    }

    pub fn set_search_callback<F: Fn(String, bool, bool, bool) + 'static>(&self, callback: F) {
        self.imp().search_callback.replace(Some(Box::new(callback)));
    }

    pub fn set_find_next_callback<F: Fn() + 'static>(&self, callback: F) {
        self.imp().find_next_callback.replace(Some(Box::new(callback)));
    }

    pub fn set_find_prev_callback<F: Fn() + 'static>(&self, callback: F) {
        self.imp().find_prev_callback.replace(Some(Box::new(callback)));
    }

    pub fn set_replace_callback<F: Fn(String) + 'static>(&self, callback: F) {
        self.imp().replace_callback.replace(Some(Box::new(callback)));
    }

    pub fn set_replace_all_callback<F: Fn(String) + 'static>(&self, callback: F) {
        self.imp().replace_all_callback.replace(Some(Box::new(callback)));
    }

    pub fn set_clear_callback<F: Fn() + 'static>(&self, callback: F) {
        self.imp().clear_callback.replace(Some(Box::new(callback)));
    }
}

impl Default for SearchBar {
    fn default() -> Self {
        Self::new()
    }
}

mod imp {
    use super::*;
    use glib::subclass::prelude::*;
    use gtk4::subclass::prelude::*;

    pub struct SearchBar {
        pub search_entry: RefCell<Option<gtk4::SearchEntry>>,
        pub replace_entry: RefCell<Option<gtk4::Entry>>,
        pub replace_row: RefCell<Option<gtk4::Box>>,
        pub match_label: RefCell<Option<gtk4::Label>>,
        pub case_sensitive: RefCell<Option<gtk4::ToggleButton>>,
        pub use_regex: RefCell<Option<gtk4::ToggleButton>>,
        pub whole_word: RefCell<Option<gtk4::ToggleButton>>,
        pub search_callback: RefCell<Option<Box<dyn Fn(String, bool, bool, bool)>>>,
        pub find_next_callback: RefCell<Option<Box<dyn Fn()>>>,
        pub find_prev_callback: RefCell<Option<Box<dyn Fn()>>>,
        pub replace_callback: RefCell<Option<Box<dyn Fn(String)>>>,
        pub replace_all_callback: RefCell<Option<Box<dyn Fn(String)>>>,
        pub clear_callback: RefCell<Option<Box<dyn Fn()>>>,
        pub history: RefCell<Vec<String>>,
        pub history_index: RefCell<Option<usize>>,
    }

    impl Default for SearchBar {
        fn default() -> Self {
            Self {
                search_entry: RefCell::new(None),
                replace_entry: RefCell::new(None),
                replace_row: RefCell::new(None),
                match_label: RefCell::new(None),
                case_sensitive: RefCell::new(None),
                use_regex: RefCell::new(None),
                whole_word: RefCell::new(None),
                search_callback: RefCell::new(None),
                find_next_callback: RefCell::new(None),
                find_prev_callback: RefCell::new(None),
                replace_callback: RefCell::new(None),
                replace_all_callback: RefCell::new(None),
                clear_callback: RefCell::new(None),
                history: RefCell::new(Vec::new()),
                history_index: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SearchBar {
        const NAME: &'static str = "IndiEditSearchBar";
        type Type = super::SearchBar;
        type ParentType = gtk4::Box;
    }

    impl ObjectImpl for SearchBar {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup_ui();
        }
    }

    impl WidgetImpl for SearchBar {}
    impl BoxImpl for SearchBar {}
}

/// One line matching a find-in-files search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileMatch {
    /// Path relative to the search root, for display.
    pub file: String,
    /// 1-based line number.
    pub line: u32,
    /// The matching line with surrounding whitespace trimmed.
    pub text: String,
}

/// Build the regular expression for a find-in-files query. A plain query is
/// matched literally; `whole_word` only applies to plain queries.
pub(crate) fn build_search_regex(
    query: &str,
    case_sensitive: bool,
    use_regex: bool,
    whole_word: bool,
) -> Result<Regex, regex::Error> {
    let pattern = if use_regex {
        query.to_string()
    } else if whole_word {
        format!(r"\b{}\b", regex::escape(query))
    } else {
        regex::escape(query)
    };

    if case_sensitive {
        Regex::new(&pattern)
    } else {
        Regex::new(&format!("(?i){}", pattern))
    }
}

/// Search every readable text file under `root` (optionally restricted to the
/// comma-separated glob list in `file_pattern`) for lines matching `re`.
/// Files are visited in name order so results are stable.
pub(crate) fn find_in_files(root: &Path, re: &Regex, file_pattern: &str) -> Vec<FileMatch> {
    let patterns: Vec<&str> = file_pattern
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();

    let mut matches = Vec::new();
    for entry in WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
    {
        let path = entry.path();

        if !patterns.is_empty() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !patterns.iter().any(|p| glob_match(p, name)) {
                continue;
            }
        }

        let Ok(content) = std::fs::read_to_string(path) else { continue };
        let display_path = path.strip_prefix(root).unwrap_or(path).display().to_string();

        for (line_num, line) in content.lines().enumerate() {
            if re.is_match(line) {
                matches.push(FileMatch {
                    file: display_path.clone(),
                    line: (line_num + 1) as u32,
                    text: line.trim().to_string(),
                });
            }
        }
    }
    matches
}

/// A text column whose cells show one field of a [`SearchResult`].
fn result_column(title: &str, field: fn(&SearchResult) -> String, expand: bool) -> gtk4::ColumnViewColumn {
    let factory = gtk4::SignalListItemFactory::new();
    factory.connect_setup(|_, obj| {
        let Some(item) = obj.downcast_ref::<gtk4::ListItem>() else { return };
        let label = gtk4::Label::new(None);
        label.set_xalign(0.0);
        item.set_child(Some(&label));
    });
    factory.connect_bind(move |_, obj| {
        let Some(item) = obj.downcast_ref::<gtk4::ListItem>() else { return };
        let Some(label) = item.child().and_downcast::<gtk4::Label>() else { return };
        let Some(result) = item.item().and_downcast::<SearchResult>() else { return };
        label.set_text(&field(&result));
    });

    let column = gtk4::ColumnViewColumn::new(Some(title), Some(factory));
    column.set_expand(expand);
    column.set_resizable(true);
    column
}

/// The results table and the store backing it.
pub(crate) fn build_results_view() -> (gtk4::ColumnView, gio::ListStore) {
    let store = gio::ListStore::new::<SearchResult>();
    let selection = gtk4::SingleSelection::new(Some(store.clone()));
    let view = gtk4::ColumnView::new(Some(selection));

    view.append_column(&result_column("File", |r| r.file(), false));
    view.append_column(&result_column("Line", |r| r.line().to_string(), false));
    view.append_column(&result_column("Content", |r| r.text(), true));

    (view, store)
}

/// Replace the table's contents with `matches`, in one model update.
pub(crate) fn show_results(store: &gio::ListStore, matches: &[FileMatch]) {
    let items: Vec<SearchResult> = matches.iter().map(SearchResult::from_match).collect();
    store.splice(0, store.n_items(), &items);
}

pub struct SearchDialog {
    window: gtk4::Window,
}

impl SearchDialog {
    pub fn new(parent: &impl IsA<gtk4::Widget>) -> Self {
        let window = gtk4::Window::builder()
            .title("Find in Files")
            .default_width(600)
            .default_height(500)
            .modal(true)
            .build();

        if let Some(parent_window) = parent.root().and_downcast::<gtk4::Window>() {
            window.set_transient_for(Some(&parent_window));
        }

        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        content.set_margin_all(12);

        let search_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);

        let search_entry = gtk4::SearchEntry::new();
        search_entry.set_hexpand(true);
        search_entry.set_placeholder_text(Some("Search pattern..."));
        search_box.append(&search_entry);

        let search_btn = gtk4::Button::with_label("Search");
        search_btn.add_css_class("suggested-action");
        search_box.append(&search_btn);

        content.append(&search_box);

        let options_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);

        let case_check = gtk4::CheckButton::with_label("Case sensitive");
        options_box.append(&case_check);

        let regex_check = gtk4::CheckButton::with_label("Regular expression");
        options_box.append(&regex_check);

        let word_check = gtk4::CheckButton::with_label("Whole word");
        options_box.append(&word_check);

        content.append(&options_box);

        let filter_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);

        let filter_label = gtk4::Label::new(Some("File pattern:"));
        filter_box.append(&filter_label);

        let filter_entry = gtk4::Entry::new();
        filter_entry.set_hexpand(true);
        filter_entry.set_placeholder_text(Some("*.rs, *.py, *.js"));
        filter_box.append(&filter_entry);

        content.append(&filter_box);

        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_vexpand(true);

        let (results_view, results_store) = build_results_view();
        scrolled.set_child(Some(&results_view));
        content.append(&scrolled);

        let status_label = gtk4::Label::new(Some("Ready"));
        status_label.set_halign(gtk4::Align::Start);
        status_label.add_css_class("dim-label");
        content.append(&status_label);

        window.set_child(Some(&content));

        search_btn.connect_clicked(move |_| {
            let query = search_entry.text().to_string();
            if query.is_empty() {
                return;
            }

            status_label.set_text("Searching...");

            match build_search_regex(
                &query,
                case_check.is_active(),
                regex_check.is_active(),
                word_check.is_active(),
            ) {
                Ok(re) => {
                    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                    let matches = find_in_files(&cwd, &re, &filter_entry.text());
                    show_results(&results_store, &matches);
                    status_label.set_text(&format!("Found {} matches", matches.len()));
                }
                Err(e) => {
                    show_results(&results_store, &[]);
                    status_label.set_text(&format!("Invalid pattern: {}", e));
                }
            }
        });

        Self { window }
    }

    pub fn present(&self) {
        self.window.present();
    }
}

fn glob_match(pattern: &str, name: &str) -> bool {
    let pattern = pattern.replace(".", r"\.")
        .replace("*", ".*")
        .replace("?", ".");
    Regex::new(&format!("^{}$", pattern))
        .map(|re| re.is_match(name))
        .unwrap_or(false)
}

glib::wrapper! {
    /// One row of the find-in-files results table.
    pub struct SearchResult(ObjectSubclass<result_imp::SearchResult>);
}

impl SearchResult {
    fn from_match(m: &FileMatch) -> Self {
        let result: Self = glib::Object::new();
        result.imp().file.replace(m.file.clone());
        result.imp().line.set(m.line);
        result.imp().text.replace(m.text.clone());
        result
    }

    pub fn file(&self) -> String {
        self.imp().file.borrow().clone()
    }

    pub fn line(&self) -> u32 {
        self.imp().line.get()
    }

    pub fn text(&self) -> String {
        self.imp().text.borrow().clone()
    }
}

mod result_imp {
    use glib::subclass::prelude::*;
    use gtk4::glib;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    pub struct SearchResult {
        pub file: RefCell<String>,
        pub line: Cell<u32>,
        pub text: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SearchResult {
        const NAME: &'static str = "IndiEditSearchResult";
        type Type = super::SearchResult;
    }

    impl ObjectImpl for SearchResult {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::TempTree;

    #[test]
    fn regex_modes() {
        let literal = build_search_regex("a.b", true, false, false).unwrap();
        assert!(literal.is_match("xa.by"));
        assert!(!literal.is_match("axb"), "plain queries are literal, not regex");

        let insensitive = build_search_regex("Needle", false, false, false).unwrap();
        assert!(insensitive.is_match("a NEEDLE here"));

        let word = build_search_regex("cat", true, false, true).unwrap();
        assert!(word.is_match("the cat sat"));
        assert!(!word.is_match("concatenate"));

        let re = build_search_regex(r"fn \w+", true, true, false).unwrap();
        assert!(re.is_match("pub fn main()"));

        assert!(build_search_regex("(", true, true, false).is_err());
    }

    #[test]
    fn finds_matching_lines_in_name_order() {
        let tree = TempTree::new(&[]);
        tree.write("b.rs", "nothing\n  let needle = 1;\n");
        tree.write("a.txt", "needle first\nother\nneedle again\n");
        tree.write("sub/c.rs", "no match\n");

        let re = build_search_regex("needle", true, false, false).unwrap();
        let found = find_in_files(tree.path(), &re, "");
        assert_eq!(
            found,
            vec![
                FileMatch { file: "a.txt".into(), line: 1, text: "needle first".into() },
                FileMatch { file: "a.txt".into(), line: 3, text: "needle again".into() },
                FileMatch { file: "b.rs".into(), line: 2, text: "let needle = 1;".into() },
            ]
        );
    }

    #[test]
    fn file_pattern_restricts_search() {
        let tree = TempTree::new(&[]);
        tree.write("keep.rs", "needle\n");
        tree.write("skip.txt", "needle\n");
        tree.write("also.py", "needle\n");

        let re = build_search_regex("needle", true, false, false).unwrap();
        let files: Vec<String> = find_in_files(tree.path(), &re, "*.rs, *.py")
            .into_iter()
            .map(|m| m.file)
            .collect();
        assert_eq!(files, vec!["also.py".to_string(), "keep.rs".to_string()]);
    }
}
