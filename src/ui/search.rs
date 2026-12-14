use crate::editor::EditorView;
use crate::utils::WidgetMarginExt;
use gdk4;
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use regex::Regex;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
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

    /// Type `query` into the bar, for tests (searching at once, not after
    /// the entry's pause).
    #[cfg(test)]
    pub(crate) fn set_query(&self, query: &str) {
        let entry = self.imp().search_entry.borrow().clone().unwrap();
        entry.set_text(query);
        self.search_changed(query);
    }

    /// Press Enter in the bar's entry, for tests.
    #[cfg(test)]
    pub(crate) fn activate_entry(&self) {
        let entry = self.imp().search_entry.borrow().clone().unwrap();
        entry.emit_activate();
    }

    /// What the bar searches for, with its options (case sensitive, regular
    /// expression, whole words), if anything.
    pub fn current_search(&self) -> Option<(String, bool, bool, bool)> {
        let query = self.imp().search_entry.borrow().as_ref()?.text().to_string();
        (!query.is_empty()).then(|| (query, self.is_case_sensitive(), self.is_regex(), self.is_whole_word()))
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
    /// Full path of the file, used to open it.
    pub path: PathBuf,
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

/// The most matches one search collects. Beyond this the table is no help,
/// and an open-ended search (say, for "e" across a large tree) would otherwise
/// keep adding rows until memory ran out.
pub(crate) const MAX_MATCHES: usize = 10_000;

/// With no new matches to report, a search still reports progress this often
/// (in files searched) so a long search can show that it is moving.
const PROGRESS_EVERY_FILES: usize = 100;

/// How often the dialog collects results from a running search.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Why a search stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchEnd {
    /// Every file was searched.
    Finished,
    /// The search was stopped before it searched every file.
    Cancelled,
    /// The match limit was reached.
    LimitReached,
}

/// Search every readable text file under `root` (optionally restricted to the
/// comma-separated glob list in `file_pattern`) for lines matching `re`,
/// reporting results as it goes. Hidden files and folders (such as `.git`) are
/// skipped, as in the sidebar, and files are visited in name order so results
/// are stable.
///
/// `report(new_matches, files_searched)` is called after each file with
/// matches, and every [`PROGRESS_EVERY_FILES`] files otherwise. The search
/// stops early if `cancel` is set (checked between lines, so even one huge file
/// stops promptly), if `report` returns `false` because nobody is listening any
/// more, or once `max_matches` have been found.
///
/// Returns the number of files searched and why the search ended.
pub(crate) fn search_files(
    root: &Path,
    re: &Regex,
    file_pattern: &str,
    max_matches: usize,
    cancel: &AtomicBool,
    mut report: impl FnMut(Vec<FileMatch>, usize) -> bool,
) -> (usize, SearchEnd) {
    let patterns: Vec<Regex> = file_pattern
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .filter_map(glob_to_regex)
        .collect();
    let has_patterns = file_pattern.split(',').any(|s| !s.trim().is_empty());

    // What the open project this folder is in leaves out.
    let excluded = crate::config::project::exclusions_for(root);
    let root_normalized = crate::config::project::normalize(root);
    let left_out = |path: &Path| {
        excluded.as_ref().is_some_and(|(project, exclusions)| {
            let full = root_normalized.join(path.strip_prefix(root).unwrap_or(path));
            full.strip_prefix(project).is_ok_and(|relative| exclusions.excludes(relative))
        })
    };

    let mut files_searched = 0;
    let mut total = 0;
    for entry in WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || (!e.file_name().to_string_lossy().starts_with('.') && !left_out(e.path())))
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
    {
        if cancel.load(Ordering::Relaxed) {
            return (files_searched, SearchEnd::Cancelled);
        }

        let path = entry.path();
        if has_patterns {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !patterns.iter().any(|p| p.is_match(name)) {
                continue;
            }
        }

        // Read as Replace All reads it, so the results show what it would
        // change: in the file's own encoding (UTF-16, Windows-1252...), with
        // any line endings. Binary files are skipped.
        let Ok(bytes) = std::fs::read(path) else { continue };
        let Ok(content) = crate::editor::codec::decode_text(&bytes) else { continue };
        files_searched += 1;
        let display_path = path.strip_prefix(root).unwrap_or(path).display().to_string();

        let mut found = Vec::new();
        for (line_num, line) in crate::editor::replace::lines(&content).enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return (files_searched, SearchEnd::Cancelled);
            }
            if re.is_match(line) {
                found.push(FileMatch {
                    path: path.to_path_buf(),
                    file: display_path.clone(),
                    line: (line_num + 1) as u32,
                    text: line.trim().to_string(),
                });
                total += 1;
                if total >= max_matches {
                    report(found, files_searched);
                    return (files_searched, SearchEnd::LimitReached);
                }
            }
        }

        if (!found.is_empty() || files_searched % PROGRESS_EVERY_FILES == 0)
            && !report(found, files_searched)
        {
            return (files_searched, SearchEnd::Cancelled);
        }
    }
    (files_searched, SearchEnd::Finished)
}

