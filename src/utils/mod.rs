mod file;
mod widget_ext;

pub use widget_ext::WidgetMarginExt;

/// Remove `popover`, made for one showing, from the widget it belongs to
/// after it closes: not until GTK no longer takes the pointer to be in it. It
/// does so even after closing, when the pointer came over the popover just
/// then, until the pointer moves; and with the popover gone by then, it
/// crashed (4.14). A closed popover does no harm meanwhile.
pub fn remove_once_closed(popover: &gtk4::Popover) {
    use gtk4::prelude::*;
    fn hovered(widget: &gtk4::Widget) -> bool {
        let mut child = widget.first_child();
        while let Some(c) = child {
            if hovered(&c) {
                return true;
            }
            child = c.next_sibling();
        }
        widget.state_flags().contains(gtk4::StateFlags::PRELIGHT)
    }
    popover.connect_closed(|popover| {
        // Nor after what it belongs to is gone.
        if let Some(parent) = popover.parent() {
            let popover = popover.downgrade();
            parent.connect_destroy(move |_| {
                if let Some(popover) = popover.upgrade().filter(|p| p.parent().is_some()) {
                    popover.unparent();
                }
            });
        }
        let popover = popover.downgrade();
        glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
            let Some(popover) = popover.upgrade().filter(|p| p.parent().is_some()) else {
                return glib::ControlFlow::Break;
            };
            if hovered(popover.upcast_ref()) {
                return glib::ControlFlow::Continue;
            }
            popover.unparent();
            glib::ControlFlow::Break
        });
    });
}
