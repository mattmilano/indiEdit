//! Go to Symbol in Project: search the language servers' knowledge of the
//! whole project for a function, type, or other name, and open it.

use crate::editor::EditorView;
use crate::lsp::actions::{self, FoundSymbol, Place};
use crate::lsp::protocol;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type OpenHandler = Box<dyn Fn(&Place)>;

pub struct SymbolSearch {
    pub window: gtk4::Window,
    entry: gtk4::SearchEntry,
    list: gtk4::ListBox,
    scrolled: gtk4::ScrolledWindow,
    status: gtk4::Label,
    editor: glib::WeakRef<EditorView>,
    results: RefCell<Vec<FoundSymbol>>,
    /// Counts searches, so only the latest one's answer is shown.
    generation: Cell<u64>,
    on_open: OpenHandler,
}

impl SymbolSearch {
    /// A search window over `parent`, searching first with the server of
    /// `editor`, starting from `query`. `on_open` gets the place chosen.
    pub fn new(
        parent: &impl IsA<gtk4::Window>,
        editor: Option<&EditorView>,
        query: &str,
        on_open: impl Fn(&Place) + 'static,
    ) -> Rc<Self> {
        let window = gtk4::Window::builder()
            .title("Go to Symbol in Project")
            .modal(true)
            .transient_for(parent)
            .default_width(640)
            .default_height(460)
            .build();
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        content.set_margin_start(12);
        content.set_margin_end(12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        let entry = gtk4::SearchEntry::new();
        entry.set_placeholder_text(Some("Function, type, or other name"));
        content.append(&entry);
        let list = gtk4::ListBox::new();
        list.set_selection_mode(gtk4::SelectionMode::Browse);
        list.set_activate_on_single_click(false);
        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_vexpand(true);
        scrolled.set_hscrollbar_policy(gtk4::PolicyType::Never);
        scrolled.set_child(Some(&list));
        content.append(&scrolled);
        let status = gtk4::Label::new(None);
        status.set_xalign(0.0);
        status.add_css_class("dim-label");
        status.set_ellipsize(pango::EllipsizeMode::End);
        content.append(&status);
        window.set_child(Some(&content));

        let search = Rc::new(SymbolSearch {
            window,
            entry,
            list,
            scrolled,
            status,
            editor: editor.map(|e| e.downgrade()).unwrap_or_default(),
            results: RefCell::new(Vec::new()),
            generation: Cell::new(0),
            on_open: Box::new(on_open),
        });

        let weak = Rc::downgrade(&search);
        search.entry.connect_search_changed(move |entry| {
            if let Some(search) = weak.upgrade() {
                search.search(entry.text().as_str());
            }
        });
        let weak = Rc::downgrade(&search);
        search.entry.connect_activate(move |_| {
            if let Some(search) = weak.upgrade() {
                let index = search.list.selected_row().map(|r| r.index()).unwrap_or(0);
                search.open(index.max(0) as usize);
            }
        });
        let weak = Rc::downgrade(&search);
        search.entry.connect_stop_search(move |_| {
            if let Some(search) = weak.upgrade() {
                search.window.close();
            }
        });
        // Up and Down in the search field move through the results.
        let keys = gtk4::EventControllerKey::new();
        let weak = Rc::downgrade(&search);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(search) = weak.upgrade() else { return glib::Propagation::Proceed };
            let step = match key {
                gtk4::gdk::Key::Down => 1,
                gtk4::gdk::Key::Up => -1,
                gtk4::gdk::Key::Page_Down => 10,
                gtk4::gdk::Key::Page_Up => -10,
                _ => return glib::Propagation::Proceed,
            };
            search.move_selection(step);
            glib::Propagation::Stop
        });
        search.entry.add_controller(keys);
        let weak = Rc::downgrade(&search);
        search.list.connect_row_activated(move |_, row| {
            if let Some(search) = weak.upgrade() {
                search.open(row.index() as usize);
            }
        });

        // The window keeps the search alive until it closes, so callers
        // need not hold on to it.
        let keep = RefCell::new(Some(search.clone()));
        search.window.connect_close_request(move |_| {
            keep.take();
            glib::Propagation::Proceed
        });

