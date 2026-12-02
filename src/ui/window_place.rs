//! The window's place on the screen, kept from one run to the next.
//!
//! GTK 4 has no say in where a window goes (Wayland gives applications none),
//! but on X11 (Cinnamon's, among others) X does. Its functions are found in
//! the X library GTK has loaded already, so indiEdit needs nothing more to
//! build or run, and where there is no X (Wayland), this does nothing.

use glib::object::ObjectType;
use gtk4::glib;
use gtk4::prelude::*;
use std::ffi::{c_int, c_uint, c_ulong, c_void, CStr};
use std::sync::OnceLock;

type XWindow = c_ulong;

/// The X (and GDK X11) functions used, as GTK's process has them.
struct Xlib {
    query_tree: unsafe extern "C" fn(*mut c_void, XWindow, *mut XWindow, *mut XWindow, *mut *mut XWindow, *mut c_uint) -> c_int,
    get_geometry: unsafe extern "C" fn(
        *mut c_void,
        XWindow,
        *mut XWindow,
        *mut c_int,
        *mut c_int,
        *mut c_uint,
        *mut c_uint,
        *mut c_uint,
        *mut c_uint,
    ) -> c_int,
    move_window: unsafe extern "C" fn(*mut c_void, XWindow, c_int, c_int) -> c_int,
    translate_coordinates: unsafe extern "C" fn(
        *mut c_void,
        XWindow,
        XWindow,
        c_int,
        c_int,
        *mut c_int,
        *mut c_int,
        *mut XWindow,
    ) -> c_int,
    intern_atom: unsafe extern "C" fn(*mut c_void, *const std::ffi::c_char, c_int) -> c_ulong,
    get_window_property: unsafe extern "C" fn(
        *mut c_void,
        XWindow,
        c_ulong,
        std::ffi::c_long,
        std::ffi::c_long,
        c_int,
        c_ulong,
        *mut c_ulong,
        *mut c_int,
        *mut c_ulong,
        *mut c_ulong,
        *mut *mut u8,
    ) -> c_int,
    free: unsafe extern "C" fn(*mut c_void) -> c_int,
    flush: unsafe extern "C" fn(*mut c_void) -> c_int,
    /// `gdk_x11_display_get_xdisplay`.
    xdisplay: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    /// `gdk_x11_surface_get_xid`.
    xid: unsafe extern "C" fn(*mut c_void) -> XWindow,
}

fn symbol(name: &CStr) -> Option<*mut c_void> {
    // SAFETY: looking a name up in what is loaded already.
    let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    (!found.is_null()).then_some(found)
}

fn xlib() -> Option<&'static Xlib> {
    static XLIB: OnceLock<Option<Xlib>> = OnceLock::new();
    XLIB.get_or_init(|| {
        // SAFETY: each symbol is the C function of that name, whose signature
        // is the one it is given here (from Xlib.h and gdkx11).
        unsafe {
            Some(Xlib {
                query_tree: std::mem::transmute(symbol(c"XQueryTree")?),
                get_geometry: std::mem::transmute(symbol(c"XGetGeometry")?),
                move_window: std::mem::transmute(symbol(c"XMoveWindow")?),
                translate_coordinates: std::mem::transmute(symbol(c"XTranslateCoordinates")?),
                intern_atom: std::mem::transmute(symbol(c"XInternAtom")?),
                get_window_property: std::mem::transmute(symbol(c"XGetWindowProperty")?),
                free: std::mem::transmute(symbol(c"XFree")?),
                flush: std::mem::transmute(symbol(c"XFlush")?),
                xdisplay: std::mem::transmute(symbol(c"gdk_x11_display_get_xdisplay")?),
                xid: std::mem::transmute(symbol(c"gdk_x11_surface_get_xid")?),
            })
        }
    })
    .as_ref()
}

/// The X display and window `window` is, when it shows on X11.
fn x_window(window: &gtk4::Window) -> Option<(&'static Xlib, *mut c_void, XWindow)> {
    let display = WidgetExt::display(window);
    if display.type_().name() != "GdkX11Display" {
        return None;
    }
    let surface = window.surface()?;
    let xlib = xlib()?;
    // SAFETY: an X11 display and one of its surfaces, as these take.
    let (xdisplay, xid) = unsafe {
        ((xlib.xdisplay)(display.as_ptr() as *mut c_void), (xlib.xid)(surface.as_ptr() as *mut c_void))
    };
    (!xdisplay.is_null() && xid != 0).then_some((xlib, xdisplay, xid))
}

/// `xid`'s root window and parent.
fn root_and_parent(xlib: &Xlib, xdisplay: *mut c_void, xid: XWindow) -> Option<(XWindow, XWindow)> {
    let (mut root, mut parent, mut children, mut count) = (0, 0, std::ptr::null_mut(), 0);
    // SAFETY: XQueryTree fills in the four; the list of children is X's to free.
    unsafe {
        if (xlib.query_tree)(xdisplay, xid, &mut root, &mut parent, &mut children, &mut count) == 0 {
            return None;
        }
        if !children.is_null() {
            (xlib.free)(children as *mut c_void);
        }
    }
    Some((root, parent))
}

/// `xid`'s place and size in its parent.
fn geometry(xlib: &Xlib, xdisplay: *mut c_void, xid: XWindow) -> Option<(i32, i32, u32, u32)> {
    let (mut root, mut x, mut y, mut width, mut height, mut border, mut depth) = (0, 0, 0, 0, 0, 0, 0);
    // SAFETY: XGetGeometry fills in the seven.
    let ok = unsafe {
        (xlib.get_geometry)(xdisplay, xid, &mut root, &mut x, &mut y, &mut width, &mut height, &mut border, &mut depth)
    };
    (ok != 0).then_some((x, y, width, height))
}

