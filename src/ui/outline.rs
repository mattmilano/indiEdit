//! Go to Symbol: the current document's outline, from its language server
//! when one follows it (nested, with kinds and details), or else from
//! indiEdit's own scanner. Typing narrows it to the matching names.

use super::picker::Picker;
use crate::editor::symbols::{scan_symbols, SymbolKind};
use crate::editor::EditorView;
use crate::lsp::{actions, completion, protocol};
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

/// A symbol in the outline.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    /// Such as a function's signature.
    pub detail: Option<String>,
    /// Its kind in words ("function", "struct").
    pub kind: String,
    pub icon: Option<&'static str>,
    /// For the scanner's symbols, which have no icon.
    pub glyph: &'static str,
    pub depth: usize,
    /// What it is inside ("Circle › area").
    pub container: Option<String>,
    /// Where its name is: line and character column, from 0.
    pub line: u32,
    pub column: u32,
    /// The lines it spans, to find the one the cursor is in.
    pub first_line: u32,
    pub last_line: u32,
}

type OpenHandler = Box<dyn Fn(u32, u32)>;

pub struct Outline {
    picker: Rc<Picker>,
    items: RefCell<Vec<Item>>,
    /// Which items the rows show, in order.
    shown: RefCell<Vec<usize>>,
    /// Where the outline came from, for the status line.
    source: RefCell<String>,
    cursor_line: u32,
    on_open: OpenHandler,
}

impl Outline {
    /// The outline of `editor`'s document over `parent`. `on_open` gets the
    /// line and column (from 0) of the symbol chosen. The window keeps the
    /// outline alive until it closes.
    pub fn new(parent: &impl IsA<gtk4::Window>, editor: &EditorView, on_open: impl Fn(u32, u32) + 'static) -> Rc<Self> {
        let picker = Picker::new(parent, "Go to Symbol", "Name of a function, type, or heading");
        let outline = Rc::new(Outline {
            picker: picker.clone(),
            items: RefCell::new(Vec::new()),
            shown: RefCell::new(Vec::new()),
            source: RefCell::new(String::new()),
            cursor_line: editor.cursor_iter().map_or(0, |i| i.line().max(0) as u32),
            on_open: Box::new(on_open),
        });
        let weak = Rc::downgrade(&outline);
        picker.connect_query(move |text| {
            if let Some(outline) = weak.upgrade() {
                outline.filter(text);
            }
        });
        let weak = Rc::downgrade(&outline);
        picker.connect_choose(move |index| {
            if let Some(outline) = weak.upgrade() {
                outline.choose(index);
            }
        });
        picker.keep_alive(outline.clone());
        picker.set_status("Loading\u{2026}");

        let editor = editor.clone();
        let weak = Rc::downgrade(&outline);
        glib::MainContext::default().spawn_local(async move {
            let (items, source) = load(&editor).await;
            let Some(outline) = weak.upgrade() else { return };
            outline.items.replace(items);
            outline.source.replace(source);
            let query = outline.picker.query();
            outline.filter(&query);
        });
        outline
    }

    pub fn present(&self) {
        self.picker.present();
    }

    /// Show the symbols matching `query`: with none, the whole outline,
    /// nested, starting at the symbol the cursor is in; otherwise the
    /// matches, best first.
    pub fn filter(&self, query: &str) {
        let items = self.items.borrow();
        let query = query.trim().to_lowercase();
        let (shown, selected): (Vec<usize>, Option<usize>) = if query.is_empty() {
            // The innermost symbol around the cursor comes last in document
            // order among those around it.
            let here = items
                .iter()
                .rposition(|i| i.first_line <= self.cursor_line && self.cursor_line <= i.last_line);
            ((0..items.len()).collect(), here)
        } else {
            let mut matches: Vec<usize> =
                (0..items.len()).filter(|&i| completion::match_quality(&items[i].name, &query).is_some()).collect();
            matches.sort_by_key(|&i| (actions::symbol_rank(&items[i].name, &query), i));
            (matches, None)
        };
        let rows = shown.iter().map(|&i| row(&items[i], query.is_empty()).upcast()).collect();
        self.picker.set_rows(rows, selected);
        let count = |n: usize| if n == 1 { "1 symbol".to_string() } else { format!("{} symbols", n) };
        let source = self.source.borrow();
        self.picker.set_status(&match (query.is_empty(), shown.len()) {
            (true, n) => format!("{} {}", count(n), source),
            (false, 0) => format!("No symbols match \u{201c}{}\u{201d} {}", query, source),
            (false, n) => format!("{} of {} {}", n, count(items.len()), source),
        });
        self.shown.replace(shown);
    }