        search.entry.set_text(query);
        search.entry.select_region(0, -1);
        if query.is_empty() {
            search.status.set_text("Type to search the project");
        }
        search
    }

    pub fn present(&self) {
        self.window.present();
        self.entry.grab_focus();
    }

    /// Search for `query`, showing the results when they come.
    pub fn search(self: &Rc<Self>, query: &str) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let query = query.trim().to_string();
        if query.is_empty() {
            self.show(Vec::new());
            self.status.set_text("Type to search the project");
            return;
        }
        self.status.set_text("Searching\u{2026}");
        let editor = self.editor.upgrade();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = actions::workspace_symbols(editor.as_ref(), &query).await;
            let Some(search) = weak.upgrade() else { return };
            if search.generation.get() != generation {
                return;
            }
            match result {
                Ok(found) => {
                    let count = found.len();
                    search.show(found);
                    search.status.set_text(&match count {
                        0 => format!("No symbols match \u{201c}{}\u{201d}", query),
                        1 => "1 symbol".to_string(),
                        n if n >= actions::MAX_SYMBOLS => format!("The first {} symbols: type more to narrow them", n),
                        n => format!("{} symbols", n),
                    });
                }
                Err(e) => {
                    search.show(Vec::new());
                    search.status.set_text(&e);
                }
            }
        });
    }

    fn show(&self, found: Vec<FoundSymbol>) {
        self.list.remove_all();
        for item in &found {
            self.list.append(&row(item));
        }
        self.results.replace(found);
        if let Some(first) = self.list.row_at_index(0) {
            self.list.select_row(Some(&first));
        }
    }

    fn move_selection(&self, step: i32) {
        let count = self.results.borrow().len() as i32;
        if count == 0 {
            return;
        }
        let current = self.list.selected_row().map(|r| r.index()).unwrap_or(0);
        let next = (current + step).clamp(0, count - 1);
        if let Some(row) = self.list.row_at_index(next) {
            self.list.select_row(Some(&row));
            // Keep it in view, leaving the keyboard in the search field.
            if let Some(bounds) = row.compute_bounds(&self.list) {
                let adjustment = self.scrolled.vadjustment();
                let (top, bottom) = (bounds.y() as f64, (bounds.y() + bounds.height()) as f64);
                if top < adjustment.value() {
                    adjustment.set_value(top);
                } else if bottom > adjustment.value() + adjustment.page_size() {
                    adjustment.set_value(bottom - adjustment.page_size());
                }
            }
        }
    }

    /// Open the result in row `index`, finding its exact place first if the
    /// server left that out.
    pub fn open(self: &Rc<Self>, index: usize) {
        let Some(found) = self.results.borrow().get(index).cloned() else { return };
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let place = actions::locate(&found).await;
            let Some(search) = weak.upgrade() else { return };
            match place {
                Ok(place) => {
                    search.window.close();
                    (search.on_open)(&place);
                }
                Err(e) => search.status.set_text(&e),
            }
        });
    }

    /// The rows shown, as "name — detail — file:line", for tests.
    #[cfg(test)]
    pub fn rows(&self) -> Vec<String> {
        self.results.borrow().iter().map(|f| format!("{} \u{2014} {} \u{2014} {}", f.symbol.name, detail(f), location(f))).collect()
    }

    #[cfg(test)]
    pub fn status_text(&self) -> String {
        self.status.text().to_string()
    }

    #[cfg(test)]
    pub fn set_query(&self, query: &str) {
        self.entry.set_text(query);
    }

    #[cfg(test)]
    pub fn selected(&self) -> Option<i32> {
        self.list.selected_row().map(|r| r.index())
    }

    #[cfg(test)]
    pub fn press(&self, key: gtk4::gdk::Key) {
        let step = if key == gtk4::gdk::Key::Down { 1 } else { -1 };
        self.move_selection(step);
    }
}

/// "function in geometry".
fn detail(found: &FoundSymbol) -> String {
    let kind = protocol::symbol_kind_name(found.symbol.kind);
    match &found.symbol.container {
        Some(container) => format!("{} in {}", kind, container),
        None => kind.to_string(),
    }
}

/// "src/shapes.rs:12", relative to the project, or just the file when the
/// line is not known yet.
fn location(found: &FoundSymbol) -> String {
    let path = &found.symbol.path;
    let name = path.strip_prefix(found.root()).unwrap_or(path).to_string_lossy().to_string();
    let name = if name.is_empty() { path.display().to_string() } else { name };
    match found.symbol.range {
        Some(range) => format!("{}:{}", name, range.start.line + 1),
        None => name,
    }
}

fn row(found: &FoundSymbol) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    row.set_margin_start(6);
    row.set_margin_end(6);
    row.set_margin_top(4);
    row.set_margin_bottom(4);
    let icon = gtk4::Image::new();
    icon.set_pixel_size(16);
    if let Some(name) = protocol::symbol_icon(found.symbol.kind) {
        icon.set_icon_name(Some(name));
    }
    row.append(&icon);
    let name = gtk4::Label::new(None);
    name.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(&found.symbol.name)));
    name.set_xalign(0.0);
    row.append(&name);
    let kind = gtk4::Label::new(Some(&detail(found)));
    kind.add_css_class("dim-label");
    kind.set_xalign(0.0);
    kind.set_ellipsize(pango::EllipsizeMode::End);
    kind.set_hexpand(true);
    row.append(&kind);
    let place = gtk4::Label::new(Some(&location(found)));
    place.add_css_class("dim-label");
    place.set_ellipsize(pango::EllipsizeMode::Start);
    place.set_max_width_chars(40);
    place.set_tooltip_text(Some(&found.symbol.path.display().to_string()));
    row.append(&place);
    row
}

