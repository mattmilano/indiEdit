use crate::config::Settings;
use crate::ui::MainWindow;
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::{gio, glib};

/// The Ctrl keys GtkSourceView's Vim emulation uses: increment and decrement
/// (A, X), scrolling (D, U, E, Y, F, B), block selection (V), window
/// commands (W), redo (R), the jump list (O, I), and Ctrl+[ for Escape.
pub const VIM_KEYS: &[&str] = &[
    "<Control>a", "<Control>x", "<Control>d", "<Control>u", "<Control>e", "<Control>y",
    "<Control>f", "<Control>b", "<Control>v", "<Control>w", "<Control>r", "<Control>o",
    "<Control>i", "<Control>bracketleft",
];

glib::wrapper! {
    pub struct IndiEditApp(ObjectSubclass<imp::IndiEditApp>)
        @extends gtk4::Application, gio::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

/// The application's icon, as its icon theme knows it.
pub const ICON_NAME: &str = "com.indomitusgroup.indiedit";

/// The open-source work indiEdit is built on, for About ▸ Credits (each a
/// name and, in angle brackets, where it is). The libraries built into it
/// are listed, with their licenses, under About ▸ License.
const CREDITS: &[(&str, &[&str])] = &[
    (
        "Built with",
        &[
            "GTK <https://www.gtk.org/>",
            "GtkSourceView <https://gitlab.gnome.org/GNOME/gtksourceview>",
            "VTE <https://gitlab.gnome.org/GNOME/vte>",
            "GLib <https://gitlab.gnome.org/GNOME/glib>",
            "Pango <https://gitlab.gnome.org/GNOME/pango>",
            "Cairo <https://www.cairographics.org/>",
            "gtk-rs <https://gtk-rs.org/>",
            "Rust <https://www.rust-lang.org/>",
            "and the libraries listed under License",
        ],
    ),
    (
        "Spell checking",
        &[
            "Spellbook <https://github.com/helix-editor/spellbook>",
            "Hunspell dictionaries, by their authors <https://hunspell.github.io/>",
        ],
    ),
    (
        "Icons",
        &["Adwaita icon theme, by the GNOME Project, CC BY-SA 3.0 <https://gitlab.gnome.org/GNOME/adwaita-icon-theme>"],
    ),
];

/// The Rust libraries built into indiEdit, with their licenses: written by
/// build-aux/third-party-notices.py.
const THIRD_PARTY_NOTICES: &str = include_str!("../data/THIRD-PARTY-NOTICES.txt");

/// What About ▸ License shows: indiEdit's license, then the notices of the
/// libraries built into it.
pub fn license_text() -> String {
    format!(
        "indiEdit\n© 2026 Indomitus Group, LLC\n\n\
         This program is free software: you can redistribute it and/or modify it under the terms of the GNU General \
         Public License as published by the Free Software Foundation, either version 3 of the License, or (at your \
         option) any later version.\n\n\
         This program is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the \
         implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License \
         for more details: https://www.gnu.org/licenses/gpl-3.0.html\n\n\n{THIRD_PARTY_NOTICES}"
    )
}

/// indiEdit's version, with the Git commit it was built from when known:
/// "0.7.2 (0e4cd3e)".
pub fn version() -> String {
    match option_env!("INDIEDIT_COMMIT").filter(|c| !c.is_empty()) {
        Some(commit) => format!("{} ({})", env!("CARGO_PKG_VERSION"), commit),
        None => env!("CARGO_PKG_VERSION").to_string(),
    }
}

/// The shortcut `action` (a detailed action name) has now, as the keyboard
/// shows it ("Ctrl+Shift+P"), if it has one.
pub fn shortcut_label(action: &str) -> Option<String> {
    let app = gio::Application::default()?.downcast::<gtk4::Application>().ok()?;
    let accel = app.accels_for_action(action).into_iter().next()?;
    let (key, mods) = gtk4::accelerator_parse(&accel)?;
    Some(gtk4::accelerator_get_label(key, mods).to_string())
}

/// `text`, followed by `action`'s shortcut in brackets when it has one.
pub fn with_shortcut(text: &str, action: &str) -> String {
    match shortcut_label(action) {
        Some(shortcut) => format!("{} ({})", text, shortcut),
        None => text.to_string(),
    }
}

/// Give `widget` the tooltip `text`, with `action`'s shortcut as it is
/// whenever the tooltip shows.
pub fn shortcut_tooltip(widget: &impl IsA<gtk4::Widget>, text: &str, action: &str) {
    let (text, action) = (text.to_string(), action.to_string());
    widget.set_has_tooltip(true);
    widget.connect_query_tooltip(move |_, _, _, _, tooltip| {
        tooltip.set_text(Some(&with_shortcut(&text, &action)));
        true
    });
}

/// The resources compiled into the program (its icons), once.
pub fn register_resources() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        gio::resources_register_include!("indiedit.gresource").expect("the compiled-in resources");
    });
}

