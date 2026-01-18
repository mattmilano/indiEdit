use crate::config::Settings;
use crate::ui::MainWindow;
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use std::cell::RefCell;

glib::wrapper! {
    pub struct IndiTextApp(ObjectSubclass<imp::IndiTextApp>)
        @extends gtk4::Application, gio::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl IndiTextApp {
    pub fn new(app_id: &str) -> Self {
        glib::Object::builder()
            .property("application-id", app_id)
            .property("flags", gio::ApplicationFlags::HANDLES_OPEN)
            .build()
    }

    fn setup_actions(&self) {
        let action_quit = gio::ActionEntry::builder("quit")
            .activate(|app: &Self, _, _| {
                if let Some(window) = app.active_window() {
                    window.close();
                }
                app.quit();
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
        self.set_accels_for_action("win.indent", &["Tab"]);
        self.set_accels_for_action("win.unindent", &["<Shift>Tab"]);
        self.set_accels_for_action("win.zoom-in", &["<Control>plus", "<Control>equal"]);
        self.set_accels_for_action("win.zoom-out", &["<Control>minus"]);
        self.set_accels_for_action("win.zoom-reset", &["<Control>0"]);
    }

    fn create_window(&self) -> MainWindow {
        let settings = Settings::load();
        let window = MainWindow::new(self, &settings);
        window.present();
        window
    }

    fn show_about_dialog(&self) {
        let dialog = gtk4::AboutDialog::builder()
            .program_name("indiText")
            .logo_icon_name("org.inditext.IndiText")
            .version(env!("CARGO_PKG_VERSION"))
            .license_type(gtk4::License::Gpl30)
            .website("https://github.com/mattmilano/indiText")
            .website_label("GitHub Repository")
            .authors(vec!["Matt Milano"])
            .copyright("© 2026 Matt Milano")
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

mod imp {
    use super::*;
    use glib::subclass::prelude::*;
    use gtk4::subclass::prelude::*;
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct IndiTextApp {
        pub settings: RefCell<Settings>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for IndiTextApp {
        const NAME: &'static str = "IndiTextApp";
        type Type = super::IndiTextApp;
        type ParentType = gtk4::Application;
    }

    impl ObjectImpl for IndiTextApp {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.setup_actions();
            obj.setup_accels();
        }
    }

    impl ApplicationImpl for IndiTextApp {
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
                    if let Some(path) = file.path() {
                        window.open_file(&path);
                    }
                }
            }
        }

        fn startup(&self) {
            self.parent_startup();
            *self.settings.borrow_mut() = Settings::load();
        }
    }

    impl GtkApplicationImpl for IndiTextApp {}
}