    fn choose(&self, index: usize) {
        let item = self.shown.borrow().get(index).and_then(|&i| self.items.borrow().get(i).cloned());
        if let Some(item) = item {
            self.picker.close();
            (self.on_open)(item.line, item.column);
        }
    }

    /// The rows shown, as "name — detail — line N", indented two spaces a
    /// level, for tests.
    #[cfg(test)]
    pub fn rows(&self) -> Vec<String> {
        let items = self.items.borrow();
        let nested = self.picker.query().trim().is_empty();
        self.shown
            .borrow()
            .iter()
            .map(|&i| {
                let item = &items[i];
                let indent = if nested { "  ".repeat(item.depth) } else { String::new() };
                format!("{}{} \u{2014} {} \u{2014} line {}", indent, item.name, detail_text(item, nested), item.line + 1)
            })
            .collect()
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
    pub fn selected(&self) -> Option<usize> {
        self.picker.selected()
    }

    #[cfg(test)]
    pub fn choose_row(&self, index: usize) {
        self.choose(index);
    }

    #[cfg(test)]
    pub fn window(&self) -> gtk4::Window {
        self.picker.window.clone()
    }
}

/// The outline from the language server, or else indiEdit's own, with
/// where it came from.
async fn load(editor: &EditorView) -> (Vec<Item>, String) {
    match actions::document_symbols(editor).await {
        Ok((symbols, server, encoding)) if !symbols.is_empty() => {
            let items = symbols
                .into_iter()
                .map(|s| {
                    let (line, column) = editor
                        .iter_at_lsp(s.selection, encoding)
                        .map_or((s.selection.line, 0), |i| (i.line().max(0) as u32, i.line_offset().max(0) as u32));
                    Item {
                        kind: protocol::symbol_kind_name(s.kind).to_string(),
                        icon: protocol::symbol_icon(s.kind),
                        glyph: "\u{2022}",
                        name: s.name,
                        detail: s.detail,
                        depth: s.depth,
                        container: s.container,
                        line,
                        column,
                        first_line: s.range.start.line,
                        last_line: s.range.end.line,
                    }
                })
                .collect();
            (items, format!("from {}", server))
        }
        Ok((_, server, _)) => (scanned(editor), format!("found by indiEdit ({} found none)", server)),
        Err(why) => (scanned(editor), format!("found by indiEdit \u{2014} {}", why)),
    }
}

/// The symbols indiEdit's own scanner finds.
fn scanned(editor: &EditorView) -> Vec<Item> {
    scan_symbols(&editor.text(), &editor.language_name())
        .into_iter()
        .map(|s| {
            let line = (s.line - 1).max(0) as u32;
            let (kind, icon) = match s.kind {
                SymbolKind::Function => ("function", Some("lang-function-symbolic")),
                SymbolKind::Class => ("class", Some("lang-class-symbolic")),
                SymbolKind::Heading => ("heading", None),
                SymbolKind::Other => ("symbol", None),
            };
            Item {
                name: s.name,
                detail: None,
                kind: kind.to_string(),
                icon,
                glyph: s.kind.icon(),
                depth: 0,
                container: None,
                line,
                column: 0,
                // The cursor is "in" the last symbol above it.
                first_line: line,
                last_line: u32::MAX,
            }
        })
        .collect()
}

/// What follows the name: the detail, or the kind; when the list is
/// flattened by a search, what the symbol is inside too.
fn detail_text(item: &Item, nested: bool) -> String {
    let what = item.detail.clone().unwrap_or_else(|| item.kind.clone());
    match (&item.container, nested) {
        (Some(container), false) => format!("{} \u{2014} in {}", what, container),
        _ => what,
    }
}

fn row(item: &Item, nested: bool) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let depth = if nested { item.depth as i32 } else { 0 };
    row.set_margin_start(6 + 18 * depth);
    row.set_margin_end(6);
    row.set_margin_top(3);
    row.set_margin_bottom(3);
    match item.icon {
        Some(icon) => {
            let image = gtk4::Image::from_icon_name(icon);
            image.set_pixel_size(16);
            row.append(&image);
        }
        None => {
            let glyph = gtk4::Label::new(Some(item.glyph));
            glyph.set_width_chars(2);
            row.append(&glyph);
        }
    }
    let name = gtk4::Label::new(None);
    name.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(&item.name)));
    name.set_xalign(0.0);
    row.append(&name);
    let detail = gtk4::Label::new(Some(&detail_text(item, nested)));
    detail.add_css_class("dim-label");
    detail.set_xalign(0.0);
    detail.set_ellipsize(pango::EllipsizeMode::End);
    detail.set_hexpand(true);
    row.append(&detail);
    let line = gtk4::Label::new(Some(&format!("line {}", item.line + 1)));
    line.add_css_class("dim-label");
    row.append(&line);
    row
}