impl IndiEditApp {
    pub fn new(app_id: &str) -> Self {
        register_resources();
        // Each test's application is registered as one of its own: on a
        // session bus, two with the same id in one process export the same
        // object path, and the second fails.
        #[cfg(test)]
        let app_id = &{
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
            format!("{app_id}.t{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
        };
        glib::Object::builder()
            .property("application-id", app_id)
            .property("flags", gio::ApplicationFlags::HANDLES_OPEN)
            // Where its icons are, whatever its id (tests use others).
            .property("resource-base-path", "/com/indomitusgroup/indiedit")
            .build()
    }

    /// Whether Quit is closing every window just now.
    pub(crate) fn is_quitting(&self) -> bool {
        self.imp().quitting.get()
    }

    fn setup_actions(&self) {
        // Quit by closing every window rather than calling `quit()`, which
        // would exit at once. Each editor window offers to save its unsaved
        // documents and can veto; the app exits when the last window closes.
        let action_quit = gio::ActionEntry::builder("quit")
            .activate(|app: &Self, _, _| {
                app.imp().quitting.set(true);
                for window in app.windows() {
                    window.close();
                }
                app.imp().quitting.set(false);
            })
            .build();

        let action_about = gio::ActionEntry::builder("about")
            .activate(|app: &Self, _, _| {
                app.show_about_dialog();
            })
            .build();

        let action_new_window = gio::ActionEntry::builder("new-window")
            .activate(|app: &Self, _, _| {
                app.create_window();
            })
            .build();

        let action_preferences = gio::ActionEntry::builder("preferences")
            .activate(|app: &Self, _, _| {
                app.show_preferences();
            })
            .build();

        self.add_action_entries([action_quit, action_about, action_new_window, action_preferences]);
    }

    /// Give every action its shortcuts: indiEdit's own, those scripts and
    /// plugins ask for, and the user's changes (Preferences ▸ Shortcuts).
    /// While vi mode is on, Vim keeps its Ctrl keys (see [`Self::set_vim_keys`]).
    pub fn apply_shortcuts(&self) {
        use crate::config::shortcuts::{same_keys, Shortcuts};
        let all = Shortcuts::load().all();
        let vim = self.imp().vim_keys.get();
        let mut applied = std::collections::BTreeSet::new();
        for (action, accels) in &all {
            let kept: Vec<&str> = accels
                .iter()
                .map(String::as_str)
                .filter(|a| !(vim && VIM_KEYS.iter().any(|k| same_keys(k, a))))
                .collect();
            self.set_accels_for_action(action, &kept);
            applied.insert(action.clone());
        }
        // Shortcuts given before and not now (a script's, say) are taken away.
        for gone in self.imp().shortcut_actions.replace(applied.clone()).difference(&applied) {
            self.set_accels_for_action(gone, &[]);
        }
        for window in self.windows() {
            if let Some(window) = window.downcast_ref::<MainWindow>() {
                window.shortcuts_changed();
            }
        }
    }

    /// Give Vim's Ctrl keys priority while vi mode is on. Application
    /// shortcuts are handled before the text view sees a key, so without this
    /// Ctrl+D would duplicate a line instead of scrolling, Ctrl+V paste
    /// instead of starting a block selection, and so on. The commands stay
    /// in the menus; turning vi mode off restores their shortcuts.
    pub fn set_vim_keys(&self, vim: bool) {
        self.imp().vim_keys.set(vim);
        self.apply_shortcuts();
    }

    fn create_window(&self) -> MainWindow {
        let settings = Settings::load();
        let window = MainWindow::new(self, &settings);
        window.present();
        self.start_update_check(&window, &settings);
        window
    }

    /// The day's check for a newer version, once per run, a few seconds after
    /// the first window opens (so as not to slow starting), unless it's off in
    /// Preferences or was made less than a day ago. Tests make their checks
    /// themselves.
    fn start_update_check(&self, window: &MainWindow, settings: &Settings) {
        if cfg!(test) || self.imp().update_check_started.replace(true) || !settings.check_for_updates {
            return;
        }
        if !crate::updates::State::load().check_due(crate::updates::now()) {
            return;
        }
        let window = window.downgrade();
        glib::timeout_add_seconds_local_once(5, move || {
            if let Some(window) = window.upgrade() {
                window.check_for_updates(false);
            }
        });
    }

    fn show_about_dialog(&self) {
        let dialog = gtk4::AboutDialog::builder()
            .program_name("indiEdit")
            .logo_icon_name(ICON_NAME)
            .version(version())
            .license_type(gtk4::License::Custom)
            .license(license_text())
            .wrap_license(true)
            .website("https://github.com/mattmilano/indiEdit")
            .website_label("GitHub Repository")
            .authors(vec!["Indomitus Group <https://indomitusgroup.com/indiedit>"])
            .copyright("© 2026 Indomitus Group, LLC")
            .comments("A high-performance text editor for Linux")
            .modal(true)
            .build();
        for (section, people) in CREDITS {
            dialog.add_credit_section(section, people);
        }

        if let Some(window) = self.active_window() {
            dialog.set_transient_for(Some(&window));
        }

        dialog.present();
    }

    fn show_preferences(&self) {
        if let Some(window) = self.active_window() {
            if let Some(main_window) = window.downcast_ref::<MainWindow>() {
                main_window.show_preferences();
            }
        }
    }

    pub fn settings(&self) -> Settings {
        self.imp().settings.borrow().clone()
    }
}

#[cfg(test)]
mod notices_tests {
    /// About ▸ License names every library indiEdit depends on directly: a
    /// new one means build-aux/third-party-notices.py is to be run again.
    #[test]
    fn the_notices_name_every_dependency() {
        let manifest: toml::Table = include_str!("../Cargo.toml").parse().unwrap();
        let text = super::license_text();
        assert!(text.contains("GNU General Public License"));
        let missing: Vec<&String> = manifest["dependencies"]
            .as_table()
            .unwrap()
            .keys()
            .filter(|name| !text.contains(&format!("\n  {name} ")))
            .collect();
        assert!(missing.is_empty(), "run build-aux/third-party-notices.py: {missing:?} not in the notices");
    }