/// Run a whole search on the calling thread and return every match.
#[cfg(test)]
pub(crate) fn find_in_files(root: &Path, re: &Regex, file_pattern: &str) -> Vec<FileMatch> {
    let mut all = Vec::new();
    search_files(root, re, file_pattern, usize::MAX, &AtomicBool::new(false), |matches, _| {
        all.extend(matches);
        true
    });
    all
}

/// A message from a background search to the dialog.
#[derive(Debug)]
pub(crate) enum SearchEvent {
    /// New matches since the last event (possibly none), and files searched so far.
    Progress { matches: Vec<FileMatch>, files_searched: usize },
    /// The search is over. No further events follow.
    Done { files_searched: usize, end: SearchEnd },
}

/// Start a search on a background thread. Events arrive on the returned
/// channel, ending with [`SearchEvent::Done`]. Setting `cancel`, or dropping
/// the receiver, stops the search.
pub(crate) fn spawn_search(
    root: PathBuf,
    re: Regex,
    file_pattern: String,
    cancel: Arc<AtomicBool>,
) -> std::io::Result<mpsc::Receiver<SearchEvent>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("find-in-files".into())
        .spawn(move || {
            let (files_searched, end) =
                search_files(&root, &re, &file_pattern, MAX_MATCHES, &cancel, |matches, files_searched| {
                    tx.send(SearchEvent::Progress { matches, files_searched }).is_ok()
                });
            let _ = tx.send(SearchEvent::Done { files_searched, end });
        })?;
    Ok(rx)
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The dialog's status line: `end` is `None` while the search is running.
pub(crate) fn status_text(matches: usize, files_searched: usize, end: Option<SearchEnd>) -> String {
    let found = plural(matches, "match", "matches");
    let files = plural(files_searched, "file", "files");
    let open_hint = if matches == 1 {
        "Double-click it to open it."
    } else {
        "Double-click one to open it."
    };
    match end {
        None => format!("Searching\u{2026} {found} in {files} so far"),
        Some(SearchEnd::Finished) if matches == 0 => format!("No matches in {files}."),
        Some(SearchEnd::Finished) => format!("Found {found} in {files}. {open_hint}"),
        Some(SearchEnd::Cancelled) => format!("Stopped. Found {found} in {files} searched."),
        Some(SearchEnd::LimitReached) => format!(
            "Showing the first {matches} matches ({files} searched). Narrow the search to see the rest."
        ),
    }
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

/// Add `matches` to the end of the table, in one model update.
fn append_results(store: &gio::ListStore, matches: &[FileMatch]) {
    if matches.is_empty() {
        return;
    }
    let items: Vec<SearchResult> = matches.iter().map(SearchResult::from_match).collect();
    store.extend_from_slice(&items);
}

/// A search running on a background thread.
struct SearchJob {
    cancel: Arc<AtomicBool>,
    /// The main-loop timer that collects the search's results.
    poll: glib::SourceId,
    /// What is being searched for, kept for replacing once it finishes.
    re: Regex,
    regex_mode: bool,
    /// The settings it was started with: see `SearchUi::settings`.
    settings: Settings,
}

/// A search that ran to the end: what Replace All works from.
#[derive(Clone)]
pub(crate) struct Completed {
    re: Regex,
    regex_mode: bool,
    settings: Settings,
    /// The files with matches, in result order.
    files: Vec<PathBuf>,
    /// The number of matching lines.
    lines: usize,
}

/// The dialog's widgets and search state, shared by its signal handlers.
pub(crate) struct SearchUi {
    pub(crate) search_entry: gtk4::SearchEntry,
    case_check: gtk4::CheckButton,
    pub(crate) regex_check: gtk4::CheckButton,
    word_check: gtk4::CheckButton,
    pub(crate) filter_entry: gtk4::Entry,
    pub(crate) search_btn: gtk4::Button,
    pub(crate) stop_btn: gtk4::Button,
    root_label: gtk4::Label,
    pub(crate) status_label: gtk4::Label,
    pub(crate) store: gio::ListStore,
    pub(crate) replace_entry: gtk4::Entry,
    pub(crate) replace_btn: gtk4::Button,
    search_root: Box<dyn Fn() -> PathBuf>,
    /// The open document showing a file, if any: replacements in it go to
    /// the editor rather than the disk.
    open_document: Box<dyn Fn(&Path) -> Option<EditorView>>,
    job: RefCell<Option<SearchJob>>,
    files_searched: Cell<usize>,
    /// The last search, while its results still match the search settings.
    completed: RefCell<Option<Completed>>,
}

/// What a search was made with: its text, options, file filter and folder.
/// A search, running or finished, stands only for its own settings, so one
/// that finishes after they changed can't enable Replace All for files the
/// new ones leave out. (The settings themselves, not their change signals,
/// are compared: the search field reports its text a moment after it is
/// typed, often after the search for it has begun.)
#[derive(Clone, Debug, PartialEq)]
struct Settings {
    query: String,
    case: bool,
    regex: bool,
    word: bool,
    filter: String,
    root: PathBuf,
}

impl SearchUi {
    #[cfg(test)]
    pub(crate) fn is_searching(&self) -> bool {
        self.job.borrow().is_some()
    }

    /// Start a search with the current settings, replacing any running one.
    pub(crate) fn start(self: &Rc<Self>) {
        let query = self.search_entry.text().to_string();
        if query.is_empty() {
            return;
        }

        // A new search replaces a running one; its remaining results are
        // discarded so the two can never mix in the table.
        self.abandon();
        self.store.remove_all();
        self.files_searched.set(0);
        // The results go, whatever the settings: the table is emptied.
        self.completed.take();
        self.replace_btn.set_sensitive(false);

        let re = match build_search_regex(
            &query,
            self.case_check.is_active(),
            self.regex_check.is_active(),
            self.word_check.is_active(),
        ) {
            Ok(re) => re,
            Err(e) => {
                self.status_label.set_text(&format!("Invalid pattern: {e}"));
                self.stop_btn.set_sensitive(false);
                return;
            }
        };

        let root = (self.search_root)();
        self.root_label.set_text(&format!("Searching in: {}", root.display()));

        let cancel = Arc::new(AtomicBool::new(false));
        let regex_mode = self.regex_check.is_active();
        let rx = match spawn_search(root, re.clone(), self.filter_entry.text().to_string(), cancel.clone()) {
            Ok(rx) => rx,
            Err(e) => {
                self.status_label.set_text(&format!("Could not start the search: {e}"));
                self.stop_btn.set_sensitive(false);
                return;
            }
        };

        // The timer holds only a weak reference, so a closed dialog stops it.
        let ui = Rc::downgrade(self);
        let poll = glib::timeout_add_local(POLL_INTERVAL, move || match ui.upgrade() {
            Some(ui) => ui.collect(&rx),
            None => glib::ControlFlow::Break,
        });

        let settings = self.settings();
        self.job.replace(Some(SearchJob { cancel, poll, re, regex_mode, settings }));
        self.stop_btn.set_sensitive(true);
        self.status_label.set_text(&status_text(0, 0, None));
    }

    /// Ask the running search to stop. It finishes by reporting what it had
    /// searched, which `collect` shows.
    pub(crate) fn stop(&self) {
        if let Some(job) = self.job.borrow().as_ref() {
            job.cancel.store(true, Ordering::Relaxed);
            self.stop_btn.set_sensitive(false);
            self.status_label.set_text("Stopping\u{2026}");
        }
    }

    /// Stop the running search and discard anything it has not delivered yet.
    fn abandon(&self) {
        if let Some(job) = self.job.take() {
            job.cancel.store(true, Ordering::Relaxed);
            job.poll.remove();
        }
        self.stop_btn.set_sensitive(false);
    }

    /// Move everything the search has sent so far into the table. Runs on the
    /// main loop; returns `Break` once the search is over.
    fn collect(&self, rx: &mpsc::Receiver<SearchEvent>) -> glib::ControlFlow {
        let mut new_matches = Vec::new();
        let mut outcome = None;
        loop {
            match rx.try_recv() {
                Ok(SearchEvent::Progress { matches, files_searched }) => {
                    new_matches.extend(matches);
                    self.files_searched.set(files_searched);
                }
                Ok(SearchEvent::Done { files_searched, end }) => {
                    self.files_searched.set(files_searched);
                    outcome = Some(Some(end));
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                // The worker went away without saying it was done.
                Err(mpsc::TryRecvError::Disconnected) => {
                    outcome = Some(None);
                    break;
                }
            }
        }

        append_results(&self.store, &new_matches);
        let matches = self.store.n_items() as usize;
        let files = self.files_searched.get();

        match outcome {
            None => {
                let stopping = self
                    .job
                    .borrow()
                    .as_ref()
                    .is_some_and(|job| job.cancel.load(Ordering::Relaxed));
                if !stopping {
                    self.status_label.set_text(&status_text(matches, files, None));
                }
                glib::ControlFlow::Continue
            }
            Some(end) => {
                // This timer removes itself by returning Break, so drop the job
                // without removing its source.
                let job = self.job.replace(None);
                self.stop_btn.set_sensitive(false);
                self.status_label.set_text(&match end {
                    Some(end) => status_text(matches, files, Some(end)),
                    None => "The search stopped unexpectedly.".to_string(),
                });
                // Only a search that covered everything can be replaced: one
                // stopped early or cut off at the limit missed some matches.
                if let (Some(job), Some(SearchEnd::Finished)) = (job, end) {
                    if job.settings != self.settings() {
                        self.status_label.set_text("The search settings changed: search again to replace.");
                    } else if matches > 0 {
                        self.remember_results(job.re, job.regex_mode, job.settings);
                    }
                }
                glib::ControlFlow::Break
            }
        }
    }
}

impl SearchUi {
    /// Keep the finished search's results for Replace All.
    /// The search settings as they are now.
    fn settings(&self) -> Settings {
        Settings {
            query: self.search_entry.text().to_string(),
            case: self.case_check.is_active(),
            regex: self.regex_check.is_active(),
            word: self.word_check.is_active(),
            filter: self.filter_entry.text().to_string(),
            root: (self.search_root)(),
        }
    }

    fn remember_results(&self, re: Regex, regex_mode: bool, settings: Settings) {
        let mut files: Vec<PathBuf> = Vec::new();
        for i in 0..self.store.n_items() {
            if let Some(result) = self.store.item(i).and_downcast::<SearchResult>() {
                let path = result.path();
                if files.last() != Some(&path) {
                    files.push(path);
                }
            }
        }
        let lines = self.store.n_items() as usize;
        self.completed.replace(Some(Completed { re, regex_mode, settings, files, lines }));
        self.replace_btn.set_sensitive(true);
    }

    /// The search settings changed, so the results no longer describe what
    /// Replace All would change: it waits for another search.
    fn forget_results(&self) {
        let changed = self.completed.borrow().as_ref().is_some_and(|done| done.settings != self.settings());
        if changed && self.completed.take().is_some() {
            self.replace_btn.set_sensitive(false);
        }
    }

    /// Ask before replacing, saying what can and cannot be undone.
    pub(crate) fn confirm_replace_all(self: &Rc<Self>) {
        let Some(done) = self.completed.borrow().clone() else { return };
        let open = done.files.iter().filter(|f| (self.open_document)(f).is_some()).count();
        let closed = done.files.len() - open;

        let mut detail = Vec::new();
        if closed > 0 {
            detail.push(format!(
                "{} that {} not open will be changed on disk. This cannot be undone.",
                plural(closed, "file", "files"),
                if closed == 1 { "is" } else { "are" }
            ));
        }
        if open > 0 {
            detail.push(format!(
                "{} will be changed in the editor, where Undo reverses it; save {} as usual.",
                plural(open, "open document", "open documents"),
                if open == 1 { "it" } else { "them" }
            ));
        }
        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(format!(
                "Replace the matches on {} in {}?",
                plural(done.lines, "line", "lines"),
                plural(done.files.len(), "file", "files")
            ))
            .detail(detail.join("\n\n"))
            .buttons(["Cancel", "Replace All"])
            .cancel_button(0)
            .default_button(0)
            .build();
        let ui = self.clone();
        let parent = self.replace_btn.root().and_downcast::<gtk4::Window>();
        dialog.choose(parent.as_ref(), gio::Cancellable::NONE, move |answer| {
            if matches!(answer, Ok(1)) {
                ui.replace_all();
            }
        });
    }

    /// Replace the last search's matches with the replacement text: in the
    /// editor for open documents, on disk (on a background thread) for the
    /// rest. The results are cleared afterwards, as they no longer apply.
    pub(crate) fn replace_all(self: &Rc<Self>) {
        let Some(done) = self.completed.take() else { return };
        if done.settings != self.settings() {
            self.replace_btn.set_sensitive(false);
            return;
        }
        let with = crate::editor::replace::Replacement {
            text: self.replace_entry.text().to_string(),
            expand_groups: done.regex_mode,
        };
        self.replace_btn.set_sensitive(false);
        self.search_btn.set_sensitive(false);
        self.status_label.set_text("Replacing\u{2026}");

        let mut replaced = 0;
        let mut changed_files = 0;
        let mut on_disk = Vec::new();
        for file in &done.files {
            match (self.open_document)(file) {
                Some(editor) => {
                    let n = editor.replace_matches(&done.re, &with);
                    replaced += n;
                    changed_files += usize::from(n > 0);
                }
                None => on_disk.push(file.clone()),
            }
        }

        let (tx, rx) = mpsc::channel();
        let re = done.re.clone();
        let spawned = std::thread::Builder::new().name("replace-in-files".into()).spawn(move || {
            let results: Vec<(PathBuf, Result<usize, String>)> = on_disk
                .into_iter()
                .map(|path| {
                    let result = crate::editor::replace::replace_in_file(&path, &re, &with);
                    (path, result)
                })
                .collect();
            let _ = tx.send(results);
        });
        if let Err(e) = spawned {
            self.status_label.set_text(&format!("Could not start replacing: {e}"));
            self.search_btn.set_sensitive(true);
            return;
        }

        let ui = Rc::downgrade(self);
        glib::timeout_add_local(POLL_INTERVAL, move || {
            let Some(ui) = ui.upgrade() else { return glib::ControlFlow::Break };
            let results = match rx.try_recv() {
                Ok(results) => results,
                Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => Vec::new(),
            };
            let mut skipped = Vec::new();
            let (mut replaced, mut changed_files) = (replaced, changed_files);
            for (path, result) in results {
                match result {
                    Ok(n) => {
                        replaced += n;
                        changed_files += usize::from(n > 0);
                    }
                    Err(reason) => skipped.push((path, reason)),
                }
            }
            ui.finish_replace(replaced, changed_files, skipped);
            glib::ControlFlow::Break
        });
    }

    fn finish_replace(&self, replaced: usize, files: usize, skipped: Vec<(PathBuf, String)>) {
        self.store.remove_all();
        self.search_btn.set_sensitive(true);
        let mut text = format!(
            "Replaced {} in {}.",
            plural(replaced, "match", "matches"),
            plural(files, "file", "files")
        );
        let mut tooltip = String::new();
        if !skipped.is_empty() {
            let names: Vec<String> = skipped
                .iter()
                .map(|(p, _)| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())
                .collect();
            text.push_str(&format!(" Left {} alone: {}.", plural(skipped.len(), "file", "files"), names.join(", ")));
            tooltip = skipped
                .iter()
                .map(|(p, reason)| format!("{}: {}", p.display(), reason))
                .collect::<Vec<_>>()
                .join("\n");
        }
        self.status_label.set_text(&text);
        self.status_label.set_tooltip_text((!tooltip.is_empty()).then_some(tooltip.as_str()));
    }

    /// Whether Replace All is waiting for a replacement to finish.
    #[cfg(test)]
    pub(crate) fn is_replacing(&self) -> bool {
        !self.search_btn.is_sensitive()
    }
}


impl Drop for SearchUi {
    fn drop(&mut self) {
        // Make sure a worker never outlives its dialog.
        if let Some(job) = self.job.get_mut() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }
}

pub struct SearchDialog {
    window: gtk4::Window,
    ui: Rc<SearchUi>,
}

impl SearchDialog {
    /// `search_root` is asked for the folder to search each time a search
    /// runs, so it follows the sidebar. `on_open(path, line)` is called when a
    /// result is activated. The window is not modal, so it can stay open while
    /// you work through the results in the editor. The search itself runs on a
    /// background thread, and results appear as they are found.
    ///
    /// `open_document(path)` gives the open document showing `path`, if any:
    /// Replace All changes those in the editor, and other files on disk.
    pub fn new(
        parent: &impl IsA<gtk4::Widget>,
        search_root: impl Fn() -> PathBuf + 'static,
        on_open: impl Fn(PathBuf, u32) + 'static,
        open_document: impl Fn(&Path) -> Option<EditorView> + 'static,
    ) -> Self {
        let window = gtk4::Window::builder()
            .title("Find and Replace in Files")
            .default_width(600)
            .default_height(500)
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

        let stop_btn = gtk4::Button::with_label("Stop");
        stop_btn.set_sensitive(false);
        search_box.append(&stop_btn);

        content.append(&search_box);

        let replace_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let replace_entry = gtk4::Entry::new();
        replace_entry.set_hexpand(true);
        replace_entry.set_placeholder_text(Some("Replace with..."));
        replace_box.append(&replace_entry);
        let replace_btn = gtk4::Button::with_label("Replace All");
        replace_btn.set_sensitive(false);
        replace_btn.set_tooltip_text(Some("Search first; Replace All changes the matches found"));
        replace_box.append(&replace_btn);
        content.append(&replace_box);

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

        let root_label = gtk4::Label::new(None);
        root_label.set_halign(gtk4::Align::Start);
        root_label.set_ellipsize(gtk4::pango::EllipsizeMode::Start);
        root_label.add_css_class("dim-label");
        root_label.set_text(&format!("Searching in: {}", search_root().display()));
        content.append(&root_label);

        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_vexpand(true);

        let (results_view, store) = build_results_view();
        connect_result_activation(&results_view, on_open);
        scrolled.set_child(Some(&results_view));
        content.append(&scrolled);

        let status_label = gtk4::Label::new(Some("Ready"));
        status_label.set_halign(gtk4::Align::Start);
        status_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        status_label.add_css_class("dim-label");
        content.append(&status_label);

        window.set_child(Some(&content));

        let ui = Rc::new(SearchUi {
            search_entry,
            case_check,
            regex_check,
            word_check,
            filter_entry,
            search_btn,
            stop_btn,
            root_label,
            status_label,
            store,
            replace_entry,
            replace_btn,
            search_root: Box::new(search_root),
            open_document: Box::new(open_document),
            job: RefCell::new(None),
            files_searched: Cell::new(0),
            completed: RefCell::new(None),
        });

        {
            let ui_ref = ui.clone();
            ui.search_btn.connect_clicked(move |_| ui_ref.start());
        }
        {
            // Enter in the search field starts the search too.
            let ui_ref = ui.clone();
            ui.search_entry.connect_activate(move |_| ui_ref.start());
        }
        {
            let ui_ref = ui.clone();
            ui.stop_btn.connect_clicked(move |_| ui_ref.stop());
        }
        {
            let ui_ref = ui.clone();
            ui.replace_btn.connect_clicked(move |_| ui_ref.confirm_replace_all());
        }
        {
            // Results only stand for the settings they were found with.
            let weak = Rc::downgrade(&ui);
            let stale = move || {
                if let Some(ui) = weak.upgrade() {
                    ui.forget_results();
                }
            };
            let f = stale.clone();
            ui.search_entry.connect_search_changed(move |_| f());
            let f = stale.clone();
            ui.filter_entry.connect_changed(move |_| f());
            for check in [&ui.case_check, &ui.regex_check, &ui.word_check] {
                let f = stale.clone();
                check.connect_toggled(move |_| f());
            }
        }
        {
            // Closing the window abandons any search still running.
            let ui_ref = ui.clone();
            window.connect_close_request(move |_| {
                ui_ref.abandon();
                glib::Propagation::Proceed
            });
        }

        Self { window, ui }
    }

    pub fn present(&self) {
        self.window.present();
    }

    /// Put the keyboard focus in the replacement field.
    pub fn focus_replace(&self) {
        self.ui.replace_entry.grab_focus();
    }

    #[cfg(test)]
    pub(crate) fn ui(&self) -> Rc<SearchUi> {
        self.ui.clone()
    }

    #[cfg(test)]
    pub(crate) fn window(&self) -> gtk4::Window {
        self.window.clone()
    }
}

/// Turn a file-name glob into a regular expression. Only `*` (any run of
/// characters) and `?` (any one character) are special; everything else is
/// matched literally, so patterns like `*.c++` or `notes (1).txt` work.
fn glob_to_regex(pattern: &str) -> Option<Regex> {
    let body = regex::escape(pattern)
        .replace(r"\*", ".*")
        .replace(r"\?", ".");
    Regex::new(&format!("^{}$", body)).ok()
}

/// Where Find in Files should look: the folder open in the sidebar, otherwise
/// the folder of the current document, otherwise the directory the app was
/// started from.
pub(crate) fn pick_search_root(
    sidebar_folder: Option<PathBuf>,
    current_file: Option<PathBuf>,
    launch_dir: Option<PathBuf>,
) -> PathBuf {
    sidebar_folder
        .filter(|dir| dir.is_dir())
        .or_else(|| {
            current_file
                .and_then(|file| file.parent().map(Path::to_path_buf))
                .filter(|dir| dir.is_dir())
        })
        .or(launch_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Call `on_open(path, line)` when a result is activated (double-click or
/// Enter).
pub(crate) fn connect_result_activation(
    view: &gtk4::ColumnView,
    on_open: impl Fn(PathBuf, u32) + 'static,
) {
    view.connect_activate(move |view, position| {
        let Some(result) = view
            .model()
            .and_then(|m| m.item(position))
            .and_downcast::<SearchResult>()
        else {
            return;
        };
        on_open(result.path(), result.line());
    });
}

glib::wrapper! {
    /// One row of the find-in-files results table.
    pub struct SearchResult(ObjectSubclass<result_imp::SearchResult>);
}

impl SearchResult {
    fn from_match(m: &FileMatch) -> Self {
        let result: Self = glib::Object::new();
        result.imp().path.replace(m.path.clone());
        result.imp().file.replace(m.file.clone());
        result.imp().line.set(m.line);
        result.imp().text.replace(m.text.clone());
        result
    }

    pub fn path(&self) -> PathBuf {
        self.imp().path.borrow().clone()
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
        pub path: RefCell<std::path::PathBuf>,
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

    fn texts(matches: &[FileMatch]) -> Vec<String> {
        matches.iter().map(|m| m.text.clone()).collect()
    }

    #[test]
    fn cancelling_before_the_start_searches_nothing() {
        let tree = TempTree::new(&[]);
        tree.write("a.txt", "needle\n");
        let re = build_search_regex("needle", true, false, false).unwrap();

        let mut reports = 0;
        let (files, end) = search_files(tree.path(), &re, "", usize::MAX, &AtomicBool::new(true), |_, _| {
            reports += 1;
            true
        });
        assert_eq!((files, end, reports), (0, SearchEnd::Cancelled, 0));
    }

    #[test]
    fn cancelling_mid_search_stops_at_the_next_file() {
        let tree = TempTree::new(&[]);
        for i in 0..50 {
            tree.write(&format!("f{i:02}.txt"), "needle\n");
        }
        let re = build_search_regex("needle", true, false, false).unwrap();
        let cancel = AtomicBool::new(false);

        let (files, end) = search_files(tree.path(), &re, "", usize::MAX, &cancel, |_, _| {
            cancel.store(true, Ordering::Relaxed);
            true
        });
        assert_eq!((files, end), (1, SearchEnd::Cancelled));
    }

    #[test]
    fn a_departed_listener_stops_the_search() {
        let tree = TempTree::new(&[]);
        tree.write("a.txt", "needle\n");
        tree.write("b.txt", "needle\n");
        let re = build_search_regex("needle", true, false, false).unwrap();

        let (files, end) = search_files(tree.path(), &re, "", usize::MAX, &AtomicBool::new(false), |_, _| false);
        assert_eq!((files, end), (1, SearchEnd::Cancelled));
    }

    #[test]
    fn the_match_limit_stops_the_search() {
        let tree = TempTree::new(&[]);
        tree.write("a.txt", &"needle\n".repeat(30));
        tree.write("b.txt", "needle\n");
        let re = build_search_regex("needle", true, false, false).unwrap();

        let mut found = Vec::new();
        let (files, end) = search_files(tree.path(), &re, "", 10, &AtomicBool::new(false), |m, _| {
            found.extend(m);
            true
        });
        assert_eq!(found.len(), 10);
        assert_eq!((files, end), (1, SearchEnd::LimitReached), "b.txt should never be searched");
    }

    #[test]
    fn progress_is_reported_even_without_matches() {
        let tree = TempTree::new(&[]);
        for i in 0..250 {
            tree.write(&format!("f{i:03}.txt"), "nothing here\n");
        }
        let re = build_search_regex("needle", true, false, false).unwrap();

        let mut progress = Vec::new();
        let (files, end) = search_files(tree.path(), &re, "", usize::MAX, &AtomicBool::new(false), |m, files| {
            assert!(m.is_empty());
            progress.push(files);
            true
        });
        assert_eq!(progress, vec![100, 200]);
        assert_eq!((files, end), (250, SearchEnd::Finished));
    }

    /// Drain a background search's channel until it reports that it is done.
    fn run_to_completion(rx: mpsc::Receiver<SearchEvent>) -> (Vec<FileMatch>, usize, SearchEnd) {
        let mut all = Vec::new();
        loop {
            match rx.recv_timeout(Duration::from_secs(10)).expect("search went quiet") {
                SearchEvent::Progress { matches, .. } => all.extend(matches),
                SearchEvent::Done { files_searched, end } => return (all, files_searched, end),
            }
        }
    }

    #[test]
    fn background_search_delivers_the_same_results() {
        let tree = TempTree::new(&[]);
        tree.write("a.txt", "needle one\nskip\nneedle two\n");
        tree.write("sub/b.rs", "let needle = 3;\n");
        tree.write("c.md", "nothing\n");
        let re = build_search_regex("needle", true, false, false).unwrap();

        let expected = find_in_files(tree.path(), &re, "");
        let rx = spawn_search(tree.path().to_path_buf(), re, String::new(), Arc::new(AtomicBool::new(false)))
            .expect("spawn search thread");
        let (found, files, end) = run_to_completion(rx);

        assert_eq!(found, expected);
        assert_eq!(texts(&found), vec!["needle one", "needle two", "let needle = 3;"]);
        assert_eq!((files, end), (3, SearchEnd::Finished));
    }

    #[test]
    fn background_search_honours_cancel() {
        let tree = TempTree::new(&[]);
        tree.write("a.txt", "needle\n");
        let re = build_search_regex("needle", true, false, false).unwrap();

        let rx = spawn_search(tree.path().to_path_buf(), re, String::new(), Arc::new(AtomicBool::new(true)))
            .expect("spawn search thread");
        let (found, files, end) = run_to_completion(rx);
        assert!(found.is_empty());
        assert_eq!((files, end), (0, SearchEnd::Cancelled));
    }

    #[test]
    fn status_messages() {
        assert_eq!(status_text(0, 0, None), "Searching\u{2026} 0 matches in 0 files so far");
        assert_eq!(status_text(1, 1, None), "Searching\u{2026} 1 match in 1 file so far");
        assert_eq!(status_text(0, 12, Some(SearchEnd::Finished)), "No matches in 12 files.");
        assert_eq!(
            status_text(1, 3, Some(SearchEnd::Finished)),
            "Found 1 match in 3 files. Double-click it to open it."
        );
        assert_eq!(
            status_text(5, 3, Some(SearchEnd::Finished)),
            "Found 5 matches in 3 files. Double-click one to open it."
        );
        assert_eq!(status_text(5, 40, Some(SearchEnd::Cancelled)), "Stopped. Found 5 matches in 40 files searched.");
        assert!(status_text(10_000, 900, Some(SearchEnd::LimitReached)).starts_with("Showing the first 10000 matches"));
    }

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
        let hit = |file: &str, line: u32, text: &str| FileMatch {
            path: tree.path().join(file),
            file: file.into(),
            line,
            text: text.into(),
        };
        assert_eq!(
            found,
            vec![
                hit("a.txt", 1, "needle first"),
                hit("a.txt", 3, "needle again"),
                hit("b.rs", 2, "let needle = 1;"),
            ]
        );
    }

    #[test]
    fn hidden_files_and_folders_are_skipped() {
        let tree = TempTree::new(&[]);
        tree.write("visible.txt", "needle\n");
        tree.write(".git/config", "needle\n");
        tree.write(".env", "needle\n");
        tree.write("src/.cache/x.txt", "needle\n");

        let re = build_search_regex("needle", true, false, false).unwrap();
        let files: Vec<String> = find_in_files(tree.path(), &re, "").into_iter().map(|m| m.file).collect();
        assert_eq!(files, vec!["visible.txt".to_string()]);
    }

    #[test]
    fn searching_inside_a_hidden_root_still_works() {
        // Only entries *below* the root are filtered; a root that is itself a
        // dot-folder (say ~/.config/app) must still be searched.
        let tree = TempTree::new(&[]);
        tree.write(".config/app/settings.toml", "needle = 1\n");

        let re = build_search_regex("needle", true, false, false).unwrap();
        let found = find_in_files(&tree.path().join(".config"), &re, "");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file, "app/settings.toml");
    }

    #[test]
    fn glob_special_characters_are_literal() {
        let glob = |p: &str| glob_to_regex(p).expect("valid glob");

        assert!(glob("*.c++").is_match("main.c++"));
        assert!(!glob("*.c++").is_match("main.cpp"));

        assert!(glob("notes (1).txt").is_match("notes (1).txt"));
        assert!(glob("[draft]*.md").is_match("[draft] plan.md"));
        assert!(!glob("[draft]*.md").is_match("d.md"), "brackets are literal, not a class");

        assert!(glob("*.rs").is_match("main.rs"));
        assert!(!glob("*.rs").is_match("main.rs.bak"), "a pattern must match the whole name");
        assert!(!glob("*.rs").is_match("mainxrs"), "the dot is literal");

        assert!(glob("?.md").is_match("a.md"));
        assert!(!glob("?.md").is_match("ab.md"));
    }

    #[test]
    fn file_pattern_with_special_characters_finds_files() {
        let tree = TempTree::new(&[]);
        tree.write("engine.c++", "needle\n");
        tree.write("engine.cpp", "needle\n");

        let re = build_search_regex("needle", true, false, false).unwrap();
        let files: Vec<String> = find_in_files(tree.path(), &re, "*.c++").into_iter().map(|m| m.file).collect();
        assert_eq!(files, vec!["engine.c++".to_string()]);
    }

    #[test]
    fn search_root_prefers_sidebar_then_current_file_then_launch_dir() {
        let tree = TempTree::new(&["project/src/main.rs", "elsewhere/notes.txt"]);
        let project = tree.path().join("project");
        let notes = tree.path().join("elsewhere/notes.txt");
        let launch = Some(PathBuf::from("/launch/dir"));

        // The sidebar's folder wins.
        assert_eq!(pick_search_root(Some(project.clone()), Some(notes.clone()), launch.clone()), project);

        // No sidebar folder: the current document's folder.
        assert_eq!(
            pick_search_root(None, Some(notes.clone()), launch.clone()),
            tree.path().join("elsewhere")
        );

        // A sidebar folder that no longer exists is skipped.
        assert_eq!(
            pick_search_root(Some(tree.path().join("deleted")), Some(notes), launch.clone()),
            tree.path().join("elsewhere")
        );

        // Nothing open at all: where the app was started.
        assert_eq!(pick_search_root(None, None, launch), PathBuf::from("/launch/dir"));
        assert_eq!(pick_search_root(None, None, None), PathBuf::from("."));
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
