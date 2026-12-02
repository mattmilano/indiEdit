//! Preferences ▸ Shortcuts: every command, with its shortcut, to give it
//! another (by pressing it), take it away, or give it back.

use crate::app::IndiEditApp;
use crate::config::shortcuts::Shortcuts;
use crate::ui::MainWindow;
use crate::utils::WidgetMarginExt;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

/// One command: its menu path ("Edit ▸ Duplicate Line") and detailed action.
struct Command {
    label: String,
    action: String,
}

/// Its row's parts.
struct Row {
    shortcut: gtk4::Label,
    reset: gtk4::Button,
}

pub struct ShortcutsPage {
    widget: gtk4::Box,
    app: glib::WeakRef<IndiEditApp>,
    commands: Vec<Command>,
    rows: RefCell<Vec<Row>>,
    list: gtk4::ListBox,
    search: gtk4::SearchEntry,
    /// The window asking for a new shortcut, while it is open.
    capture: RefCell<Option<Capture>>,
}

/// The window asking for a command's new shortcut.
struct Capture {
    window: gtk4::Window,
    index: usize,
    message: gtk4::Label,
    detail: gtk4::Label,
    reassign: gtk4::Button,
    /// The shortcut another command has, waiting for Reassign.
    clash: RefCell<Option<String>>,
}

/// What a key pressed while recording means.
#[derive(Debug, PartialEq)]
pub(crate) enum Pressed {
    /// Only a modifier, so far: wait for the rest.
    Waiting,
    Cancel,
    /// Take the shortcut away.
    Clear,
    Shortcut(String),
    /// Not usable as a shortcut, and why.
    Refused(&'static str),
}

/// What `key` pressed with `mods` (as an event gives them) asks for.
pub(crate) fn read_key(key: gdk::Key, mods: gdk::ModifierType, modifier_only: bool) -> Pressed {
    if modifier_only {
        return Pressed::Waiting;
    }
    let mods = mods & gtk4::accelerator_get_default_mod_mask();
    if mods.is_empty() && key == gdk::Key::Escape {
        return Pressed::Cancel;
    }
    if mods.is_empty() && key == gdk::Key::BackSpace {
        return Pressed::Clear;
    }
    let key = key.to_lower();
    use glib::translate::IntoGlib;
    let function_key = (gdk::Key::F1.into_glib()..=gdk::Key::F35.into_glib()).contains(&key.into_glib());
    let commanding = mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK);
    if !commanding && !function_key {
        return Pressed::Refused("Use Ctrl, Alt or Super with it (or a function key), so typing still works.");
    }
    if !gtk4::accelerator_valid(key, mods) {
        return Pressed::Refused("That key cannot be a shortcut.");
    }
    Pressed::Shortcut(gtk4::accelerator_name(key, mods).to_string())
}

