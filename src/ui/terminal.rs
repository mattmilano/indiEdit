use crate::execution::{self, Job, Request, Target};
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
        self.imp().title.replace(Some(label.clone()));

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
        // The header names the tab in front: Terminal, Build, or Run.
        let panel = self.downgrade();
        notebook.connect_switch_page(move |_, page, _| {
            if let Some(panel) = panel.upgrade() {
                panel.show_title_of(page);
            }
        });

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
            let start = execution::in_terminal(&Target::Host, &Request::new([shell], std::path::Path::new("")));
            let argv = words(&start.argv);
            let argv: Vec<&str> = argv.iter().map(String::as_str).collect();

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

    fn show_title_of(&self, page: &gtk4::Widget) {
        let title = self
            .imp()
            .notebook
            .borrow()
            .as_ref()
            .and_then(|n| n.tab_label_text(page))
            .map(|t| t.to_string())
            .unwrap_or_else(|| "Terminal".to_string());
        if let Some(label) = self.imp().title.borrow().as_ref() {
            label.set_text(&title);
        }
    }

    /// Show `widget` as the panel's `title` tab, adding it the first time, and
    /// bring the panel and that tab forward.
    pub fn show_page(&self, widget: &impl IsA<gtk4::Widget>, title: &str) {
        let Some(notebook) = self.imp().notebook.borrow().clone() else { return };
        let page = match notebook.page_num(widget) {
            Some(n) => n,
            None => {
                let n = notebook.append_page(widget, Some(&gtk4::Label::new(Some(title))));
                notebook.set_show_tabs(notebook.n_pages() > 1);
                n
            }
        };
        notebook.set_current_page(Some(page));
        self.show_title_of(widget.upcast_ref());
        self.set_visible(true);
    }

    /// Whether `widget` is the tab in front, with the panel showing.
    pub fn is_showing(&self, widget: &impl IsA<gtk4::Widget>) -> bool {
        let Some(notebook) = self.imp().notebook.borrow().clone() else { return false };
        self.is_visible() && notebook.page_num(widget).is_some() && notebook.current_page() == notebook.page_num(widget)
    }

    /// Run `command` with the shell in `dir`, in the panel's Run tab, where
    /// it can be typed to. A program still running from last time is stopped
    /// first. When it ends, its exit status is shown below its output.
    pub fn run_program(&self, command: &str, dir: &std::path::Path) {
        self.stop_program();

        let terminal = Terminal::new();
        terminal.set_scrollback_lines(10000);
        terminal.set_font(Some(&pango::FontDescription::from_string("Monospace 11")));
        terminal.set_vexpand(true);
        // Show what is being run, as a shell prompt would.
        terminal.feed(format!("\x1b[1m$ {}\x1b[0m\r\n", visible(command)).as_bytes());

        let panel = self.downgrade();
        terminal.connect_child_exited(move |terminal, status| {
            let message = if libc::WIFEXITED(status) {
                match libc::WEXITSTATUS(status) {
                    0 => "Finished.".to_string(),
                    code => format!("Exited with code {}.", code),
                }
            } else {
                "Stopped.".to_string()
            };
            terminal.feed(format!("\r\n\x1b[1m[{}]\x1b[0m\r\n", message).as_bytes());
            if let Some(panel) = panel.upgrade() {
                panel.imp().run_job.take();
            }
        });

        // The command's file names are quoted for a POSIX shell, which a
        // user's own shell (fish, csh) may read differently. Build runs
        // with /bin/sh too.
        let start = execution::in_terminal(&Target::Host, &Request::new(["/bin/sh", "-c", command], dir));
        let argv = words(&start.argv);
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        let dir = dir.to_string_lossy().to_string();
        let panel = self.downgrade();
        terminal.spawn_async(
            vte4::PtyFlags::DEFAULT,
            Some(&dir),
            &argv,
            &[],
            glib::SpawnFlags::DEFAULT,
            || {},
            -1,
            gtk4::gio::Cancellable::NONE,
            move |result| match result {
                Ok(pid) => {
                    if let Some(panel) = panel.upgrade() {
                        panel.imp().run_job.replace(Some(start.started(pid.0)));
                    }
                }
                Err(e) => log::error!("Could not run the program: {}", e),
            },
        );

        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_child(Some(&terminal));
        scrolled.set_vexpand(true);
        let old = self.imp().run_page.replace(Some(scrolled.clone()));
        if let (Some(old), Some(notebook)) = (old, self.imp().notebook.borrow().as_ref()) {
            if let Some(n) = notebook.page_num(&old) {
                notebook.remove_page(Some(n));
            }
        }
        self.imp().run_terminal.replace(Some(terminal.clone()));
        self.show_page(&scrolled, "Run");
        terminal.grab_focus();
    }

    /// Stop the program started by [`Self::run_program`], if it is running.
    pub fn stop_program(&self) {
        if let Some(job) = self.imp().run_job.take() {
            job.stop();
        }
    }

    /// Whether a program started by [`Self::run_program`] is still running.
    pub fn program_running(&self) -> bool {
        self.imp().run_job.borrow().is_some()
    }

    /// The Run tab's terminal, for tests.
    #[cfg(test)]
    pub(crate) fn run_terminal(&self) -> Option<Terminal> {
        self.imp().run_terminal.borrow().clone()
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

/// The words of a command, as the terminal takes them.
fn words(argv: &[std::ffi::OsString]) -> Vec<String> {
    argv.iter().map(|word| word.to_string_lossy().to_string()).collect()
}

/// `command` as the Run tab shows it above the program's output: control
/// characters, as a file name may hold, are shown (`^[`) rather than obeyed
/// by the terminal, so they cannot hide or rewrite what is being run.
fn visible(command: &str) -> String {
    let mut out = String::with_capacity(command.len());
    for c in command.chars() {
        match c {
            '\n' => out.push_str("\r\n"),
            '\t' => out.push(c),
            '\u{7f}' => out.push_str("^?"),
            c if (c as u32) < 0x20 => {
                out.push('^');
                out.push(char::from(c as u8 + 0x40));
            }
            c if c.is_control() => out.push_str(&format!("<U+{:04X}>", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn controls_are_shown() {
        assert_eq!(super::visible("cat 'a\x1b[2Jb'\nls\t-l"), "cat 'a^[[2Jb'\r\nls\t-l");
        assert_eq!(super::visible("\u{9b}31m\x07\x7f"), "<U+009B>31m^G^?");
        assert_eq!(super::visible("café"), "café");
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
        pub title: RefCell<Option<gtk4::Label>>,
        /// The Run tab, and its terminal.
        pub run_page: RefCell<Option<gtk4::ScrolledWindow>>,
        pub run_terminal: RefCell<Option<Terminal>>,
        /// The program running in the Run tab.
        pub run_job: RefCell<Option<Job>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TerminalPanel {
        const NAME: &'static str = "IndiEditTerminalPanel";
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
