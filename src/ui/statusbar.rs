use crate::editor::EditorView;
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::glib;
use std::cell::RefCell;

glib::wrapper! {
    pub struct StatusBar(ObjectSubclass<imp::StatusBar>)
        @extends gtk4::Box, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::Orientable;
}

impl StatusBar {
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn setup_ui(&self) {
        self.set_orientation(gtk4::Orientation::Horizontal);
        self.set_spacing(12);
        self.set_margin_start(8);
        self.set_margin_end(8);
        self.set_margin_top(4);
        self.set_margin_bottom(4);
        self.add_css_class("statusbar");

        let position_label = gtk4::Label::new(Some("Ln 1, Col 1"));
        position_label.add_css_class("dim-label");
        self.append(&position_label);

        let separator1 = gtk4::Separator::new(gtk4::Orientation::Vertical);
        self.append(&separator1);

        // Words and characters, of the document or the selection.
        let count_label = gtk4::Label::new(None);
        count_label.add_css_class("dim-label");
        self.append(&count_label);
        self.imp().count_label.replace(Some(count_label));

        let selection_label = gtk4::Label::new(None);
        selection_label.add_css_class("dim-label");
        self.append(&selection_label);

        // While a macro is being recorded.
        let recording_label = gtk4::Label::new(Some("\u{25cf} Recording macro"));
        recording_label.add_css_class("error");
        crate::app::shortcut_tooltip(&recording_label, "Stop with Edit \u{25b8} Macros \u{25b8} Record Macro", "win.record-macro");
        recording_label.set_visible(false);
        self.append(&recording_label);
        self.imp().recording_label.replace(Some(recording_label));

        // Brief messages, such as "No definition found".
        let notice_label = gtk4::Label::new(None);
        notice_label.set_ellipsize(pango::EllipsizeMode::End);
        notice_label.set_xalign(0.0);
        notice_label.set_hexpand(true);
        notice_label.set_visible(false);
        self.append(&notice_label);
        self.imp().notice_label.replace(Some(notice_label));

        let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        self.append(&spacer);

        // Where the project's tools run, where there is a choice.
        let tools_button = gtk4::Button::new();
        tools_button.add_css_class("flat");
        tools_button.add_css_class("status-button");
        style_buttons();
        tools_button.set_tooltip_text(Some("Where this project\u{2019}s builds, terminals and other tools run"));
        tools_button.set_visible(false);
        tools_button.set_action_name(Some("win.choose-tools-place"));
        self.append(&tools_button);
        self.imp().tools_button.replace(Some(tools_button));

        // The language server and what it reports, when there is one.
        let server_label = gtk4::Label::new(None);
        server_label.add_css_class("dim-label");
        server_label.set_ellipsize(pango::EllipsizeMode::End);
        server_label.set_max_width_chars(48);
        // Clicking it shows every problem, or how to get a server.
        let click = gtk4::GestureClick::new();
        click.connect_released(|gesture, _, _, _| {
            if let Some(widget) = gesture.widget() {
                let _ = widget.activate_action("win.language-server-status", None);
            }
        });
        server_label.add_controller(click);
        server_label.set_cursor_from_name(Some("pointer"));
        self.append(&server_label);
        self.imp().server_label.replace(Some(server_label));

        // The Git branch of the document's checkout, when it is in one.
        let branch_label = gtk4::Label::new(None);
        branch_label.add_css_class("dim-label");
        branch_label.set_visible(false);
        self.append(&branch_label);
        self.imp().branch_label.replace(Some(branch_label));

        let language_label = gtk4::Label::new(Some("Plain Text"));
        language_label.add_css_class("dim-label");
        // Clicking it lists the languages to highlight the document as.
        language_label.set_tooltip_text(Some("Click to change the document's language"));
        language_label.set_cursor_from_name(Some("pointer"));
        let click = gtk4::GestureClick::new();
        click.connect_released(|gesture, _, _, _| {
            if let Some(widget) = gesture.widget() {
                let _ = widget.activate_action("win.choose-language", None);
            }
        });
        language_label.add_controller(click);
        self.append(&language_label);

        let separator2 = gtk4::Separator::new(gtk4::Orientation::Vertical);
        self.append(&separator2);

        let encoding_label = gtk4::Label::new(Some("UTF-8"));
        encoding_label.add_css_class("dim-label");
        self.append(&encoding_label);

        let separator3 = gtk4::Separator::new(gtk4::Orientation::Vertical);
        self.append(&separator3);

        let line_ending_label = gtk4::Label::new(Some("LF"));
        line_ending_label.add_css_class("dim-label");
        self.append(&line_ending_label);

        let separator4 = gtk4::Separator::new(gtk4::Orientation::Vertical);
        self.append(&separator4);

        let indent_label = gtk4::Label::new(Some("Spaces: 4"));
        indent_label.add_css_class("dim-label");
        self.append(&indent_label);

        self.imp().position_label.replace(Some(position_label));
        self.imp().selection_label.replace(Some(selection_label));
        self.imp().language_label.replace(Some(language_label));
        self.imp().encoding_label.replace(Some(encoding_label));
        self.imp().line_ending_label.replace(Some(line_ending_label));
        self.imp().indent_label.replace(Some(indent_label));
    }