/// How `accels` look on the keyboard ("Ctrl+S"), each.
fn shown(accels: &[String]) -> String {
    accels
        .iter()
        .filter_map(|a| gtk4::accelerator_parse(a))
        .map(|(key, mods)| gtk4::accelerator_get_label(key, mods).to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

impl ShortcutsPage {
    pub fn new(window: &MainWindow) -> Rc<Self> {
        let commands: Vec<Command> = window
            .shortcut_commands()
            .into_iter()
            .map(|(label, action)| Command { label, action })
            .collect();
        let widget = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        widget.set_margin_all(12);

        let intro = gtk4::Label::new(Some(
            "Click a command, then press its new shortcut. Backspace takes its shortcut away; Escape leaves it as it was.",
        ));
        intro.set_wrap(true);
        intro.set_xalign(0.0);
        intro.add_css_class("dim-label");
        widget.append(&intro);

        let search = gtk4::SearchEntry::new();
        search.set_placeholder_text(Some("Find a command or shortcut"));
        widget.append(&search);

        let list = gtk4::ListBox::new();
        list.set_selection_mode(gtk4::SelectionMode::None);
        list.add_css_class("rich-list");
        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        scrolled.set_vexpand(true);
        scrolled.set_child(Some(&list));
        widget.append(&scrolled);

        let reset_all = gtk4::Button::with_label("Reset All Shortcuts");
        reset_all.set_halign(gtk4::Align::Start);
        widget.append(&reset_all);

        let page = Rc::new(ShortcutsPage {
            widget,
            app: window.application().and_downcast::<IndiEditApp>().map(|a| a.downgrade()).unwrap_or_default(),
            commands,
            rows: RefCell::new(Vec::new()),
            list,
            search,
            capture: RefCell::new(None),
        });

        for (index, command) in page.commands.iter().enumerate() {
            let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            let name = gtk4::Label::new(Some(&command.label));
            name.set_xalign(0.0);
            name.set_hexpand(true);
            name.set_ellipsize(pango::EllipsizeMode::Middle);
            name.set_tooltip_text(Some(&command.label));
            let shortcut = gtk4::Label::new(None);
            shortcut.add_css_class("dim-label");
            let reset = gtk4::Button::from_icon_name("edit-undo-symbolic");
            reset.add_css_class("flat");
            reset.set_tooltip_text(Some("Give it back its usual shortcut"));
            let weak = Rc::downgrade(&page);
            reset.connect_clicked(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.change(|s| s.reset(&page.commands[index].action));
                }
            });
            line.append(&name);
            line.append(&shortcut);
            line.append(&reset);
            let row = gtk4::ListBoxRow::new();
            row.set_child(Some(&line));
            page.list.append(&row);
            page.rows.borrow_mut().push(Row { shortcut, reset });
        }
        page.refresh();

        let weak = Rc::downgrade(&page);
        page.list.set_filter_func(move |row| {
            let Some(page) = weak.upgrade() else { return true };
            let query = page.search.text().trim().to_lowercase();
            let index = row.index() as usize;
            query.is_empty()
                || page.commands[index].label.to_lowercase().contains(&query)
                || page.rows.borrow()[index].shortcut.text().to_lowercase().contains(&query)
        });
        let list = page.list.clone();
        page.search.connect_changed(move |_| list.invalidate_filter());
        let weak = Rc::downgrade(&page);
        page.list.connect_row_activated(move |_, row| {
            if let Some(page) = weak.upgrade() {
                page.record(row.index() as usize);
            }
        });
        let weak = Rc::downgrade(&page);
        reset_all.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.change(Shortcuts::reset_all);
            }
        });
        page
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.widget
    }

    /// Show each command's shortcuts as they are now.
    fn refresh(&self) {
        let shortcuts = Shortcuts::load();
        for (command, row) in self.commands.iter().zip(self.rows.borrow().iter()) {
            row.shortcut.set_text(&shown(&shortcuts.for_action(&command.action)));
            row.reset.set_visible(shortcuts.is_changed(&command.action));
        }
        self.list.invalidate_filter();
    }

    /// Change the user's shortcuts with `edit`, keep them, and put them to use.
    fn change(&self, edit: impl FnOnce(&mut Shortcuts)) {
        let mut shortcuts = Shortcuts::load();
        edit(&mut shortcuts);
        if let Err(e) = shortcuts.save() {
            log::error!("Could not save the shortcuts: {}", e);
        }
        if let Some(app) = self.app.upgrade() {
            app.apply_shortcuts();
        }
        self.refresh();
    }

    fn label_of(&self, action: &str) -> String {
        self.commands
            .iter()
            .find(|c| c.action == action)
            .map(|c| c.label.clone())
            .unwrap_or_else(|| action.to_string())
    }

    /// Ask for a new shortcut for command `index`.
    fn record(self: &Rc<Self>, index: usize) {
        let window = gtk4::Window::builder().title("Set Shortcut").modal(true).resizable(false).build();
        window.set_transient_for(self.widget.root().and_downcast::<gtk4::Window>().as_ref());
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        content.set_margin_all(18);
        let message = gtk4::Label::new(None);
        message.set_wrap(true);
        message.set_max_width_chars(48);
        message.set_markup(&format!(
            "Press the new shortcut for <b>{}</b>",
            glib::markup_escape_text(&self.commands[index].label)
        ));
        let detail = gtk4::Label::new(Some("Backspace takes its shortcut away; Escape leaves it as it was."));
        detail.set_wrap(true);
        detail.set_max_width_chars(48);
        detail.add_css_class("dim-label");
        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        buttons.set_halign(gtk4::Align::End);
        let cancel = gtk4::Button::with_label("Cancel");
        let reassign = gtk4::Button::with_label("Reassign");
        reassign.add_css_class("destructive-action");
        reassign.set_visible(false);
        buttons.append(&cancel);
        buttons.append(&reassign);
        content.append(&message);
        content.append(&detail);
        content.append(&buttons);
        window.set_child(Some(&content));

        let closing = window.clone();
        cancel.connect_clicked(move |_| closing.close());
        let weak = Rc::downgrade(self);
        reassign.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.reassign();
            }
        });
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |controller, key, _, mods| {
            let modifier_only = controller.current_event().and_then(|e| e.downcast::<gdk::KeyEvent>().ok()).is_some_and(|e| e.is_modifier());
            if let Some(page) = weak.upgrade() {
                page.pressed(read_key(key, mods, modifier_only));
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        let weak = Rc::downgrade(self);
        window.connect_close_request(move |_| {
            if let Some(page) = weak.upgrade() {
                page.capture.replace(None);
            }
            glib::Propagation::Proceed
        });
        self.capture.replace(Some(Capture { window: window.clone(), index, message, detail, reassign, clash: RefCell::new(None) }));
        window.present();
    }

    /// A key pressed while asking for a shortcut.
    pub(crate) fn pressed(&self, pressed: Pressed) {
        let Some((index, window)) = self.capture.borrow().as_ref().map(|c| (c.index, c.window.clone())) else { return };
        let action = self.commands[index].action.clone();
        match pressed {
            Pressed::Waiting => {}
            Pressed::Cancel => window.close(),
            Pressed::Clear => {
                self.change(|s| s.set(&action, Vec::new()));
                window.close();
            }
            Pressed::Refused(why) => {
                if let Some(capture) = self.capture.borrow().as_ref() {
                    capture.detail.set_text(why);
                    capture.reassign.set_visible(false);
                    capture.clash.replace(None);
                }
            }
            Pressed::Shortcut(accel) => {
                let users = Shortcuts::load().users_of(&accel, &action);
                if users.is_empty() {
                    self.change(|s| s.set(&action, vec![accel]));
                    window.close();
                    return;
                }
                // Another command has it: say which, and offer to move it.
                let names: Vec<String> = users.iter().map(|u| self.label_of(u)).collect();
                if let Some(capture) = self.capture.borrow().as_ref() {
                    capture.message.set_markup(&format!(
                        "<b>{}</b> is the shortcut for {}",
                        glib::markup_escape_text(&shown(std::slice::from_ref(&accel))),
                        glib::markup_escape_text(&names.join(", "))
                    ));
                    capture.detail.set_text(&format!(
                        "Reassign gives it to {} instead. Or press another shortcut.",
                        self.commands[index].label
                    ));
                    capture.reassign.set_visible(true);
                    capture.clash.replace(Some(accel));
                }
            }
        }
    }

    /// Give the shortcut another command has to the one being set.
    fn reassign(&self) {
        let Some((index, window, accel)) = self
            .capture
            .borrow()
            .as_ref()
            .and_then(|c| c.clash.borrow().clone().map(|a| (c.index, c.window.clone(), a)))
        else {
            return;
        };
        let action = self.commands[index].action.clone();
        self.change(|s| {
            for user in s.users_of(&accel, &action) {
                s.take_from(&user, &accel);
            }
            s.set(&action, vec![accel.clone()]);
        });
        window.close();
    }

    /// Search for `query`, for tests.
    #[cfg(test)]
    pub(crate) fn set_query(&self, query: &str) {
        self.search.set_text(query);
    }

    /// The commands listed now, with their shortcuts as shown, for tests.
    #[cfg(test)]
    pub(crate) fn listed(&self) -> Vec<(String, String)> {
        let rows = self.rows.borrow();
        let mut listed = Vec::new();
        let mut index = 0;
        while let Some(row) = self.list.row_at_index(index) {
            if row.is_child_visible() {
                listed.push((self.commands[index as usize].label.clone(), rows[index as usize].shortcut.text().to_string()));
            }
            index += 1;
        }
        listed
    }

    /// Start setting the shortcut of the command labelled `label`, for tests.
    #[cfg(test)]
    pub(crate) fn start_recording(self: &Rc<Self>, label: &str) {
        let index = self.commands.iter().position(|c| c.label == label).expect("a command so labelled");
        self.record(index);
    }

    /// What the window asking for a shortcut says, and whether it offers to
    /// reassign one, for tests; `None` once it has closed.
    #[cfg(test)]
    pub(crate) fn capture_state(&self) -> Option<(String, bool)> {
        self.capture.borrow().as_ref().map(|c| (c.message.text().to_string(), c.reassign.is_visible()))
    }

    /// Press Reassign, for tests.
    #[cfg(test)]
    pub(crate) fn press_reassign(&self) {
        let button = self.capture.borrow().as_ref().map(|c| c.reassign.clone());
        if let Some(button) = button {
            button.emit_clicked();
        }
    }

    /// Whether the command labelled `label` offers its usual shortcut back,
    /// and press that, for tests.
    #[cfg(test)]
    pub(crate) fn reset_command(&self, label: &str) -> bool {
        let index = self.commands.iter().position(|c| c.label == label).expect("a command so labelled");
        let button = self.rows.borrow()[index].reset.clone();
        let offered = button.is_visible();
        button.emit_clicked();
        offered
    }
}
