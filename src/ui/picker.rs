//! A window for picking one of a list by typing: a search field over a
//! list, with a line of status below. Up and Down in the search field move
//! through the list, Enter (or a double-click) chooses, Escape closes.
//!
//! Go to Symbol and Go to Symbol in Project are built on it.

use gtk4::prelude::*;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub struct Picker {
    pub window: gtk4::Window,
    entry: gtk4::SearchEntry,
    list: gtk4::ListBox,
    scrolled: gtk4::ScrolledWindow,
    status: gtk4::Label,
    rows: Cell<usize>,
    on_choose: RefCell<Option<Rc<dyn Fn(usize)>>>,
}

impl Picker {
    pub fn new(parent: &impl IsA<gtk4::Window>, title: &str, placeholder: &str) -> Rc<Self> {
        let window = gtk4::Window::builder()
            .title(title)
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
        entry.set_placeholder_text(Some(placeholder));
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

        let picker = Rc::new(Picker {
            window,
            entry,
            list,
            scrolled,
            status,
            rows: Cell::new(0),
            on_choose: RefCell::new(None),
        });

        let weak = Rc::downgrade(&picker);
        picker.entry.connect_activate(move |_| {
            if let Some(picker) = weak.upgrade() {
                picker.choose(picker.selected().unwrap_or(0));
            }
        });
        let weak = Rc::downgrade(&picker);
        picker.list.connect_row_activated(move |_, row| {
            if let Some(picker) = weak.upgrade() {
                picker.choose(row.index().max(0) as usize);
            }
        });
        let window = picker.window.downgrade();
        picker.entry.connect_stop_search(move |_| {
            if let Some(window) = window.upgrade() {
                window.close();
            }
        });
        let keys = gtk4::EventControllerKey::new();
        let weak = Rc::downgrade(&picker);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(picker) = weak.upgrade() else { return glib::Propagation::Proceed };
            let step = match key {
                gtk4::gdk::Key::Down => 1,
                gtk4::gdk::Key::Up => -1,
                gtk4::gdk::Key::Page_Down => 10,
                gtk4::gdk::Key::Page_Up => -10,
                _ => return glib::Propagation::Proceed,
            };
            picker.move_selection(step);
            glib::Propagation::Stop
        });
        picker.entry.add_controller(keys);
        picker
    }

    /// Call `f` with the text typed, as it changes.
    pub fn connect_query(&self, f: impl Fn(&str) + 'static) {
        self.entry.connect_search_changed(move |entry| f(entry.text().as_str()));
    }

    /// Call `f` with the row chosen.
    pub fn connect_choose(&self, f: impl Fn(usize) + 'static) {
        self.on_choose.replace(Some(Rc::new(f)));
    }

    fn choose(&self, index: usize) {
        if index >= self.rows.get() {
            return;
        }
        let handler = self.on_choose.borrow().clone();
        if let Some(handler) = handler {
            handler(index);
        }
    }

    /// Keep `owner` (what built the picker) alive until the window closes,
    /// so its creator need not hold on to it.
    pub fn keep_alive(&self, owner: Rc<dyn Any>) {
        let kept = RefCell::new(Some(owner));
        self.window.connect_close_request(move |_| {
            kept.take();
            glib::Propagation::Proceed
        });
    }

    /// Show `rows`, with `selected` chosen and scrolled to.
    pub fn set_rows(&self, rows: Vec<gtk4::Widget>, selected: Option<usize>) {
        self.list.remove_all();
        self.rows.set(rows.len());
        for row in &rows {
            self.list.append(row);
        }
        if !rows.is_empty() {
            self.select(selected.unwrap_or(0).min(rows.len() - 1));
        }
    }

    pub fn set_status(&self, text: &str) {
        self.status.set_text(text);
    }

    #[cfg(test)]
    pub fn status(&self) -> String {
        self.status.text().to_string()
    }

    /// The text typed.
    pub fn query(&self) -> String {
        self.entry.text().to_string()
    }

    /// Put `text` in the search field, selected so typing replaces it.
    pub fn set_query(&self, text: &str) {
        self.entry.set_text(text);
        self.entry.select_region(0, -1);
    }

    pub fn selected(&self) -> Option<usize> {
        self.list.selected_row().map(|r| r.index().max(0) as usize)
    }

    /// Choose row `index` and bring it into view, leaving the keyboard in
    /// the search field.
    pub fn select(&self, index: usize) {
        let Some(row) = self.list.row_at_index(index as i32) else { return };
        self.list.select_row(Some(&row));
        self.scroll_to(&row, true);
    }

    fn scroll_to(&self, row: &gtk4::ListBoxRow, retry: bool) {
        match row.compute_bounds(&self.list) {
            Some(bounds) if bounds.height() > 0.0 => {
                let adjustment = self.scrolled.vadjustment();
                let (top, bottom) = (bounds.y() as f64, (bounds.y() + bounds.height()) as f64);
                if top < adjustment.value() {
                    adjustment.set_value(top);
                } else if bottom > adjustment.value() + adjustment.page_size() {
                    // Leave the row a little way down, not at the bottom edge.
                    adjustment.set_value((top - adjustment.page_size() / 3.0).max(0.0));
                }
            }
            // Not laid out yet (the window is just opening): try once more
            // when it is.
            _ if retry => {
                let (list, scrolled, row) = (self.list.clone(), self.scrolled.clone(), row.clone());
                glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
                    if let Some(bounds) = row.compute_bounds(&list) {
                        let adjustment = scrolled.vadjustment();
                        let top = bounds.y() as f64;
                        if top + bounds.height() as f64 > adjustment.value() + adjustment.page_size() {
                            adjustment.set_value((top - adjustment.page_size() / 3.0).max(0.0));
                        }
                    }
                });
            }
            _ => {}
        }
    }

    pub fn move_selection(&self, step: i32) {
        let count = self.rows.get() as i32;
        if count == 0 {
            return;
        }
        let current = self.selected().map(|i| i as i32).unwrap_or(0);
        self.select((current + step).clamp(0, count - 1) as usize);
    }

    pub fn present(&self) {
        self.window.present();
        self.entry.grab_focus();
    }

    pub fn close(&self) {
        self.window.close();
    }
}
