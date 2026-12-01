//! Signature hints: while a call is typed, the function's parameters shown
//! above it, with the one being typed in bold.
//!
//! They appear when a character the server names (such as "(" or ",") is
//! typed, or when asked for, follow the cursor while showing, and go when
//! the cursor leaves the call, on Escape, or when the text loses focus.

use super::actions::{self, SignatureTrigger};
use crate::editor::EditorView;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// How long after typing or moving the cursor to ask again.
const UPDATE_DELAY: Duration = Duration::from_millis(60);

pub struct SignatureHints {
    editor: glib::WeakRef<EditorView>,
    view: sourceview5::View,
    popover: gtk4::Popover,
    label: gtk4::Label,
    /// Counts requests, so a late answer to an old one is ignored.
    generation: Cell<u64>,
    timer: RefCell<Option<glib::SourceId>>,
    /// Asking was what moved the cursor (as when typing), so the cursor's
    /// move needs no second request.
    pending: Cell<Option<SignatureTrigger>>,
}

impl SignatureHints {
    pub fn new(editor: &EditorView, view: &sourceview5::View) -> Rc<Self> {
        let label = gtk4::Label::new(None);
        label.set_xalign(0.0);
        label.set_wrap(true);
        label.set_wrap_mode(pango::WrapMode::WordChar);
        label.set_max_width_chars(90);
        label.set_margin_start(8);
        label.set_margin_end(8);
        label.set_margin_top(4);
        label.set_margin_bottom(4);
        let popover = gtk4::Popover::new();
        popover.set_child(Some(&label));
        // A hint, not a menu: it must not take the keyboard from the text.
        popover.set_autohide(false);
        popover.set_has_arrow(false);
        popover.set_can_focus(false);
        popover.set_can_target(false);
        popover.set_position(gtk4::PositionType::Top);
        popover.add_css_class("signature-hint");
        popover.set_parent(view);

        let hints = Rc::new(SignatureHints {
            editor: editor.downgrade(),
            view: view.clone(),
            popover,
            label,
            generation: Cell::new(0),
            timer: RefCell::new(None),
            pending: Cell::new(None),
        });

        let buffer = view.buffer();
        let weak = Rc::downgrade(&hints);
        buffer.connect_insert_text(move |_, _, text| {
            let Some(hints) = weak.upgrade() else { return };
            let mut chars = text.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                // Pasted or inserted text, not typing.
                return;
            };
            hints.typed(c);
        });
        let weak = Rc::downgrade(&hints);
        buffer.connect_delete_range(move |_, _, _| {
            if let Some(hints) = weak.upgrade() {
                if hints.is_showing() {
                    hints.schedule(SignatureTrigger::Changed);
                }
            }
        });
        let weak = Rc::downgrade(&hints);
        buffer.connect_notify_local(Some("cursor-position"), move |_, _| {
            if let Some(hints) = weak.upgrade() {
                if hints.is_showing() && hints.pending.get().is_none() {
                    hints.schedule(SignatureTrigger::Changed);
                }
            }
        });

        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(&hints);
        keys.connect_key_pressed(move |_, key, _, _| {
            if let Some(hints) = weak.upgrade() {
                if key == gtk4::gdk::Key::Escape && hints.is_showing() {
                    hints.hide();
                }
            }
            // Escape still does whatever else it does (leaving Vim's insert
            // mode, closing completion).
            glib::Propagation::Proceed
        });
        view.add_controller(keys);

        let focus = gtk4::EventControllerFocus::new();
        let weak = Rc::downgrade(&hints);
        focus.connect_leave(move |_| {
            if let Some(hints) = weak.upgrade() {
                hints.hide();
            }
        });
        view.add_controller(focus);
        let weak = Rc::downgrade(&hints);
        view.connect_unmap(move |_| {
            if let Some(hints) = weak.upgrade() {
                hints.hide();
            }
        });
        hints
    }

    /// `c` was typed.
    fn typed(self: &Rc<Self>, c: char) {
        let Some(editor) = self.editor.upgrade() else { return };
        let Some(caps) = super::manager().capabilities(&editor) else { return };
        if !caps.signature_help {
            return;
        }
        let is = |list: &[String]| list.iter().any(|t| t.starts_with(c));
        if is(&caps.signature_triggers) || (self.is_showing() && is(&caps.signature_retriggers)) {
            self.schedule(SignatureTrigger::Character(c));
        } else if self.is_showing() {
            self.schedule(SignatureTrigger::Changed);
        }
    }

    /// Ask the server again shortly (once typing has gone into the text).
    pub fn schedule(self: &Rc<Self>, trigger: SignatureTrigger) {
        // A trigger character outranks a plain change.
        let trigger = match (self.pending.get(), trigger) {
            (Some(SignatureTrigger::Character(c)), SignatureTrigger::Changed) => SignatureTrigger::Character(c),
            (_, trigger) => trigger,
        };
        self.pending.set(Some(trigger));
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(UPDATE_DELAY, move || {
            if let Some(hints) = weak.upgrade() {
                hints.timer.replace(None);
                if let Some(trigger) = hints.pending.take() {
                    hints.request(trigger);
                }
            }
        });
        self.timer.replace(Some(timer));
    }

    /// Ask the server now, and show or hide the hints by its answer.
    pub fn request(self: &Rc<Self>, trigger: SignatureTrigger) {
        let Some(editor) = self.editor.upgrade() else { return };
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let showing = self.is_showing();
        let hints = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = actions::signature_help(&editor, trigger, showing).await;
            let Some(hints) = hints.upgrade() else { return };
            if hints.generation.get() != generation {
                return;
            }
            match result {
                Ok(Some(help)) => hints.show(&help.markup()),
                _ => hints.hide(),
            }
        });
    }

    fn show(&self, markup: &str) {
        self.label.set_markup(markup);
        let buffer = self.view.buffer();
        let cursor = buffer.iter_at_mark(&buffer.get_insert());
        let location = self.view.iter_location(&cursor);
        let (x, y) =
            self.view.buffer_to_window_coords(gtk4::TextWindowType::Widget, location.x(), location.y());
        self.popover.set_pointing_to(Some(&gtk4::gdk::Rectangle::new(x, y, 1, location.height().max(1))));
        if self.popover.is_visible() {
            self.popover.present();
        } else if self.view.is_mapped() {
            self.popover.popup();
        }
    }

    pub fn hide(&self) {
        // Answers still on their way are no longer wanted.
        self.generation.set(self.generation.get() + 1);
        self.pending.set(None);
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        if self.popover.is_visible() {
            self.popover.popdown();
        }
    }

    pub fn is_showing(&self) -> bool {
        self.popover.is_visible()
    }

    /// The hint's text, if showing (for tests).
    pub fn text(&self) -> Option<String> {
        self.is_showing().then(|| self.label.text().to_string())
    }

    /// The hint as Pango markup (for tests).
    #[cfg(test)]
    pub fn markup(&self) -> String {
        self.label.label().to_string()
    }

    /// Remove the popover from the view, which is going away.
    pub fn detach(&self) {
        self.hide();
        self.popover.unparent();
    }
}
