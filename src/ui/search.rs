// This module still uses GTK's TreeView/ListStore widgets, deprecated in
// GTK 4.10 in favour of ListView/ColumnView. They remain functional; porting
// them is tracked as separate work, so allow the deprecation warnings here
// rather than let them drown out the rest of the build output.
#![allow(deprecated)]

use crate::utils::WidgetMarginExt;
use gdk4;
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::glib;
use regex::Regex;
use std::cell::RefCell;
use std::path::PathBuf;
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

        let results_store = gtk4::ListStore::new(&[
            glib::Type::STRING,
            glib::Type::I32,
            glib::Type::STRING,
        ]);

        let results_view = gtk4::TreeView::new();
        results_view.set_model(Some(&results_store));

        let file_column = gtk4::TreeViewColumn::new();
        file_column.set_title("File");
        let file_renderer = gtk4::CellRendererText::new();
        file_column.pack_start(&file_renderer, true);
        file_column.add_attribute(&file_renderer, "text", 0);
        results_view.append_column(&file_column);

        let line_column = gtk4::TreeViewColumn::new();
        line_column.set_title("Line");
        let line_renderer = gtk4::CellRendererText::new();
        line_column.pack_start(&line_renderer, false);
        line_column.add_attribute(&line_renderer, "text", 1);
        results_view.append_column(&line_column);

        let content_column = gtk4::TreeViewColumn::new();
        content_column.set_title("Content");
        content_column.set_expand(true);
        let content_renderer = gtk4::CellRendererText::new();
        content_column.pack_start(&content_renderer, true);
        content_column.add_attribute(&content_renderer, "text", 2);
        results_view.append_column(&content_column);

        scrolled.set_child(Some(&results_view));
        content.append(&scrolled);

        let status_label = gtk4::Label::new(Some("Ready"));
        status_label.set_halign(gtk4::Align::Start);
        status_label.add_css_class("dim-label");
        content.append(&status_label);

        window.set_child(Some(&content));

        let results_store_clone = results_store.clone();
        let status_label_clone = status_label.clone();
        search_btn.connect_clicked(move |_| {
            let query = search_entry.text().to_string();
            if query.is_empty() {
                return;
            }

            let case_sensitive = case_check.is_active();
            let use_regex = regex_check.is_active();
            let whole_word = word_check.is_active();
            let file_pattern = filter_entry.text().to_string();

            results_store_clone.clear();
            status_label_clone.set_text("Searching...");

            let pattern = if use_regex {
                query.clone()
            } else if whole_word {
                format!(r"\b{}\b", regex::escape(&query))
            } else {
                regex::escape(&query)
            };

            let regex_result = if case_sensitive {
                Regex::new(&pattern)
            } else {
                Regex::new(&format!("(?i){}", pattern))
            };

            match regex_result {
                Ok(re) => {
                    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                    let mut count = 0;

                    for entry in WalkDir::new(&cwd)
                        .into_iter()
                        .filter_map(|e| e.ok())
                        .filter(|e| e.file_type().is_file())
                    {
                        let path = entry.path();

                        if !file_pattern.is_empty() {
                            let name = path.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("");
                            let patterns: Vec<&str> = file_pattern.split(',')
                                .map(|s| s.trim())
                                .collect();
                            let matches = patterns.iter().any(|p| {
                                glob_match(p, name)
                            });
                            if !matches {
                                continue;
                            }
                        }

                        if let Ok(content) = std::fs::read_to_string(path) {
                            for (line_num, line) in content.lines().enumerate() {
                                if re.is_match(line) {
                                    let iter = results_store_clone.append();
                                    let display_path = path.strip_prefix(&cwd)
                                        .unwrap_or(path)
                                        .display()
                                        .to_string();
                                    results_store_clone.set(&iter, &[
                                        (0, &display_path),
                                        (1, &((line_num + 1) as i32)),
                                        (2, &line.trim()),
                                    ]);
                                    count += 1;
                                }
                            }
                        }
                    }

                    status_label_clone.set_text(&format!("Found {} matches", count));
                }
                Err(e) => {
                    status_label_clone.set_text(&format!("Invalid pattern: {}", e));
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