    pub fn update_position(&self, line: i32, column: i32) {
        if let Some(label) = self.imp().position_label.borrow().as_ref() {
            label.set_text(&format!("Ln {}, Col {}", line, column));
        }
    }

    /// The selection: how many lines, when more than one (its words and
    /// characters are counted beside the document's).
    pub fn update_selection(&self, lines: usize, _chars: usize) {
        if let Some(label) = self.imp().selection_label.borrow().as_ref() {
            label.set_text(&if lines > 1 { format!("{} lines selected", lines) } else { String::new() });
        }
    }

    /// Count `editor`'s words and characters (and its selection's) soon:
    /// once typing pauses, the document's only when its text has changed.
    pub fn count_soon(&self, editor: &EditorView) {
        if let Some(timer) = self.imp().count_timer.take() {
            timer.remove();
        }
        let bar = self.downgrade();
        let editor = editor.downgrade();
        let timer = glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            let (Some(bar), Some(editor)) = (bar.upgrade(), editor.upgrade()) else { return };
            bar.imp().count_timer.replace(None);
            bar.count_now(&editor);
        });
        self.imp().count_timer.replace(Some(timer));
    }

    /// Count `editor`'s words and characters, and its selection's, now.
    pub fn count_now(&self, editor: &EditorView) {
        use crate::editor::counts;
        let key = (editor.as_ptr() as usize, editor.edit_count());
        let cached = self.imp().document_counts.borrow().filter(|(k, _)| *k == key).map(|(_, c)| c);
        let document = cached.unwrap_or_else(|| {
            let fresh = counts::count(&editor.text());
            self.imp().document_counts.replace(Some((key, fresh)));
            fresh
        });
        let selection = editor.text_buffer().and_then(|buffer| {
            let (start, end) = buffer.selection_bounds()?;
            Some(counts::count(&buffer.text(&start, &end, false)))
        });
        if let Some(label) = self.imp().count_label.borrow().as_ref() {
            label.set_text(&counts::summary(&document, selection.as_ref()));
            label.set_tooltip_text(Some(&counts::details(&document, selection.as_ref())));
        }
    }

    /// The notice shown, for tests.
    #[cfg(test)]
    pub(crate) fn notice_text(&self) -> String {
        self.imp().notice_label.borrow().as_ref().map(|l| l.text().to_string()).unwrap_or_default()
    }

    /// The words and characters shown, for tests.
    #[cfg(test)]
    pub(crate) fn count_text(&self) -> String {
        self.imp().count_label.borrow().as_ref().map(|l| l.text().to_string()).unwrap_or_default()
    }

    /// With several carets, say how many (in place of the selection).
    pub fn update_cursors(&self, count: usize) {
        if count < 2 {
            return;
        }
        if let Some(label) = self.imp().selection_label.borrow().as_ref() {
            label.set_text(&format!("{} cursors", count));
        }
    }

    pub fn update_language(&self, language: &str) {
        if let Some(label) = self.imp().language_label.borrow().as_ref() {
            label.set_text(language);
        }
    }

    /// The language shown, where its list of languages opens.
    pub fn language_label(&self) -> Option<gtk4::Label> {
        self.imp().language_label.borrow().clone()
    }

    pub fn update_encoding(&self, encoding: &str) {
        if let Some(label) = self.imp().encoding_label.borrow().as_ref() {
            label.set_text(encoding);
        }
    }

    pub fn update_line_ending(&self, line_ending: &str) {
        if let Some(label) = self.imp().line_ending_label.borrow().as_ref() {
            label.set_text(line_ending);
        }
    }

    pub fn update_indent(&self, use_spaces: bool, width: u32) {
        if let Some(label) = self.imp().indent_label.borrow().as_ref() {
            if use_spaces {
                label.set_text(&format!("Spaces: {}", width));
            } else {
                label.set_text(&format!("Tabs: {}", width));
            }
        }
    }

    /// Show where the project's tools run, or nothing.
    pub fn update_tools(&self, place: Option<&str>) {
        if let Some(button) = self.imp().tools_button.borrow().as_ref() {
            button.set_label(&format!("Tools: {}", place.unwrap_or("")));
            button.set_visible(place.is_some());
        }
    }

    /// The button that says where the tools run, where the choice opens.
    pub fn tools_button(&self) -> Option<gtk4::Button> {
        self.imp().tools_button.borrow().clone().filter(|b| b.is_visible())
    }

    /// Show `text` about the document's language server, or nothing.
    pub fn update_server(&self, text: Option<&str>) {
        if let Some(label) = self.imp().server_label.borrow().as_ref() {
            label.set_text(text.unwrap_or(""));
            let click = crate::app::with_shortcut("Click to see every problem", "win.show-problems");
            label.set_tooltip_text(text.map(|t| format!("{}\n{}", t, click)).as_deref());
            label.set_visible(text.is_some());
        }
    }

    /// Show the Git branch, or nothing outside a checkout.
    pub fn update_branch(&self, branch: Option<&str>, root: Option<&std::path::Path>) {
        if let Some(label) = self.imp().branch_label.borrow().as_ref() {
            label.set_text(&branch.map(|b| format!("Git: {}", b)).unwrap_or_default());
            label.set_tooltip_text(root.map(|r| format!("Git checkout: {}", r.display())).as_deref());
            label.set_visible(branch.is_some());
        }
    }

    /// Show `text` for a few seconds.
    /// Show (or stop showing) that a macro is being recorded.
    pub fn set_recording(&self, recording: bool) {
        if let Some(label) = self.imp().recording_label.borrow().as_ref() {
            label.set_visible(recording);
        }
    }

    #[cfg(test)]
    pub fn shows_recording(&self) -> bool {
        self.imp().recording_label.borrow().as_ref().is_some_and(|l| l.is_visible())
    }

    pub fn show_notice(&self, text: &str) {
        let Some(label) = self.imp().notice_label.borrow().clone() else { return };
        label.set_text(text);
        label.set_tooltip_text(Some(text));
        label.set_visible(true);
        if let Some(timer) = self.imp().notice_timer.take() {
            timer.remove();
        }
        let bar = self.downgrade();
        let timer = glib::timeout_add_local_once(std::time::Duration::from_secs(6), move || {
            if let Some(bar) = bar.upgrade() {
                bar.imp().notice_timer.replace(None);
                if let Some(label) = bar.imp().notice_label.borrow().as_ref() {
                    label.set_visible(false);
                }
            }
        });
        self.imp().notice_timer.replace(Some(timer));
    }

    pub fn update_from_editor(&self, editor: &EditorView) {
        let (line, col) = editor.cursor_position();
        self.update_position(line, col);

        let (sel_lines, sel_chars) = editor.selection_info();
        self.update_selection(sel_lines, sel_chars);
        self.count_soon(editor);
        self.update_cursors(editor.cursor_count());

        self.update_language(&editor.language_name());

        let format = editor.format();
        self.update_encoding(&format.encoding_label());
        self.update_line_ending(format.line_ending.label());

        let (use_tabs, columns) = editor.indentation();
        self.update_indent(!use_tabs, columns);

        self.update_server(crate::lsp::manager().status(editor).as_deref());
    }

    /// The indentation shown, for tests.
    #[cfg(test)]
    pub(crate) fn indent_text(&self) -> String {
        self.imp().indent_label.borrow().as_ref().map(|l| l.text().to_string()).unwrap_or_default()
    }

    /// The encoding and line ending shown, for tests.
    #[cfg(test)]
    pub(crate) fn format_text(&self) -> (String, String) {
        let text = |label: &RefCell<Option<gtk4::Label>>| {
            label.borrow().as_ref().map(|l| l.text().to_string()).unwrap_or_default()
        };
        (text(&self.imp().encoding_label), text(&self.imp().line_ending_label))
    }
}

