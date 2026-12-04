//! The text's right-click menu (also on the Menu key and Shift+F10), in
//! place of GTK's own. Its commands show the shortcuts indiEdit gives them,
//! changed in Preferences ▸ Shortcuts or not, as the menu bar's do; GTK's
//! menu showed GTK's own keys (Ctrl+Z for Undo...) whatever they had been
//! changed to. A misspelled word's spellings come first, and the code
//! commands (Go to Definition...) last.

use gtk4::gio;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

/// A command of the menu: its action here, its label, the text view's own
/// action it runs, and the indiEdit command whose shortcut is the same thing
/// (or, for one of GTK's own, the key GTK gives it).
struct Command {
    name: &'static str,
    label: &'static str,
    runs: &'static str,
    shortcut: Shortcut,
}

enum Shortcut {
    Of(&'static str),
    Gtk(&'static str),
    None,
}

const COMMANDS: &[&[Command]] = &[
    &[
        Command { name: "undo", label: "Undo", runs: "text.undo", shortcut: Shortcut::Of("win.undo") },
        Command { name: "redo", label: "Redo", runs: "text.redo", shortcut: Shortcut::Of("win.redo") },
    ],
    &[
        Command { name: "cut", label: "Cut", runs: "clipboard.cut", shortcut: Shortcut::Of("win.cut") },
        Command { name: "copy", label: "Copy", runs: "clipboard.copy", shortcut: Shortcut::Of("win.copy") },
        Command { name: "paste", label: "Paste", runs: "clipboard.paste", shortcut: Shortcut::Of("win.paste") },
        Command { name: "delete", label: "Delete", runs: "selection.delete", shortcut: Shortcut::None },
    ],
    &[
        Command {
            name: "select-all",
            label: "Select All",
            runs: "selection.select-all",
            shortcut: Shortcut::Of("win.select-all"),
        },
        Command {
            name: "insert-emoji",
            label: "Insert Emoji",
            runs: "misc.insert-emoji",
            shortcut: Shortcut::Gtk("<Control>semicolon"),
        },
    ],
];

pub struct TextMenu {
    view: sourceview5::View,
    group: gio::SimpleActionGroup,
    popover: RefCell<Option<gtk4::PopoverMenu>>,
}

impl TextMenu {
    pub fn new(view: &sourceview5::View) -> Rc<Self> {
        let group = gio::SimpleActionGroup::new();
        for command in COMMANDS.iter().flat_map(|section| section.iter()) {
            let action = gio::SimpleAction::new(command.name, None);
            let weak = view.downgrade();
            let runs = command.runs;
            action.connect_activate(move |_, _| {
                if let Some(view) = weak.upgrade() {
                    let _ = view.activate_action(runs, None);
                }
            });
            group.add_action(&action);
        }
        view.insert_action_group("textmenu", Some(&group));
        Rc::new(TextMenu { view: view.clone(), group, popover: RefCell::new(None) })
    }

    /// The shortcut `command` has now, as GTK writes them, if any.
    fn shortcut_of(&self, command: &Command) -> Option<String> {
        let app = self.view.root().and_downcast::<gtk4::Window>().and_then(|w| w.application());
        match command.shortcut {
            Shortcut::Of(action) => app?.accels_for_action(action).first().map(|a| a.to_string()),
            // GTK's own key, unless an indiEdit command has taken it.
            Shortcut::Gtk(accel) => match app {
                Some(app) if !app.actions_for_accel(accel).is_empty() => None,
                _ => Some(accel.to_string()),
            },
            Shortcut::None => None,
        }
    }

    /// The menu: `first` (the spellings), the editing commands, then `last`
    /// (the code commands). Each command is available as it can be now.
    pub fn menu(&self, first: &[gio::Menu], last: Option<&gio::MenuModel>) -> gio::Menu {
        let buffer = self.view.buffer();
        let selected = buffer.has_selection();
        let editable = self.view.is_editable();
        for command in COMMANDS.iter().flat_map(|section| section.iter()) {
            let able = match command.name {
                "undo" => editable && buffer.can_undo(),
                "redo" => editable && buffer.can_redo(),
                "cut" | "delete" => editable && selected,
                "copy" => selected,
                "paste" | "insert-emoji" => editable,
                _ => true,
            };
            if let Some(action) = self.group.lookup_action(command.name).and_downcast::<gio::SimpleAction>() {
                action.set_enabled(able);
            }
        }

        let menu = gio::Menu::new();
        for section in first {
            menu.append_section(None, section);
        }
        for commands in COMMANDS {
            let section = gio::Menu::new();
            for command in commands.iter() {
                let item = gio::MenuItem::new(Some(command.label), Some(&format!("textmenu.{}", command.name)));
                if let Some(accel) = self.shortcut_of(command) {
                    item.set_attribute_value("accel", Some(&accel.to_variant()));
                }
                section.append_item(&item);
            }
            menu.append_section(None, &section);
        }
        if let Some(last) = last {
            menu.append_section(None, last);
        }
        menu
    }

    /// Open `menu` pointing at (`x`, `y`) in the view.
    pub fn open(&self, menu: &gio::Menu, x: f64, y: f64) {
        let popover = self
            .popover
            .borrow_mut()
            .get_or_insert_with(|| {
                let popover = gtk4::PopoverMenu::from_model(None::<&gio::MenuModel>);
                popover.set_has_arrow(false);
                popover.set_position(gtk4::PositionType::Bottom);
                popover.set_halign(gtk4::Align::Start);
                popover.set_parent(&self.view);
                popover
            })
            .clone();
        popover.set_menu_model(Some(menu));
        popover.set_pointing_to(Some(&gtk4::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.popup();
    }

    /// The menu last opened, for tests.
    #[cfg(test)]
    pub fn last_menu(&self) -> Option<gio::MenuModel> {
        self.popover.borrow().as_ref().and_then(|p| p.menu_model())
    }

    /// The menu's actions, for tests.
    #[cfg(test)]
    pub fn actions(&self) -> gio::SimpleActionGroup {
        self.group.clone()
    }

    /// Close the menu, for tests.
    #[cfg(test)]
    pub fn close(&self) {
        if let Some(popover) = self.popover.borrow().as_ref() {
            popover.popdown();
        }
    }

    /// Remove the menu from the view, which is going away.
    pub fn detach(&self) {
        if let Some(popover) = self.popover.take() {
            popover.unparent();
        }
    }
}

/// The labels and shortcuts of `menu`'s items, section by section, for
/// tests.
#[cfg(test)]
pub fn items(menu: &gio::MenuModel) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    for i in 0..menu.n_items() {
        if let Some(section) = menu.item_link(i, "section") {
            out.extend(items(&section));
            continue;
        }
        let label = menu.item_attribute_value(i, "label", None).and_then(|v| v.get::<String>()).unwrap_or_default();
        let accel = menu.item_attribute_value(i, "accel", None).and_then(|v| v.get::<String>());
        out.push((label, accel));
    }
    out
}
