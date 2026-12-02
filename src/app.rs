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
        glib::Object::builder()
            .property("application-id", app_id)
            .property("flags", gio::ApplicationFlags::HANDLES_OPEN)
            // Where its icons are, whatever its id (tests use others).
            .property("resource-base-path", "/com/indomitusgroup/indiedit")
            .build()
    }

    fn setup_actions(&self) {
        // Quit by closing every window rather than calling `quit()`, which
        // would exit at once. Each editor window offers to save its unsaved
        // documents and can veto; the app exits when the last window closes.
        let action_quit = gio::ActionEntry::builder("quit")
            .activate(|app: &Self, _, _| {
                for window in app.windows() {
                    window.close();
                }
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

    fn setup_accels(&self) {
        self.set_accels_for_action("app.quit", &["<Control>q"]);
        self.set_accels_for_action("app.new-window", &["<Control><Shift>n"]);
        self.set_accels_for_action("app.preferences", &["<Control>comma"]);
        self.set_accels_for_action("win.new-file", &["<Control>n"]);
        self.set_accels_for_action("win.open-file", &["<Control>o"]);
        self.set_accels_for_action("win.save-file", &["<Control>s"]);
        self.set_accels_for_action("win.save-file-as", &["<Control><Shift>s"]);
        self.set_accels_for_action("win.print", &["<Control>p"]);
        self.set_accels_for_action("win.close-tab", &["<Control>w"]);
        self.set_accels_for_action("win.find", &["<Control>f"]);
        self.set_accels_for_action("win.find-replace", &["<Control>h"]);
        self.set_accels_for_action("win.find-in-files", &["<Control><Shift>f"]);
        self.set_accels_for_action("win.replace-in-files", &["<Control><Shift>h"]);
        self.set_accels_for_action("win.show-completions", &["<Control>space"]);
        self.set_accels_for_action("win.signature-help", &["<Control><Shift>space"]);
        self.set_accels_for_action("win.quick-fix", &["<Control>period"]);
        self.set_accels_for_action("win.show-problems", &["<Control><Shift>m"]);
        self.set_accels_for_action("win.spell-check", &["<Shift>F7"]);
        self.set_accels_for_action("win.insert-snippet", &["<Control><Shift>j"]);
        self.set_accels_for_action("win.go-to-file", &["<Control>e"]);
        self.set_accels_for_action("win.open-location", &["<Control>l"]);
        self.set_accels_for_action("win.add-cursor-above", &["<Shift><Alt>Up"]);
        self.set_accels_for_action("win.add-cursor-below", &["<Shift><Alt>Down"]);
        self.set_accels_for_action("win.add-next-occurrence", &["<Alt>j"]);
        self.set_accels_for_action("win.select-all-occurrences", &["<Shift><Alt>j"]);
        self.set_accels_for_action("win.split-selection-into-lines", &["<Shift><Alt>i"]);
        self.set_accels_for_action("win.record-macro", &["<Control><Alt>r"]);
        self.set_accels_for_action("win.play-macro", &["<Control><Alt>k"]);
        self.set_accels_for_action("win.command-palette", &["<Control><Shift>p"]);
        self.set_accels_for_action("win.workspace-symbols", &["<Control>t"]);
        self.set_accels_for_action("win.go-to-definition", &["F12"]);
        self.set_accels_for_action("win.find-references", &["<Shift>F12"]);
        self.set_accels_for_action("win.go-back", &["<Alt>Left"]);
        self.set_accels_for_action("win.rename-symbol", &["<Control><Shift>r"]);
        self.set_accels_for_action("win.format-document", &["<Control><Shift>i"]);
        self.set_accels_for_action("win.goto-line", &["<Control>g"]);
        self.set_accels_for_action("win.toggle-sidebar", &["F9"]);
        self.set_accels_for_action("win.toggle-terminal", &["F4"]);
        self.set_accels_for_action("win.split-horizontal", &["<Control><Alt>Right"]);
        self.set_accels_for_action("win.split-vertical", &["<Control><Alt>Down"]);
        self.set_accels_for_action("win.unsplit", &["<Control><Alt>u"]);
        self.set_accels_for_action("win.focus-other-pane", &["<Control><Alt>o"]);
        self.set_accels_for_action("win.move-to-other-pane", &["<Control><Alt>m"]);
        self.set_accels_for_action("win.next-tab", &["<Control>Page_Down"]);
        self.set_accels_for_action("win.prev-tab", &["<Control>Page_Up"]);
        self.set_accels_for_action("win.undo", &["<Control>z"]);
        self.set_accels_for_action("win.redo", &["<Control><Shift>z"]);
        self.set_accels_for_action("win.cut", &["<Control>x"]);
        self.set_accels_for_action("win.copy", &["<Control>c"]);
        self.set_accels_for_action("win.paste", &["<Control>v"]);
        self.set_accels_for_action("win.select-all", &["<Control>a"]);
        self.set_accels_for_action("win.duplicate-line", &["<Control>d"]);
        self.set_accels_for_action("win.delete-line", &["<Control><Shift>k"]);
        self.set_accels_for_action("win.move-line-up", &["<Alt>Up"]);
        self.set_accels_for_action("win.move-line-down", &["<Alt>Down"]);
        self.set_accels_for_action("win.toggle-comment", &["<Control>slash"]);
        // Not Tab: as an application shortcut it took Tab away from every
        // text field in the window, and indented whole lines instead of
        // typing a tab at the cursor. GtkSourceView handles Tab itself.
        self.set_accels_for_action("win.indent", &["<Control>bracketright"]);
        self.set_accels_for_action("win.unindent", &["<Control>bracketleft"]);
        self.set_accels_for_action("win.zoom-in", &["<Control>plus", "<Control>equal"]);
        self.set_accels_for_action("win.zoom-out", &["<Control>minus"]);
        self.set_accels_for_action("win.zoom-reset", &["<Control>0"]);

        // Text transformations. Case changes get Control+Shift; the option
        // dialogs and less frequent cleanups get Control+Alt.
        self.set_accels_for_action("win.text-uppercase", &["<Control><Shift>u"]);
        self.set_accels_for_action("win.text-lowercase", &["<Control><Shift>l"]);
        self.set_accels_for_action("win.text-title-case", &["<Control><Shift>t"]);
        self.set_accels_for_action("win.text-sort-dialog", &["<Control><Alt>s"]);
        self.set_accels_for_action("win.text-process-lines", &["<Control><Alt>p"]);
        self.set_accels_for_action("win.text-columns", &["<Control><Alt>c"]);
        self.set_accels_for_action("win.text-factory", &["<Control><Alt>t"]);
        self.set_accels_for_action("win.text-trim-trailing", &["<Control><Alt>w"]);
        self.set_accels_for_action("win.text-hard-wrap", &["<Control><Alt>q"]);

        // Navigation and folding.
        self.set_accels_for_action("win.goto-symbol", &["<Control><Shift>o"]);
        self.set_accels_for_action("win.fold-current", &["<Control><Shift>bracketleft"]);
        self.set_accels_for_action("win.unfold-all", &["<Control><Shift>bracketright"]);

        // Search and compare.
        self.set_accels_for_action("win.find-differences", &["<Control><Shift>d"]);

        // Build and run, as in VS Code.
        self.set_accels_for_action("win.build", &["<Control><Shift>b"]);
        self.set_accels_for_action("win.run", &["F5"]);
        self.set_accels_for_action("win.debug-start", &["F6"]);
        self.set_accels_for_action("win.debug-stop", &["<Shift>F6"]);
        self.set_accels_for_action("win.debug-step-over", &["F10"]);
        self.set_accels_for_action("win.debug-step-in", &["F11"]);
        self.set_accels_for_action("win.debug-step-out", &["<Shift>F11"]);
        self.set_accels_for_action("win.toggle-breakpoint", &["<Control>F9"]);
        self.set_accels_for_action("win.stop", &["<Shift>F5"]);
        self.set_accels_for_action("win.next-error", &["F8"]);
        self.set_accels_for_action("win.previous-error", &["<Shift>F8"]);

        // Bookmarks, on the F2 keys as in Visual Studio and Notepad++.
        self.set_accels_for_action("win.toggle-bookmark", &["<Control>F2"]);
        self.set_accels_for_action("win.next-bookmark", &["F2"]);
        self.set_accels_for_action("win.previous-bookmark", &["<Shift>F2"]);

        // Preview joins the F4/F9 panel-toggle family.
        self.set_accels_for_action("win.toggle-preview", &["F7"]);

        // Markup (web authoring).
        self.set_accels_for_action("win.markup-bold", &["<Control>b"]);
        self.set_accels_for_action("win.markup-italic", &["<Control>i"]);
        self.set_accels_for_action("win.markup-close-tag", &["<Control><Shift>period"]);
        self.set_accels_for_action("win.markup-entities", &["<Control><Shift>e"]);
    }

    /// Give Vim's Ctrl keys priority while vi mode is on. Application
    /// shortcuts are handled before the text view sees a key, so without this
    /// Ctrl+D would duplicate a line instead of scrolling, Ctrl+V paste
    /// instead of starting a block selection, and so on. The commands stay
    /// in the menus; turning vi mode off restores their shortcuts.
    pub fn set_vim_keys(&self, vim: bool) {
        // Restoring is simply registering everything again.
        self.setup_accels();
        if !vim {
            return;
        }
        let taken: Vec<_> = VIM_KEYS.iter().filter_map(|k| gtk4::accelerator_parse(*k)).collect();
        for action in self.list_action_descriptions() {
            let accels = self.accels_for_action(&action);
            let kept: Vec<&str> = accels
                .iter()
                .map(|a| a.as_str())
                .filter(|a| gtk4::accelerator_parse(*a).map_or(true, |k| !taken.contains(&k)))
                .collect();
            if kept.len() != accels.len() {
                self.set_accels_for_action(&action, &kept);
            }
        }
    }

    fn create_window(&self) -> MainWindow {
        let settings = Settings::load();
        let window = MainWindow::new(self, &settings);
        window.present();
        window
    }

    fn show_about_dialog(&self) {
        let dialog = gtk4::AboutDialog::builder()
            .program_name("indiEdit")
            .logo_icon_name(ICON_NAME)
            .version(env!("CARGO_PKG_VERSION"))
            .license_type(gtk4::License::Gpl30)
            .website("https://github.com/mattmilano/indiEdit")
            .website_label("GitHub Repository")
            .authors(vec!["Matt Milano"])
            .copyright("© 2026 Indomitus Group, LLC")
            .comments("A high-performance text editor for Linux")
            .modal(true)
            .build();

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
mod tests {
    /// Accelerators registered via `set_accels_for_action`, parsed out of this
    /// source file. Each call sits on one line: the first string literal is the
    /// action name and the rest are its accelerators.
    fn registered_accels() -> Vec<String> {
        let source = include_str!("app.rs");
        let literal = regex::Regex::new(r#""([^"]*)""#).unwrap();
        let mut accels = Vec::new();
        for line in source.lines() {
            if !line.contains("set_accels_for_action(") {
                continue;
            }
            for cap in literal.captures_iter(line).skip(1) {
                accels.push(cap[1].to_string());
            }
        }
        accels
    }

    /// Accelerators advertised by the keyboard-shortcuts help window.
    fn documented_accels() -> Vec<String> {
        let ui = include_str!("ui/shortcuts.ui");
        let re = regex::Regex::new(
            r#"<property name="accelerator">([^<]*(?:&[a-z]+;[^<]*)*)</property>"#,
        )
        .unwrap();
        re.captures_iter(ui)
            .map(|c| {
                c[1].replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&amp;", "&")
            })
            .collect()
    }

    #[test]
    fn shortcuts_window_matches_registered_accelerators() {
        let registered = registered_accels();
        assert!(!registered.is_empty(), "no accelerators parsed from app.rs");

        let documented = documented_accels();
        assert!(!documented.is_empty(), "no accelerators parsed from shortcuts.ui");

        // Every shortcut shown in the help window must actually be bound,
        // otherwise the window advertises keys that do nothing.
        for accel in &documented {
            assert!(
                registered.contains(accel),
                "shortcuts.ui documents `{}` but no action registers it",
                accel
            );
        }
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
            obj.setup_accels();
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
