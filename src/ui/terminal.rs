use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::glib;
use std::cell::RefCell;
use vte4::prelude::*;
use vte4::Terminal;

glib::wrapper! {
    pub struct TerminalPanel(ObjectSubclass<imp::TerminalPanel>)
        @extends gtk4::Box, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::Orientable;
}

impl TerminalPanel {
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn setup_ui(&self) {
        self.set_orientation(gtk4::Orientation::Vertical);
        self.add_css_class("terminal-panel");

        let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        header.add_css_class("toolbar");
        header.set_margin_start(4);
        header.set_margin_end(4);

        let label = gtk4::Label::new(Some("Terminal"));
        label.set_hexpand(true);
        label.set_halign(gtk4::Align::Start);
        header.append(&label);

        let new_tab_btn = gtk4::Button::from_icon_name("tab-new-symbolic");
        new_tab_btn.set_tooltip_text(Some("New Terminal"));
        new_tab_btn.add_css_class("flat");
        header.append(&new_tab_btn);

        let close_btn = gtk4::Button::from_icon_name("window-close-symbolic");
        close_btn.set_tooltip_text(Some("Close Terminal"));
        close_btn.add_css_class("flat");
        header.append(&close_btn);

        self.append(&header);

        let notebook = gtk4::Notebook::new();
        notebook.set_show_tabs(false);
        notebook.set_vexpand(true);

        self.append(&notebook);

        self.imp().notebook.replace(Some(notebook.clone()));
        self.add_terminal_tab();

        let panel = self.clone();
        new_tab_btn.connect_clicked(move |_| {
            panel.add_terminal_tab();
        });

        let panel = self.clone();
        close_btn.connect_clicked(move |_| {
            panel.set_visible(false);
        });
    }

    fn add_terminal_tab(&self) {
        if let Some(notebook) = self.imp().notebook.borrow().as_ref() {
            let terminal = Terminal::new();

            terminal.set_cursor_blink_mode(vte4::CursorBlinkMode::On);
            terminal.set_mouse_autohide(true);
            terminal.set_scroll_on_output(false);
            terminal.set_scroll_on_keystroke(true);
            terminal.set_scrollback_lines(10000);

            let font = pango::FontDescription::from_string("Monospace 11");
            terminal.set_font(Some(&font));

            let scrolled = gtk4::ScrolledWindow::new();
            scrolled.set_child(Some(&terminal));
            scrolled.set_vexpand(true);

            let label = gtk4::Label::new(Some("Terminal"));
            notebook.append_page(&scrolled, Some(&label));

            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());
            let argv = [shell.as_str()];

            terminal.spawn_async(
                vte4::PtyFlags::DEFAULT,
                None,
                &argv,
                &[],
                glib::SpawnFlags::DEFAULT,
                || {},
                -1,
                gtk4::gio::Cancellable::NONE,
                |_result| {},
            );

            self.imp().terminals.borrow_mut().push(terminal);

            let n_pages = notebook.n_pages();
            notebook.set_show_tabs(n_pages > 1);
            notebook.set_current_page(Some(n_pages - 1));
        }
    }

    pub fn run_command(&self, command: &str) {
        if let Some(terminal) = self.imp().terminals.borrow().last() {
            terminal.feed_child(format!("{}\n", command).as_bytes());
        }
    }

    pub fn get_working_directory(&self) -> Option<String> {
        self.imp().terminals.borrow().last()
            .and_then(|t| t.current_directory_uri())
            .map(|uri| uri.to_string())
    }
}

impl Default for TerminalPanel {
    fn default() -> Self {
        Self::new()
    }
}

mod imp {
    use super::*;
    use glib::subclass::prelude::*;
    use gtk4::subclass::prelude::*;

    #[derive(Default)]
    pub struct TerminalPanel {
        pub notebook: RefCell<Option<gtk4::Notebook>>,
        pub terminals: RefCell<Vec<Terminal>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TerminalPanel {
        const NAME: &'static str = "IndiTextTerminalPanel";
        type Type = super::TerminalPanel;
        type ParentType = gtk4::Box;
    }

    impl ObjectImpl for TerminalPanel {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup_ui();
        }
    }

    impl WidgetImpl for TerminalPanel {}
    impl BoxImpl for TerminalPanel {}
}
