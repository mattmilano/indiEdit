mod file;
mod widget_ext;

pub use widget_ext::WidgetMarginExt;

/// Remove `popover`, made for one showing, from the widget it belongs to
/// some time after it closes. Not as it closes: with the pointer just coming
/// over it then, GTK (4.14) took the pointer to be in it still, and crashed.
pub fn remove_once_closed(popover: &gtk4::Popover) {
    use gtk4::prelude::*;
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(1), move || {
            if popover.parent().is_some() {
                popover.unparent();
            }
        });
    });
}
