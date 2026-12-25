//! Where a project's tools run, in a popover opened from the status bar:
//! this computer, or one of the user's boxes. Nothing here starts a box but
//! its button to.

use crate::execution::boxes::Listing;
use crate::execution::Target;
use crate::utils::WidgetMarginExt;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

/// What one row of the list chooses.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    target: Target,
    title: String,
    detail: String,
}

/// `folder`, with the home folder as `~`.
fn short_path(folder: &Path) -> String {
    match dirs::home_dir().as_ref().and_then(|home| folder.strip_prefix(home).ok()) {
        Some(inside) if inside.as_os_str().is_empty() => "~".to_string(),
        Some(inside) => format!("~/{}", inside.display()),
        None => folder.display().to_string(),
    }
}

pub struct BoxPicker {
    pub popover: gtk4::Popover,
    pub(crate) list: gtk4::ListBox,
    pub(crate) note: gtk4::Label,
    /// Starts the project's box, when that isn't running.
    pub(crate) start_button: gtk4::Button,
    current: Target,
    rows: RefCell<Vec<Row>>,
    filled: Cell<bool>,
}

impl BoxPicker {
    /// A picker for the project in `folder`, whose tools run in `current`,
    /// which calls `choose` with another choice and `start` to start the
    /// box. It says it is looking until [`Self::fill`] is given the boxes.
    /// With `set_up`, it has a button that calls that.
    pub fn new(
        folder: &Path,
        current: &Target,
        choose: impl Fn(Target) + 'static,
        start: impl Fn() + 'static,
        set_up: Option<Box<dyn Fn()>>,
    ) -> Rc<Self> {
        let popover = gtk4::Popover::new();
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        content.set_margin_all(6);

        let heading = gtk4::Label::new(Some("Where this project\u{2019}s tools run"));
        heading.add_css_class("heading");
        heading.set_xalign(0.0);
        content.append(&heading);
        let place = gtk4::Label::new(Some(&short_path(folder)));
        place.add_css_class("dim-label");
        place.set_xalign(0.0);
        place.set_ellipsize(pango::EllipsizeMode::Middle);
        place.set_max_width_chars(44);
        place.set_tooltip_text(Some(&folder.display().to_string()));
        content.append(&place);

        let list = gtk4::ListBox::new();
        list.set_selection_mode(gtk4::SelectionMode::None);
        list.add_css_class("boxed-list");
        content.append(&list);

        let note = gtk4::Label::new(Some("Looking for boxes\u{2026}"));
        note.set_xalign(0.0);
        note.set_wrap(true);
        note.set_max_width_chars(44);
        content.append(&note);

        let start_button = gtk4::Button::with_label(&format!("Start \u{201c}{}\u{201d}", current.label()));
        start_button.set_visible(false);
        content.append(&start_button);
        if let Some(set_up) = set_up {
            let button = gtk4::Button::with_label("Set Up Boxes\u{2026}");
            let closing = popover.downgrade();
            button.connect_clicked(move |_| {
                if let Some(popover) = closing.upgrade() {
                    popover.popdown();
                }
                set_up();
            });
            content.append(&button);
        }
        popover.set_child(Some(&content));

        let picker = Rc::new(BoxPicker {
            popover,
            list,
            note,
            start_button,
            current: current.clone(),
            rows: RefCell::new(Vec::new()),
            filled: Cell::new(false),
        });
        picker.show(vec![Row {
            target: Target::Host,
            title: "This Computer".into(),
            detail: "The tools installed here".into(),
        }]);
        let weak = Rc::downgrade(&picker);
        picker.list.connect_row_activated(move |_, row| {
            let Some(picker) = weak.upgrade() else { return };
            let chosen = picker.rows.borrow().get(row.index() as usize).map(|r| r.target.clone());
            picker.popover.popdown();
            if let Some(target) = chosen.filter(|t| *t != picker.current) {
                choose(target);
            }
        });
        let closing = picker.popover.downgrade();
        picker.start_button.connect_clicked(move |_| {
            if let Some(popover) = closing.upgrade() {
                popover.popdown();
            }
            start();
        });
        picker
    }

    /// Show the boxes there are, or why there are none.
    pub fn fill(&self, listing: Listing) {
        self.filled.set(true);
        let mut rows = vec![self.rows.borrow()[0].clone()];
        let (boxes, mut note) = match listing {
            Listing::Boxes(boxes) if boxes.is_empty() => {
                (boxes, "There are no boxes yet. Distrobox makes them: distrobox create --name my-box".to_string())
            }
            Listing::Boxes(boxes) => (boxes, String::new()),
            Listing::NoPodman => (Vec::new(), "Boxes need Podman, which isn\u{2019}t installed on this computer.".to_string()),
            Listing::Failed(error) => (Vec::new(), format!("Podman could not list the boxes: {error}")),
        };
        for b in &boxes {
            let image = b.image.rsplit('/').next().unwrap_or(&b.image);
            rows.push(Row {
                target: Target::Box { name: b.name.clone(), id: b.id.clone() },
                title: b.name.clone(),
                detail: format!("{} \u{00b7} {}", image, if b.running { "running" } else { "not running" }),
            });
        }
        if let Target::Box { name, id } = &self.current {
            match boxes.iter().find(|b| b.id == *id) {
                Some(b) => self.start_button.set_visible(!b.running),
                None if note.is_empty() || boxes.is_empty() => {
                    let gone = if boxes.iter().any(|b| b.name == *name) {
                        format!("\u{201c}{name}\u{201d} isn\u{2019}t the box this project was using: choose it to use it.")
                    } else {
                        format!("This project uses \u{201c}{name}\u{201d}, which isn\u{2019}t there.")
                    };
                    note = [gone, note].join("\n\n").trim_end().to_string();
                }
                None => {}
            }
        }
        self.show(rows);
        self.note.set_text(&note);
        self.note.set_visible(!note.is_empty());
    }

    fn show(&self, rows: Vec<Row>) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        for row in &rows {
            let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            line.set_margin_all(6);
            let check = gtk4::Image::from_icon_name("object-select-symbolic");
            check.set_opacity(if row.target == self.current { 1.0 } else { 0.0 });
            line.append(&check);
            let words = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            let title = gtk4::Label::new(Some(&row.title));
            title.set_xalign(0.0);
            words.append(&title);
            let detail = gtk4::Label::new(Some(&row.detail));
            detail.set_xalign(0.0);
            detail.add_css_class("dim-label");
            detail.add_css_class("caption");
            words.append(&detail);
            line.append(&words);
            self.list.append(&line);
        }
        self.rows.replace(rows);
    }

    /// Each row's title and detail, for tests.
    #[cfg(test)]
    pub(crate) fn shown(&self) -> Vec<(String, String)> {
        self.rows.borrow().iter().map(|r| (r.title.clone(), r.detail.clone())).collect()
    }

    #[cfg(test)]
    pub(crate) fn is_filled(&self) -> bool {
        self.filled.get()
    }

    /// Choose row `n`, for tests.
    #[cfg(test)]
    pub(crate) fn choose_for_test(&self, n: i32) {
        self.list.emit_by_name::<()>("row-activated", &[&self.list.row_at_index(n).unwrap()]);
    }
}
