//! The References tab of the bottom panel: where a symbol is used, or the
//! places it is defined, as a table like Find in Files' results.

use super::search::{build_results_view, show_results, FileMatch};
use crate::lsp::actions::Place;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

type OpenHandler = Box<dyn Fn(&Path, u32, u32)>;

pub struct ReferencesPanel {
    pub widget: gtk4::Box,
    title: gtk4::Label,
    store: gio::ListStore,
    places: RefCell<Vec<Place>>,
    on_open: RefCell<Option<OpenHandler>>,
}

impl ReferencesPanel {
    pub fn new() -> Rc<Self> {
        let widget = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let title = gtk4::Label::new(None);
        title.set_xalign(0.0);
        title.set_margin_start(8);
        title.set_margin_top(4);
        title.set_margin_bottom(4);
        title.add_css_class("dim-label");
        widget.append(&title);
        let (view, store) = build_results_view();
        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_vexpand(true);
        scrolled.set_child(Some(&view));
        widget.append(&scrolled);

        let panel = Rc::new(ReferencesPanel {
            widget,
            title,
            store,
            places: RefCell::new(Vec::new()),
            on_open: RefCell::new(None),
        });
        let weak = Rc::downgrade(&panel);
        view.connect_activate(move |_, position| {
            if let Some(panel) = weak.upgrade() {
                panel.activate(position as usize);
            }
        });
        panel
    }

    /// Call `f(path, line, column)` (from 1) when a place is chosen.
    pub fn connect_open(&self, f: impl Fn(&Path, u32, u32) + 'static) {
        self.on_open.replace(Some(Box::new(f)));
    }

    /// List `places` under `title`, with file names shown relative to `root`.
    pub fn show(&self, title: &str, places: Vec<Place>, root: Option<&Path>) {
        self.title.set_text(title);
        let matches: Vec<FileMatch> = places
            .iter()
            .map(|p| FileMatch {
                path: p.path.clone(),
                file: display_name(&p.path, root),
                line: p.line + 1,
                text: p.text.trim().to_string(),
            })
            .collect();
        show_results(&self.store, &matches);
        self.places.replace(places);
    }

    /// Open the place in row `index`.
    pub fn activate(&self, index: usize) {
        let place = self.places.borrow().get(index).cloned();
        if let (Some(place), Some(open)) = (place, self.on_open.borrow().as_ref()) {
            open(&place.path, place.line + 1, place.column + 1);
        }
    }

    #[cfg(test)]
    pub fn rows(&self) -> Vec<(String, u32, String)> {
        use super::search::SearchResult;
        (0..self.store.n_items())
            .filter_map(|i| self.store.item(i).and_downcast::<SearchResult>())
            .map(|r| (r.file(), r.line(), r.text()))
            .collect()
    }

    #[cfg(test)]
    pub fn title(&self) -> String {
        self.title.text().to_string()
    }
}

/// `path` relative to `root` if it is inside it, otherwise in full.
fn display_name(path: &Path, root: Option<&Path>) -> String {
    root.and_then(|r| path.strip_prefix(r).ok())
        .unwrap_or(path)
        .to_string_lossy()
        .to_string()
}

