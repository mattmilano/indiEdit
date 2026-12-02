//! The text view, with extra carets: GtkSourceView's view, drawing the
//! carets (and their selections) that multiple cursors add beside its own.

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use sourceview5::subclass::prelude::*;
use std::cell::{Cell, RefCell};

/// A caret besides the view's own: where it is, and where its selection
/// starts (the same place when nothing is selected).
#[derive(Debug)]
pub struct Caret {
    pub insert: gtk4::TextMark,
    pub anchor: gtk4::TextMark,
    /// The x position Up and Down keep to, once they have moved it.
    pub x: Cell<Option<i32>>,
}

glib::wrapper! {
    pub struct CaretView(ObjectSubclass<imp::CaretView>)
        @extends sourceview5::View, gtk4::TextView, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget, gtk4::Scrollable;
}

impl Default for CaretView {
    fn default() -> Self {
        Self::new()
    }
}

impl CaretView {
    pub fn new() -> Self {
        glib::Object::builder().property("buffer", sourceview5::Buffer::new(None)).build()
    }

    pub fn carets(&self) -> std::cell::Ref<'_, Vec<Caret>> {
        self.imp().carets.borrow()
    }

    pub fn carets_mut(&self) -> std::cell::RefMut<'_, Vec<Caret>> {
        self.imp().carets.borrow_mut()
    }

    /// The x position Up and Down keep to for the view's own caret.
    pub fn primary_x(&self) -> &Cell<Option<i32>> {
        &self.imp().primary_x
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct CaretView {
        pub carets: RefCell<Vec<Caret>>,
        pub primary_x: Cell<Option<i32>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CaretView {
        const NAME: &'static str = "IndiEditCaretView";
        type Type = super::CaretView;
        type ParentType = sourceview5::View;
    }

    impl ObjectImpl for CaretView {}
    impl WidgetImpl for CaretView {}
    impl ViewImpl for CaretView {}

    impl TextViewImpl for CaretView {
        fn snapshot_layer(&self, layer: gtk4::TextViewLayer, snapshot: gtk4::Snapshot) {
            self.parent_snapshot_layer(layer, snapshot.clone());
            if layer != gtk4::TextViewLayer::AboveText {
                return;
            }
            crate::editor::spell_view::draw_underlines(self.obj().upcast_ref(), &snapshot);
            let carets = self.carets.borrow();
            if carets.is_empty() {
                return;
            }
            let view = self.obj();
            let buffer = view.buffer();
            let text = view.color();
            let selected = gtk4::gdk::RGBA::new(0.35, 0.55, 0.95, 0.35);
            for caret in carets.iter() {
                let insert = buffer.iter_at_mark(&caret.insert);
                let anchor = buffer.iter_at_mark(&caret.anchor);
                let (start, end) = if insert.offset() <= anchor.offset() { (insert, anchor) } else { (anchor, insert) };
                if start != end {
                    // A band per line of the selection.
                    let mut line = start;
                    loop {
                        let mut line_end = line;
                        if !line_end.ends_line() {
                            line_end.forward_to_line_end();
                        }
                        let stop = if line_end.offset() < end.offset() { line_end } else { end };
                        let from = view.iter_location(&line);
                        let to = view.iter_location(&stop);
                        let (y, height) = view.line_yrange(&line);
                        // A little past the end of a line the selection runs on from.
                        let extra = if stop != end { 6 } else { 0 };
                        let width = (to.x() - from.x() + extra).max(1);
                        snapshot.append_color(
                            &selected,
                            &gtk4::graphene::Rect::new(from.x() as f32, y as f32, width as f32, height as f32),
                        );
                        if !line.forward_line() || line.offset() >= end.offset() {
                            break;
                        }
                    }
                }
                let at = view.iter_location(&insert);
                snapshot.append_color(
                    &text,
                    &gtk4::graphene::Rect::new(at.x() as f32, at.y() as f32, 2.0, at.height().max(1) as f32),
                );
            }
        }
    }
}