/// The window manager's frame around `xid`, as it says (left, right, top,
/// bottom): what shows of it, without any border it keeps invisible for
/// resizing. None when there is no frame (as with a header bar).
fn frame_extents(xlib: &Xlib, xdisplay: *mut c_void, xid: XWindow) -> (i32, i32, i32, i32) {
    extents(xlib, xdisplay, xid, c"_NET_FRAME_EXTENTS")
}

/// The shadow GTK draws around `xid` itself, with a header bar (left, right,
/// top, bottom): part of the window, but not of what shows as the window.
/// Its size depends on the window's state (tiled windows have another).
fn shadow_extents(xlib: &Xlib, xdisplay: *mut c_void, xid: XWindow) -> (i32, i32, i32, i32) {
    extents(xlib, xdisplay, xid, c"_GTK_FRAME_EXTENTS")
}

/// Four sizes `xid` has under `property`, or none.
fn extents(xlib: &Xlib, xdisplay: *mut c_void, xid: XWindow, property: &CStr) -> (i32, i32, i32, i32) {
    const XA_CARDINAL: c_ulong = 6;
    // SAFETY: XGetWindowProperty fills in the six; the data is X's to free,
    // and four format-32 items are four longs.
    unsafe {
        let atom = (xlib.intern_atom)(xdisplay, property.as_ptr(), 1);
        if atom == 0 {
            return (0, 0, 0, 0);
        }
        let (mut kind, mut format, mut count, mut after, mut data) = (0, 0, 0, 0, std::ptr::null_mut());
        let status = (xlib.get_window_property)(
            xdisplay, xid, atom, 0, 4, 0, XA_CARDINAL, &mut kind, &mut format, &mut count, &mut after, &mut data,
        );
        let mut extents = (0, 0, 0, 0);
        if status == 0 && !data.is_null() {
            if format == 32 && count == 4 {
                let longs = std::slice::from_raw_parts(data as *const std::ffi::c_long, 4);
                extents = (longs[0] as i32, longs[1] as i32, longs[2] as i32, longs[3] as i32);
            }
            (xlib.free)(data as *mut c_void);
        }
        extents
    }
}

/// Where `window` is on the screen: the top left corner of the frame the
/// window manager shows around it (or of the window inside its shadow, with
/// a header bar), as [`move_to`] takes it.
pub fn position(window: &gtk4::Window) -> Option<(i32, i32)> {
    let (xlib, xdisplay, xid) = x_window(window)?;
    let (root, _) = root_and_parent(xlib, xdisplay, xid)?;
    let (mut x, mut y, mut child) = (0, 0, 0);
    // SAFETY: XTranslateCoordinates fills in the three.
    let ok = unsafe { (xlib.translate_coordinates)(xdisplay, xid, root, 0, 0, &mut x, &mut y, &mut child) };
    if ok == 0 {
        return None;
    }
    let (left, _, top, _) = frame_extents(xlib, xdisplay, xid);
    let (shadow_left, _, shadow_top, _) = shadow_extents(xlib, xdisplay, xid);
    Some((x - left + shadow_left, y - top + shadow_top))
}

/// Whether a window `width` by `height` at (`x`, `y`) shows enough of itself
/// on a screen `screen_width` by `screen_height` to be found and moved.
pub fn on_screen(x: i32, y: i32, width: i32, height: i32, screen_width: i32, screen_height: i32) -> bool {
    const ENOUGH: i32 = 64;
    x + width >= ENOUGH && x <= screen_width - ENOUGH && y >= -ENOUGH / 2 && y <= screen_height - ENOUGH
        && height > 0
}

/// Put `window` back at (`x`, `y`), as [`position`] gave it, if that is still
/// on the screen (a monitor may have gone since). As the window manager
/// reads it, that is where the window's frame goes.
pub fn move_to(window: &gtk4::Window, x: i32, y: i32) {
    let Some((xlib, xdisplay, xid)) = x_window(window) else { return };
    let Some((root, _)) = root_and_parent(xlib, xdisplay, xid) else { return };
    let Some((_, _, screen_width, screen_height)) = geometry(xlib, xdisplay, root) else { return };
    let (width, height) = window.default_size();
    if !on_screen(x, y, width.max(1), height.max(1), screen_width as i32, screen_height as i32) {
        return;
    }
    // Its shadow goes outside that place.
    let (shadow_left, _, shadow_top, _) = shadow_extents(xlib, xdisplay, xid);
    // SAFETY: a window of this display.
    unsafe {
        (xlib.move_window)(xdisplay, xid, x - shadow_left, y - shadow_top);
        (xlib.flush)(xdisplay);
    }
}

#[cfg(test)]
mod tests {
    use super::on_screen;

    #[test]
    fn a_place_off_the_screen_is_not_used() {
        assert!(on_screen(300, 150, 800, 500, 1920, 1080));
        assert!(on_screen(-200, 0, 800, 500, 1920, 1080), "partly off the left");
        assert!(on_screen(1800, 1000, 800, 500, 1920, 1080), "its corner on the screen");
        assert!(!on_screen(2500, 100, 800, 500, 1920, 1080), "a monitor on the right that has gone");
        assert!(!on_screen(-900, 100, 800, 500, 1920, 1080), "wholly off the left");
        assert!(!on_screen(100, 1100, 800, 500, 1920, 1080), "below the screen");
        assert!(!on_screen(100, -400, 800, 500, 1920, 1080), "its title bar above the screen");
    }
}