    /// The credits' sections, each with someone in it.
    #[test]
    fn the_credits_have_their_sections() {
        assert!(super::CREDITS.iter().any(|(section, _)| *section == "Built with"));
        assert!(super::CREDITS.iter().flat_map(|(_, people)| people.iter()).all(|p| !p.is_empty()));
    }
}

#[cfg(test)]
mod tests {
    /// indiEdit's own shortcuts.
    fn registered_accels() -> Vec<String> {
        crate::config::shortcuts::DEFAULTS.iter().flat_map(|(_, accels)| accels.iter().map(|a| a.to_string())).collect()
    }

    /// The commands the keyboard-shortcuts help window lists.
    fn documented_actions() -> Vec<String> {
        let ui = include_str!("ui/shortcuts.ui");
        let re = regex::Regex::new(r#"<property name="action-name">([^<]*)</property>"#).unwrap();
        re.captures_iter(ui).map(|c| c[1].to_string()).collect()
    }

    #[test]
    fn shortcuts_window_lists_commands_with_shortcuts() {
        let documented = documented_actions();
        assert!(documented.len() > 50, "{} commands in shortcuts.ui", documented.len());
        assert!(!include_str!("ui/shortcuts.ui").contains(r#"name="accelerator""#), "shortcuts.ui names keys, not commands");
        // Each shows the command's shortcut as it is now: by default, one.
        for action in &documented {
            assert!(
                crate::config::shortcuts::DEFAULTS.iter().any(|(name, _)| name == action),
                "shortcuts.ui lists `{}`, which has no shortcut",
                action
            );
        }
    }

    #[test]
    fn the_version_names_the_commit() {
        let version = super::version();
        assert!(version.starts_with(env!("CARGO_PKG_VERSION")), "{version}");
        let head = std::process::Command::new("git").args(["rev-parse", "--short=7", "HEAD"]).output().unwrap();
        let head = String::from_utf8_lossy(&head.stdout).trim().to_string();
        assert!(version.ends_with(&format!("({})", head)), "{version} is not of commit {head}");
    }

    /// The Flatpak is built without the network, from the crates that
    /// build-aux/flatpak-cargo-sources.py listed.
    #[test]
    fn the_flatpak_has_the_crates_of_cargo_lock() {
        let lock: toml::Value = toml::from_str(include_str!("../Cargo.lock")).unwrap();
        let locked = lock["package"].as_array().unwrap().iter().filter_map(|package| {
            let text = |key: &str| package.get(key).and_then(|value| value.as_str());
            let (name, version, sum) = (text("name")?, text("version")?, text("checksum")?);
            Some((format!("https://static.crates.io/crates/{name}/{name}-{version}.crate"), sum.to_string()))
        });
        let sources: Vec<serde_json::Value> = serde_json::from_str(include_str!("../flatpak/cargo-sources.json")).unwrap();
        let listed = sources.iter().filter_map(|source| Some((source["url"].as_str()?.to_string(), source["sha256"].as_str()?.to_string())));
        let (locked, listed): (std::collections::BTreeSet<_>, std::collections::BTreeSet<_>) = (locked.collect(), listed.collect());
        assert!(locked.len() > 100);
        assert!(locked == listed, "run build-aux/flatpak-cargo-sources.py: {:?}", locked.symmetric_difference(&listed).next());
    }

    #[test]
    fn no_accelerator_is_bound_twice() {
        let registered = registered_accels();
        let mut seen = std::collections::HashMap::new();
        for accel in &registered {
            *seen.entry(accel.clone()).or_insert(0) += 1;
        }
        let dupes: Vec<_> = seen.iter().filter(|(_, &n)| n > 1).map(|(a, _)| a).collect();
        assert!(dupes.is_empty(), "accelerators bound more than once: {:?}", dupes);
    }
}

mod imp {
    use super::*;
    use glib::subclass::prelude::*;
    use gtk4::subclass::prelude::*;
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct IndiEditApp {
        pub settings: RefCell<Settings>,
        /// Whether Vim has its Ctrl keys (vi mode is on).
        pub vim_keys: std::cell::Cell<bool>,
        /// The actions given shortcuts last.
        pub shortcut_actions: RefCell<std::collections::BTreeSet<String>>,
        /// Set once the day's check for a newer version has been considered.
        pub update_check_started: std::cell::Cell<bool>,
        /// Set while Quit closes the windows one by one.
        pub quitting: std::cell::Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for IndiEditApp {
        const NAME: &'static str = "IndiEditApp";
        type Type = super::IndiEditApp;
        type ParentType = gtk4::Application;
    }

    impl ObjectImpl for IndiEditApp {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.setup_actions();
            obj.apply_shortcuts();
        }
    }

    impl ApplicationImpl for IndiEditApp {
        fn activate(&self) {
            self.parent_activate();
            let app = self.obj();

            if let Some(window) = app.active_window() {
                window.present();
            } else {
                app.create_window();
            }
        }

        fn open(&self, files: &[gio::File], _hint: &str) {
            let app = self.obj();
            let window = if let Some(window) = app.active_window() {
                window.downcast::<MainWindow>().ok()
            } else {
                Some(app.create_window())
            };

            if let Some(window) = window {
                for file in files {
                    match file.path() {
                        Some(path) => window.open_file(&path),
                        // sftp://, smb://... reached through GVfs.
                        None => window.open_location(&file.uri()),
                    }
                }
                // To the front, with the file: opened from a file manager
                // (or `indiedit file`) while indiEdit runs, it is wanted now.
                window.present();
            }
        }

        fn shutdown(&self) {
            // Language servers would notice their input closing and exit,
            // but asking is tidier, and stops their helper processes too.
            crate::lsp::manager().stop_all();
            self.parent_shutdown();
        }

        fn startup(&self) {
            self.parent_startup();
            // Every window's icon (in a taskbar, say).
            gtk4::Window::set_default_icon_name(super::ICON_NAME);
            let settings = Settings::load();
            crate::lsp::manager().set_enabled(settings.language_servers);
            self.obj().set_vim_keys(settings.vim_mode);
            *self.settings.borrow_mut() = settings;
        }
    }

    impl GtkApplicationImpl for IndiEditApp {}
}
