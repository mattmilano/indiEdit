//! Go to Symbol in Project: search the language servers' knowledge of the
//! whole project for a function, type, or other name, and open it.

use crate::editor::EditorView;
use crate::lsp::actions::{self, FoundSymbol, Place};
use super::picker::Picker;
use crate::lsp::protocol;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type OpenHandler = Box<dyn Fn(&Place)>;

pub struct SymbolSearch {
    picker: Rc<Picker>,
    editor: glib::WeakRef<EditorView>,
    results: RefCell<Vec<FoundSymbol>>,
    /// Counts searches, so only the latest one's answer is shown.
    generation: Cell<u64>,
    on_open: OpenHandler,
}

impl SymbolSearch {
    /// A search window over `parent`, searching first with the server of
    /// `editor`, starting from `query`. `on_open` gets the place chosen.
    /// The window keeps the search alive until it closes.
    pub fn new(
        parent: &impl IsA<gtk4::Window>,
        editor: Option<&EditorView>,
        query: &str,
        on_open: impl Fn(&Place) + 'static,
    ) -> Rc<Self> {
        let picker = Picker::new(parent, "Go to Symbol in Project", "Function, type, or other name");
        let search = Rc::new(SymbolSearch {
            picker: picker.clone(),
            editor: editor.map(|e| e.downgrade()).unwrap_or_default(),
            results: RefCell::new(Vec::new()),
            generation: Cell::new(0),
            on_open: Box::new(on_open),
        });
        let weak = Rc::downgrade(&search);
        picker.connect_query(move |text| {
            if let Some(search) = weak.upgrade() {
                search.search(text);
            }
        });
        let weak = Rc::downgrade(&search);
        picker.connect_choose(move |index| {
            if let Some(search) = weak.upgrade() {
                search.open(index);
            }
        });
        picker.keep_alive(search.clone());
        picker.set_query(query);
        if query.is_empty() {
            picker.set_status("Type to search the project");
        }
        search
    }

    pub fn present(&self) {
        self.picker.present();
    }

    /// Search for `query`, showing the results when they come.
    pub fn search(self: &Rc<Self>, query: &str) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let query = query.trim().to_string();
        if query.is_empty() {
            self.show(Vec::new());
            self.picker.set_status("Type to search the project");
            return;
        }
        self.picker.set_status("Searching\u{2026}");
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
                    search.picker.set_status(&match count {
                        0 => format!("No symbols match \u{201c}{}\u{201d}", query),
                        1 => "1 symbol".to_string(),
                        n if n >= actions::MAX_SYMBOLS => format!("The first {} symbols: type more to narrow them", n),
                        n => format!("{} symbols", n),
                    });
                }
                Err(e) => {
                    search.show(Vec::new());
                    search.picker.set_status(&e);
                }
            }
        });
    }

    fn show(&self, found: Vec<FoundSymbol>) {
        self.picker.set_rows(found.iter().map(|f| row(f).upcast()).collect(), None);
        self.results.replace(found);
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
                    search.picker.close();
                    (search.on_open)(&place);
                }
                Err(e) => search.picker.set_status(&e),
            }
        });
    }

    /// The rows shown, as "name — detail — file:line", for tests.
    #[cfg(test)]
    pub fn rows(&self) -> Vec<String> {
        self.results.borrow().iter().map(|f| format!("{} \u{2014} {} \u{2014} {}", f.symbol.name, detail(f), location(f))).collect()
    }

    #[cfg(test)]
    pub fn window(&self) -> gtk4::Window {
        self.picker.window.clone()
    }

    #[cfg(test)]
    pub fn status_text(&self) -> String {
        self.picker.status()
    }

    #[cfg(test)]
    pub fn set_query(&self, query: &str) {
        self.picker.set_query(query);
    }

    #[cfg(test)]
    pub fn selected(&self) -> Option<i32> {
        self.picker.selected().map(|i| i as i32)
    }

    #[cfg(test)]
    pub fn press(&self, key: gtk4::gdk::Key) {
        self.picker.move_selection(if key == gtk4::gdk::Key::Down { 1 } else { -1 });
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