/// Buttons in the status bar are as high as the text beside them, so the
/// bar is no taller with one.
fn style_buttons() {
    thread_local! {
        static STYLE: std::cell::OnceCell<()> = const { std::cell::OnceCell::new() };
    }
    let Some(display) = gtk4::gdk::Display::default() else { return };
    STYLE.with(|style| {
        style.get_or_init(|| {
            let provider = gtk4::CssProvider::new();
            provider.load_from_string("button.status-button { min-height: 0; padding: 0 6px; border: none; font-weight: normal; }");
            gtk4::style_context_add_provider_for_display(&display, &provider, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
        });
    });
}

impl Default for StatusBar {
    fn default() -> Self {
        Self::new()
    }
}

mod imp {
    use super::*;
    use glib::subclass::prelude::*;
    use gtk4::subclass::prelude::*;

    #[derive(Default)]
    pub struct StatusBar {
        pub position_label: RefCell<Option<gtk4::Label>>,
        pub selection_label: RefCell<Option<gtk4::Label>>,
        pub language_label: RefCell<Option<gtk4::Label>>,
        pub encoding_label: RefCell<Option<gtk4::Label>>,
        pub line_ending_label: RefCell<Option<gtk4::Label>>,
        pub indent_label: RefCell<Option<gtk4::Label>>,
        pub server_label: RefCell<Option<gtk4::Label>>,
        pub tools_button: RefCell<Option<gtk4::Button>>,
        pub notice_label: RefCell<Option<gtk4::Label>>,
        pub branch_label: RefCell<Option<gtk4::Label>>,
        pub notice_timer: RefCell<Option<glib::SourceId>>,
        pub recording_label: RefCell<Option<gtk4::Label>>,
        pub count_label: RefCell<Option<gtk4::Label>>,
        pub count_timer: RefCell<Option<glib::SourceId>>,
        /// The last document counted: (which editor, its edit count) and
        /// what it came to, so moving the cursor needs no recount.
        pub document_counts: RefCell<Option<((usize, u64), crate::editor::counts::Counts)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StatusBar {
        const NAME: &'static str = "IndiEditStatusBar";
        type Type = super::StatusBar;
        type ParentType = gtk4::Box;
    }

    impl ObjectImpl for StatusBar {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup_ui();
        }
    }

    impl WidgetImpl for StatusBar {}
    impl BoxImpl for StatusBar {}
}
