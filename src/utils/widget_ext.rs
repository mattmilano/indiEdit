use gtk4::prelude::*;

pub trait WidgetMarginExt {
    fn set_margin_all(&self, margin: i32);
}

impl<T: IsA<gtk4::Widget>> WidgetMarginExt for T {
    fn set_margin_all(&self, margin: i32) {
        self.set_margin_start(margin);
        self.set_margin_end(margin);
        self.set_margin_top(margin);
        self.set_margin_bottom(margin);
    }
}
