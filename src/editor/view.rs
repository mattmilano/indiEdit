// Per-widget CSS providers (style_context().add_provider()) were deprecated in
// GTK 4.10, but the replacement applies to a whole display, while each editor
// view needs its own provider for per-view font updates.
#![allow(deprecated)]

use crate::config::Settings;
use crate::editor::build::Severity;
use crate::lsp;
use crate::lsp::protocol::{Diagnostic, Encoding, Position, Severity as LspSeverity, TextEdit};
use crate::editor::codec::{self, EncodingChoice, FileFormat, Inexact, LineEnding};
use crate::editor::disk::{self, DiskState};
use crate::editor::editorconfig::{self, ProjectStyle};
use crate::editor::indent::{self, Indentation};
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::glib;
use sourceview5::prelude::*;
use std::cell::RefCell;
use std::path::Path;

/// The preferences that decide indentation and the right margin, before any
/// per-file settings.
#[derive(Clone, Copy, Debug)]
pub struct StylePrefs {
    pub tab_width: u32,
    pub use_spaces: bool,
    pub detect: bool,
    pub editorconfig: bool,
    /// The column of the right margin, if shown.
    pub right_margin: Option<u32>,
}

impl From<&Settings> for StylePrefs {
    fn from(settings: &Settings) -> Self {
        StylePrefs {
            tab_width: settings.tab_width,
            use_spaces: settings.use_spaces,
            detect: settings.detect_indentation,
            editorconfig: settings.use_editorconfig,
            right_margin: settings.show_right_margin.then_some(settings.right_margin_position),
        }
    }
}

impl Default for StylePrefs {
    fn default() -> Self {
        StylePrefs::from(&Settings::default())
    }
}

/// The text tag and gutter mark category for a language server problem.
fn lsp_style(severity: LspSeverity) -> (&'static str, &'static str) {
    match severity {
        LspSeverity::Error => ("lsp-error", "lsp-error"),
        LspSeverity::Warning => ("lsp-warning", "lsp-warning"),
        LspSeverity::Information | LspSeverity::Hint => ("lsp-info", "lsp-info"),
    }
}

/// The GtkSourceView mark category for a build problem of `severity`.
fn build_mark_category(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "build-error",
        Severity::Warning => "build-warning",
        Severity::Note => "build-note",
    }
}

/// The GtkSourceView mark category for bookmarks.
const BOOKMARK: &str = "bookmark";
/// The mark category for debugger breakpoints.
const BREAKPOINT: &str = "breakpoint";
/// The mark category for where a paused program is.
const EXECUTION: &str = "execution";

/// Something the user can do from the editor's notification banner.
pub type BannerAction = (String, Box<dyn Fn(&EditorView)>);

glib::wrapper! {
    pub struct EditorView(ObjectSubclass<imp::EditorView>)
        @extends gtk4::Box, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::Orientable;
}

impl EditorView {
    pub fn new(settings: &Settings) -> Self {
        let obj: Self = glib::Object::new();
        obj.setup_view(settings);
        obj
    }

    fn setup_view(&self, settings: &Settings) {
        self.set_orientation(gtk4::Orientation::Vertical);
        self.set_vexpand(true);

        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_vexpand(true);
        scrolled.set_hexpand(true);
        scrolled.set_policy(gtk4::PolicyType::Automatic, gtk4::PolicyType::Automatic);

        // GtkSourceView's view, drawing the carets multiple cursors add.
        let caret_view = super::caret_view::CaretView::new();
        let source_view: sourceview5::View = caret_view.clone().upcast();
        // First of all that watch text going in, so it is cleaned before
        // they see it.
        self.setup_paste_cleaning(&source_view);
        self.setup_drafts(&source_view);

        source_view.set_show_line_numbers(settings.show_line_numbers);
        source_view.set_highlight_current_line(settings.highlight_current_line);
        source_view.set_auto_indent(settings.auto_indent);
        source_view.set_smart_backspace(true);
        source_view.set_indent_on_tab(true);

        if settings.word_wrap {
            source_view.set_wrap_mode(gtk4::WrapMode::Word);
        } else {
            source_view.set_wrap_mode(gtk4::WrapMode::None);
        }


        source_view.set_monospace(true);

        let _font = pango::FontDescription::from_string(&settings.font_description());
        let css_provider = gtk4::CssProvider::new();
        let font_family = settings.font_family.replace("'", "\\'");
        let css = format!(
            "textview {{ font-family: '{}'; font-size: {}pt; }}",
            font_family, settings.font_size
        );
        css_provider.load_from_string(&css);
        self.imp().font_size.set(settings.font_size);

        source_view.style_context().add_provider(
            &css_provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );

        let scheme_manager = sourceview5::StyleSchemeManager::default();
        if let Some(scheme) = scheme_manager.scheme(&settings.color_scheme) {
            if let Some(buffer) = source_view.buffer().downcast_ref::<sourceview5::Buffer>() {
                buffer.set_style_scheme(Some(&scheme));
            }
        }

        if settings.bracket_matching {
            if let Some(buffer) = source_view.buffer().downcast_ref::<sourceview5::Buffer>() {
                buffer.set_highlight_matching_brackets(true);
            }
        }

        if settings.show_whitespace {
            let space_drawer = source_view.space_drawer();
            space_drawer.set_enable_matrix(true);
            space_drawer.set_types_for_locations(
                sourceview5::SpaceLocationFlags::ALL,
                sourceview5::SpaceTypeFlags::all(),
            );
        }

        // Off except while a snippet is being filled in (see snippet_view).
        source_view.set_enable_snippets(false);

        scrolled.set_child(Some(&source_view));

        // Create horizontal box to hold editor and minimap
        let editor_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        editor_box.set_vexpand(true);
        editor_box.append(&scrolled);

        // Create minimap
        let minimap = sourceview5::Map::new();
        minimap.set_view(&source_view);
        minimap.set_width_request(100);
        minimap.set_visible(settings.show_minimap);
        editor_box.append(&minimap);

        // Room beside the text for a pane that goes with the document in
        // front (the preview), under its tab like the text.
        let side_paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
        side_paned.set_vexpand(true);
        side_paned.set_start_child(Some(&editor_box));
        side_paned.set_resize_start_child(true);
        side_paned.set_shrink_start_child(false);

        self.append(&self.build_banner());
        self.append(&side_paned);
        self.append(&self.build_vim_bar());
        self.imp().side_paned.replace(Some(side_paned));

        self.imp().source_view.replace(Some(source_view.clone()));
        self.imp().scrolled_window.replace(Some(scrolled));
        self.imp().css_provider.replace(Some(css_provider));
        self.imp().minimap.replace(Some(minimap));
        self.imp().closing.replace(super::brackets::Closing::from_settings(settings));

        self.connect_buffer_signals();
        self.setup_auto_close_brackets(&source_view);
        self.setup_bookmarks(&source_view);
        self.setup_build_marks(&source_view);
        self.setup_lsp_marks(&source_view);
        self.setup_definition_click(&source_view);
        self.setup_context_menu(&source_view);
        self.setup_completion_escape();
        // Ahead of the snippets' Tab handling, which would hide the key.
        self.setup_macro_recording(&source_view);
        self.setup_cursors(&source_view);
        super::snippet_view::setup(self, &source_view, self.imp().snippets_on.clone());
        self.imp().snippets_on.set(settings.snippets);
        // After the right-click menu exists: spellings are added to it.
        self.imp().spelling.replace(Some(super::spell_view::SpellView::new(
            &source_view,
            settings.spell_check,
            &settings.spell_language,
        )));

        install_completion_css();

        // Every document's words feed one shared completion provider, so a
        // word typed in one file can be completed in another.
        let completion = source_view.completion();
        completion.set_select_on_show(true);
        shared_words().register(&source_view.buffer());
        self.set_word_completion(settings.word_completion);
        // Language server completion and hover, which do nothing for
        // documents no server follows.
        completion.add_provider(&crate::lsp::completion::LspCompletionProvider::new(self));
        source_view.hover().add_provider(&crate::lsp::hover::LspHoverProvider::new(self));
        self.imp().signature_hints.replace(Some(crate::lsp::signature::SignatureHints::new(self, &source_view)));
        let git = super::git_view::GitGutter::new(self, &source_view);
        git.set_enabled(settings.git_changes);
        self.imp().git.replace(Some(git));

        self.imp().style_prefs.set(StylePrefs::from(settings));
        self.apply_style();
        self.set_vim_mode(settings.vim_mode);
    }

    /// The line under the text that shows Vim's mode (such as
    /// "-- INSERT --"), the command being typed after ":", and pending keys.
    fn build_vim_bar(&self) -> gtk4::Box {
        let status = gtk4::Label::new(None);
        status.set_xalign(0.0);
        status.set_hexpand(true);
        let pending = gtk4::Label::new(None);
        pending.set_xalign(1.0);

        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        bar.add_css_class("monospace");
        bar.set_margin_start(8);
        bar.set_margin_end(8);
        bar.set_margin_top(2);
        bar.set_margin_bottom(2);
        bar.append(&status);
        bar.append(&pending);
        bar.set_visible(false);
        self.imp().vim_bar.replace(Some((bar.clone(), status, pending)));
        bar
    }

    /// Edit with Vim key bindings, using GtkSourceView's Vim emulation.
    pub fn set_vim_mode(&self, enabled: bool) {
        if self.imp().vim.borrow().is_some() == enabled {
            return;
        }
        let Some(view) = self.imp().source_view.borrow().clone() else { return };
        let Some((bar, status, pending)) = self.imp().vim_bar.borrow().clone() else { return };

        if !enabled {
            if let Some(vim) = self.imp().vim.take() {
                view.remove_controller(&vim.keys);
                vim.im.set_client_widget(None::<&gtk4::Widget>);
                for binding in vim.bindings {
                    binding.unbind();
                }
            }
            bar.set_visible(false);
            // Normal mode shows a block cursor by turning on overwrite.
            view.set_overwrite(false);
            return;
        }

        let im = sourceview5::VimIMContext::new();
        let keys = gtk4::EventControllerKey::new();
        keys.set_im_context(Some(&im));
        // Ahead of the view's own key handling, as GtkSourceView requires.
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        view.add_controller(keys.clone());
        im.set_client_widget(Some(&view));

        let bindings = vec![
            im.bind_property("command-bar-text", &status, "label").sync_create().build(),
            im.bind_property("command-text", &pending, "label").sync_create().build(),
        ];
        let editor = self.downgrade();
        im.connect_execute_command(move |_, command| {
            let Some(editor) = editor.upgrade() else { return false };
            let Some(command) = crate::editor::vim::parse(command) else { return false };
            let handler = editor.imp().vim_handler.borrow();
            match handler.as_ref() {
                Some(handler) => handler(&editor, command),
                None => false,
            }
        });
        bar.set_visible(true);
        self.imp().vim.replace(Some(imp::Vim { im, keys, bindings }));
    }

    /// Whether Vim key bindings are on.
    pub fn vim_mode(&self) -> bool {
        self.imp().vim.borrow().is_some()
    }

    /// Whether typing inserts text: Vim key bindings are off, or in Insert
    /// mode.
    pub fn vim_inserting(&self) -> bool {
        match self.imp().vim.borrow().as_ref() {
            None => true,
            Some(vim) => vim.im.command_bar_text().contains("INSERT"),
        }
    }

    /// Carry out the Vim commands that concern files and windows (`:w`,
    /// `:q`, `:e`, ...). The handler returns whether it handled the command.
    pub fn connect_vim_command<F: Fn(&EditorView, crate::editor::vim::VimCommand) -> bool + 'static>(
        &self,
        handler: F,
    ) {
        self.imp().vim_handler.replace(Some(Box::new(handler)));
    }

    /// Check this document's spelling, or stop.
    pub fn set_spell_check(&self, on: bool) {
        if let Some(spelling) = self.imp().spelling.borrow().clone() {
            spelling.set_enabled(on);
        }
    }

    pub fn spell_check(&self) -> bool {
        self.imp().spelling.borrow().as_ref().is_some_and(|s| s.enabled())
    }

    /// Check spelling in `language` ("" for the user's own).
    pub fn set_spell_language(&self, language: &str) {
        if let Some(spelling) = self.imp().spelling.borrow().clone() {
            spelling.set_language(language);
        }
    }

    /// The spell checking, for tests.
    #[cfg(test)]
    pub(crate) fn spell_view(&self) -> Option<std::rc::Rc<super::spell_view::SpellView>> {
        self.imp().spelling.borrow().clone()
    }

    fn git(&self) -> Option<std::rc::Rc<super::git_view::GitGutter>> {
        self.imp().git.borrow().clone()
    }

    /// Compare with the last commit again (after a save, a commit, a switch
    /// of branch...).
    pub fn git_refresh(&self) {
        if let Some(git) = self.git() {
            git.refresh();
        }
    }

    /// The changes since the last commit.
    pub fn git_changes(&self) -> Vec<super::git::Hunk> {
        self.git().map(|g| g.hunks()).unwrap_or_default()
    }

    /// The text as it was last committed, if the file is in the last commit.
    pub fn git_committed_text(&self) -> Option<String> {
        self.git().and_then(|g| g.committed_text())
    }

    /// Go to the next change since the last commit (or the one before).
    pub fn git_step(&self, forward: bool) -> bool {
        self.git().is_some_and(|g| g.step(forward))
    }

    /// Put the change at the cursor back as it was committed.
    pub fn git_revert_at_cursor(&self) -> bool {
        self.git().is_some_and(|g| g.revert_at_cursor())
    }

    pub fn set_git_blame(&self, visible: bool) {
        if let Some(git) = self.git() {
            git.set_blame(visible);
        }
    }

    pub fn git_blame_visible(&self) -> bool {
        self.git().is_some_and(|g| g.blame_visible())
    }

    /// Call `f` with the checkout folder and commit when a blame line is
    /// clicked.
    pub fn connect_show_commit(&self, f: impl Fn(std::path::PathBuf, String) + 'static) {
        if let Some(git) = self.git() {
            git.connect_show_commit(f);
        }
    }

    /// The Git view, for tests.
    #[cfg(test)]
    pub(crate) fn git_view(&self) -> Option<std::rc::Rc<super::git_view::GitGutter>> {
        self.git()
    }

    /// Show the parameters of the call the cursor is in, if the language
    /// server knows them.
    pub fn show_signature_hints(&self) {
        if let Some(hints) = self.imp().signature_hints.borrow().clone() {
            hints.request(crate::lsp::actions::SignatureTrigger::Invoked);
        }
    }

    /// The signature hint showing, if any.
    pub fn signature_hint(&self) -> Option<String> {
        self.imp().signature_hints.borrow().as_ref().and_then(|h| h.text())
    }

    /// The signature hints, for tests.
    #[cfg(test)]
    pub(crate) fn signature_hints(&self) -> Option<std::rc::Rc<crate::lsp::signature::SignatureHints>> {
        self.imp().signature_hints.borrow().clone()
    }

    /// Call `handler` when the text is Ctrl+clicked where a language server
    /// can find definitions, after moving the cursor to the click.
    pub fn connect_definition_click<F: Fn(&EditorView) + 'static>(&self, handler: F) {
        self.imp().definition_handler.replace(Some(Box::new(handler)));
    }

    /// The text's right-click menu (see text_menu): opened by a right-click,
    /// which first moves the cursor (outside a selection) so its commands
    /// act where clicked, and by the Menu key or Shift+F10, at the cursor.
    fn setup_context_menu(&self, source_view: &sourceview5::View) {
        let code = gio::Menu::new();
        code.append(Some("Go to Definition"), Some("win.go-to-definition"));
        code.append(Some("Find References"), Some("win.find-references"));
        code.append(Some("Quick Fix..."), Some("win.quick-fix"));
        code.append(Some("Rename Symbol..."), Some("win.rename-symbol"));
        code.append(Some("Format Document"), Some("win.format-document"));
        let menu = gio::Menu::new();
        menu.append_section(None, &code);
        // (In GTK's own menu too, should anything still open it.)
        source_view.set_extra_menu(Some(&menu));
        self.imp().text_menu.replace(Some(super::text_menu::TextMenu::new(source_view)));

        let gesture = gtk4::GestureClick::new();
        gesture.set_button(3);
        gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let editor = self.downgrade();
        gesture.connect_pressed(move |gesture, _, x, y| {
            let Some(editor) = editor.upgrade() else { return };
            let Some(view) = editor.source_view() else { return };
            // In place of GTK's menu.
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            view.grab_focus();
            let (bx, by) = view.window_to_buffer_coords(gtk4::TextWindowType::Widget, x as i32, y as i32);
            if let Some(iter) = view.iter_at_location(bx, by) {
                let buffer = view.buffer();
                let inside = buffer.selection_bounds().is_some_and(|(a, b)| a <= iter && iter <= b);
                if !inside {
                    buffer.place_cursor(&iter);
                }
            }
            editor.open_text_menu(x, y);
        });
        source_view.add_controller(gesture);

        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let editor = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            let mods = state & gtk4::accelerator_get_default_mod_mask();
            let menu_key = key == gtk4::gdk::Key::Menu && mods.is_empty();
            let shift_f10 = key == gtk4::gdk::Key::F10 && mods == gtk4::gdk::ModifierType::SHIFT_MASK;
            if !(menu_key || shift_f10) {
                return glib::Propagation::Proceed;
            }
            let Some(editor) = editor.upgrade() else { return glib::Propagation::Proceed };
            let Some(view) = editor.source_view() else { return glib::Propagation::Proceed };
            let rect = view.iter_location(&view.buffer().iter_at_mark(&view.buffer().get_insert()));
            let (x, y) = view.buffer_to_window_coords(gtk4::TextWindowType::Widget, rect.x(), rect.y() + rect.height());
            editor.open_text_menu(x as f64, y as f64);
            glib::Propagation::Stop
        });
        source_view.add_controller(keys);
    }

    /// The completion list (words, snippets, a language server's
    /// suggestions), while it shows.
    fn completion_list(&self) -> Option<gtk4::Widget> {
        let view = self.source_view()?;
        let mut child = view.first_child();
        while let Some(widget) = child {
            if widget.type_().name() == "GtkSourceCompletionList" {
                return widget.is_visible().then_some(widget);
            }
            child = widget.next_sibling();
        }
        None
    }

    /// Whether the completion list shows.
    pub fn completion_showing(&self) -> bool {
        self.completion_list().is_some()
    }

    /// Close the completion list, if it shows.
    pub fn hide_completion(&self) {
        if self.completion_showing() {
            if let Some(view) = self.source_view() {
                sourceview5::prelude::ViewExt::completion(&view).hide();
            }
        }
    }

    /// Escape closes the completion list, ahead of anything else it does
    /// (leaving focus mode, say). In Vi mode it also goes on to Vim, which
    /// leaves insert mode with it.
    fn setup_completion_escape(&self) {
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let editor = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            let plain = (state & gtk4::accelerator_get_default_mod_mask()).is_empty();
            let Some(editor) = editor.upgrade() else { return glib::Propagation::Proceed };
            if key != gtk4::gdk::Key::Escape || !plain || !editor.completion_showing() {
                return glib::Propagation::Proceed;
            }
            editor.hide_completion();
            if editor.vim_mode() {
                glib::Propagation::Proceed
            } else {
                glib::Propagation::Stop
            }
        });
        self.add_controller(keys);
    }

    /// Open the text's menu pointing at (`x`, `y`) in the view: a misspelled
    /// word's spellings there first, then the editing commands, then the
    /// code commands.
    pub(crate) fn open_text_menu(&self, x: f64, y: f64) {
        let Some(view) = self.source_view() else { return };
        let Some(text_menu) = self.imp().text_menu.borrow().clone() else { return };
        let spellings = self.imp().spelling.borrow().as_ref().map(|s| s.menu_sections(x, y)).unwrap_or_default();
        let menu = text_menu.menu(&spellings, Some(&view.extra_menu()));
        text_menu.open(&menu, x, y);
    }

    /// The text's menu, for tests.
    #[cfg(test)]
    pub(crate) fn text_menu(&self) -> std::rc::Rc<super::text_menu::TextMenu> {
        self.imp().text_menu.borrow().clone().unwrap()
    }

    fn setup_definition_click(&self, source_view: &sourceview5::View) {
        let gesture = gtk4::GestureClick::new();
        gesture.set_button(1);
        // Ahead of the text view, which would otherwise select on the click.
        gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let editor = self.downgrade();
        gesture.connect_pressed(move |gesture, presses, x, y| {
            let Some(editor) = editor.upgrade() else { return };
            let ctrl = gesture.current_event_state().contains(gtk4::gdk::ModifierType::CONTROL_MASK);
            let able = crate::lsp::manager().capabilities(&editor).is_some_and(|c| c.definition);
            if presses != 1 || !ctrl || !able || editor.imp().definition_handler.borrow().is_none() {
                return;
            }
            let Some(view) = editor.source_view() else { return };
            let (bx, by) = view.window_to_buffer_coords(gtk4::TextWindowType::Widget, x as i32, y as i32);
            let Some(iter) = view.iter_at_location(bx, by) else { return };
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            view.buffer().place_cursor(&iter);
            let handler = editor.imp().definition_handler.borrow();
            if let Some(handler) = handler.as_ref() {
                handler(&editor);
            }
        });
        source_view.add_controller(gesture);
    }

    /// Run a command as if typed at Vim's ":" prompt.
    #[cfg(test)]
    pub(crate) fn run_vim_command(&self, command: &str) -> bool {
        let im = self.imp().vim.borrow().as_ref().map(|vim| vim.im.clone());
        im.map(|im| im.emit_by_name::<bool>("execute-command", &[&command])).unwrap_or(false)
    }

    /// The text of the Vim bar: mode or command line, and pending keys.
    #[cfg(test)]
    pub(crate) fn vim_bar_text(&self) -> Option<(String, String)> {
        let bar = self.imp().vim_bar.borrow();
        let (bar, status, pending) = bar.as_ref()?;
        bar.is_visible().then(|| (status.label().to_string(), pending.label().to_string()))
    }

    /// A print job for this document: syntax colours, long lines wrapped
    /// rather than cut off, line numbers if the editor shows them, and the
    /// title and page numbers in the header and footer.
    pub fn print_operation(&self, title: &str, settings: &Settings) -> gtk4::PrintOperation {
        // Print a copy in a light colour scheme: a dark editor theme's pale
        // text would barely show on white paper.
        let copy = sourceview5::Buffer::new(None::<&gtk4::TextTagTable>);
        copy.set_text(&self.text());
        if let Some(language) = self
            .imp()
            .source_view
            .borrow()
            .as_ref()
            .and_then(|v| v.buffer().downcast::<sourceview5::Buffer>().ok())
            .and_then(|b| b.language())
        {
            copy.set_language(Some(&language));
        }
        copy.set_highlight_syntax(true);
        let schemes = sourceview5::StyleSchemeManager::default();
        if let Some(scheme) = ["Adwaita", "classic"].iter().find_map(|id| schemes.scheme(id)) {
            copy.set_style_scheme(Some(&scheme));
        }

        let compositor = sourceview5::PrintCompositor::new(&copy);
        compositor.set_body_font_name(&settings.font_description());
        compositor.set_tab_width(self.tab_width() as u32);
        compositor.set_wrap_mode(gtk4::WrapMode::WordChar);
        compositor.set_highlight_syntax(true);
        compositor.set_print_line_numbers(if settings.show_line_numbers { 1 } else { 0 });
        for margin in [
            sourceview5::PrintCompositor::set_top_margin,
            sourceview5::PrintCompositor::set_bottom_margin,
            sourceview5::PrintCompositor::set_left_margin,
            sourceview5::PrintCompositor::set_right_margin,
        ] {
            margin(&compositor, 15.0, gtk4::Unit::Mm);
        }
        // Header and footer text is a strftime-style format.
        let escaped = title.replace('%', "%%");
        compositor.set_print_header(true);
        compositor.set_header_format(true, Some(&escaped), None, None);
        compositor.set_print_footer(true);
        compositor.set_footer_format(false, None, Some("Page %N of %Q"), None);

        let operation = gtk4::PrintOperation::new();
        operation.set_job_name(title);
        let paginator = compositor.clone();
        operation.connect_paginate(move |operation, context| {
            let done = paginator.paginate(context);
            if done {
                operation.set_n_pages(paginator.n_pages());
            }
            done
        });
        operation.connect_draw_page(move |_, context, page| compositor.draw_page(context, page));
        operation
    }

    /// Show bookmarks in the gutter, where a click also adds or removes one.
    fn setup_bookmarks(&self, source_view: &sourceview5::View) {
        let attributes = sourceview5::MarkAttributes::new();
        attributes.set_icon_name("user-bookmarks-symbolic");
        attributes.set_background(&gtk4::gdk::RGBA::new(0.21, 0.52, 0.89, 0.18));
        source_view.set_mark_attributes(BOOKMARK, &attributes, 10);
        source_view.set_show_line_marks(true);

        // Breakpoints: a red dot; and where a paused program is, an arrow.
        let attributes = sourceview5::MarkAttributes::new();
        attributes.set_pixbuf(&breakpoint_dot());
        attributes.set_background(&gtk4::gdk::RGBA::new(0.85, 0.2, 0.2, 0.16));
        source_view.set_mark_attributes(BREAKPOINT, &attributes, 20);
        let attributes = sourceview5::MarkAttributes::new();
        attributes.set_icon_name("go-next-symbolic");
        attributes.set_background(&gtk4::gdk::RGBA::new(0.95, 0.78, 0.2, 0.32));
        source_view.set_mark_attributes(EXECUTION, &attributes, 30);

        // A click adds or removes a bookmark; with Shift, a breakpoint.
        let editor = self.downgrade();
        source_view.connect_line_mark_activated(move |_, iter, button, state, presses| {
            if button == 1 && presses == 1 {
                if let Some(editor) = editor.upgrade() {
                    if state.contains(gtk4::gdk::ModifierType::SHIFT_MASK) {
                        editor.toggle_breakpoint_at(iter.line());
                    } else {
                        editor.toggle_bookmark_at(iter.line());
                    }
                }
            }
        });
    }

    /// Add or remove a breakpoint on the cursor's line.
    pub fn toggle_breakpoint(&self) {
        let line = self.cursor_position().0 - 1;
        self.toggle_breakpoint_at(line);
    }

    /// Add or remove a breakpoint on `line` (0-based), and tell whoever
    /// follows them.
    pub fn toggle_breakpoint_at(&self, line: i32) {
        let Some(buffer) = self.source_buffer() else { return };
        let Some(start) = buffer.iter_at_line(line) else { return };
        let mut end = start;
        if !end.ends_line() {
            end.forward_to_line_end();
        }
        let here = buffer.source_marks_at_line(line, Some(BREAKPOINT));
        if here.is_empty() {
            let mark = sourceview5::Mark::builder().category(BREAKPOINT).left_gravity(false).build();
            buffer.add_mark(&mark, &start);
        } else {
            for mark in here {
                buffer.delete_mark(&mark);
            }
        }
        if let Some(callback) = self.imp().breakpoints_callback.borrow().as_ref() {
            callback(self);
        }
    }

    /// The lines (1-based) with breakpoints, in order.
    pub fn breakpoint_lines(&self) -> Vec<u32> {
        let Some(buffer) = self.source_buffer() else { return Vec::new() };
        (0..buffer.line_count())
            .filter(|line| !buffer.source_marks_at_line(*line, Some(BREAKPOINT)).is_empty())
            .map(|line| line as u32 + 1)
            .collect()
    }

    /// Put breakpoints on `lines` (1-based), and nowhere else.
    pub fn set_breakpoint_lines(&self, lines: &[u32]) {
        let Some(buffer) = self.source_buffer() else { return };
        buffer.remove_source_marks(&buffer.start_iter(), &buffer.end_iter(), Some(BREAKPOINT));
        for line in lines {
            if let Some(start) = buffer.iter_at_line(*line as i32 - 1) {
                let mark = sourceview5::Mark::builder().category(BREAKPOINT).left_gravity(false).build();
                buffer.add_mark(&mark, &start);
            }
        }
    }

    /// Be told when a breakpoint is added or removed here.
    pub fn connect_breakpoints_changed<F: Fn(&EditorView) + 'static>(&self, callback: F) {
        self.imp().breakpoints_callback.replace(Some(Box::new(callback)));
    }

    /// Mark `line` (1-based) as where the paused program is, or no line.
    pub fn show_execution_line(&self, line: Option<u32>) {
        let Some(buffer) = self.source_buffer() else { return };
        buffer.remove_source_marks(&buffer.start_iter(), &buffer.end_iter(), Some(EXECUTION));
        let Some(line) = line else { return };
        if let Some(start) = buffer.iter_at_line(line as i32 - 1) {
            buffer.create_source_mark(None, EXECUTION, &start);
        }
    }

    /// The line marked as where the paused program is, if any (1-based).
    pub fn execution_line(&self) -> Option<u32> {
        let buffer = self.source_buffer()?;
        (0..buffer.line_count())
            .find(|line| !buffer.source_marks_at_line(*line, Some(EXECUTION)).is_empty())
            .map(|line| line as u32 + 1)
    }

    fn source_buffer(&self) -> Option<sourceview5::Buffer> {
        self.text_buffer().and_then(|b| b.downcast::<sourceview5::Buffer>().ok())
    }

    /// The file this document is saved as, if any.
    pub fn file_path(&self) -> Option<std::path::PathBuf> {
        self.imp().file_path.borrow().clone()
    }

    pub fn lsp_uri(&self) -> Option<String> {
        self.imp().lsp_uri.borrow().clone()
    }

    pub fn set_lsp_uri(&self, uri: Option<String>) {
        self.imp().lsp_uri.replace(uri);
    }

    pub fn lsp_note(&self) -> Option<String> {
        self.imp().lsp_note.borrow().clone()
    }

    pub fn set_lsp_note(&self, note: Option<String>) {
        self.imp().lsp_note.replace(note);
    }

    /// The GtkSourceView id of the document's language, such as "rust".
    pub fn language_id(&self) -> Option<String> {
        let buffer = self.imp().source_view.borrow().as_ref()?.buffer().downcast::<sourceview5::Buffer>().ok()?;
        buffer.language().map(|l| l.id().to_string())
    }

    /// The name Save As suggests while the document has none: "untitled"
    /// with its language's usual extension ("untitled.md").
    pub fn suggested_file_name(&self) -> String {
        let id = self.language_id();
        let globs: Vec<String> = id
            .as_deref()
            .and_then(|id| sourceview5::LanguageManager::default().language(id))
            .map(|language| language.globs().iter().map(|g| g.to_string()).collect())
            .unwrap_or_default();
        crate::editor::file_names::suggested_name(id.as_deref(), &globs)
    }

    pub fn text_buffer(&self) -> Option<gtk4::TextBuffer> {
        self.imp().source_view.borrow().as_ref().map(|v| v.buffer())
    }

    /// The text of `line` (0-based), without its line break.
    /// The text of `line` (counting from 0), without its line break.
    pub fn line_string(&self, line: i32) -> String {
        self.text_buffer().map(|b| Self::line_text(&b, line)).unwrap_or_default()
    }

    fn line_text(buffer: &gtk4::TextBuffer, line: i32) -> String {
        let Some(start) = buffer.iter_at_line(line) else { return String::new() };
        let mut end = start;
        if !end.ends_line() {
            end.forward_to_line_end();
        }
        buffer.text(&start, &end, true).to_string()
    }

    /// The language server position of `iter`.
    pub fn lsp_position(&self, iter: &gtk4::TextIter, encoding: Encoding) -> Position {
        let line = iter.line();
        let text = self.text_buffer().map(|b| Self::line_text(&b, line)).unwrap_or_default();
        Position {
            line: line as u32,
            character: lsp::protocol::to_lsp_column(&text, iter.line_offset() as usize, encoding),
        }
    }

    /// The place a language server position refers to, clamped to the text.
    pub fn iter_at_lsp(&self, position: Position, encoding: Encoding) -> Option<gtk4::TextIter> {
        let buffer = self.text_buffer()?;
        let last = buffer.line_count() - 1;
        if position.line as i32 > last {
            return Some(buffer.end_iter());
        }
        let line = position.line as i32;
        let text = Self::line_text(&buffer, line);
        let offset = lsp::protocol::from_lsp_column(&text, position.character, encoding);
        buffer.iter_at_line_offset(line, offset as i32)
    }

    /// Where the cursor is.
    pub fn cursor_iter(&self) -> Option<gtk4::TextIter> {
        let buffer = self.text_buffer()?;
        Some(buffer.iter_at_mark(&buffer.get_insert()))
    }

    /// Apply a language server's edits (to positions in the text as it is
    /// now) as one undoable step. Later edits go first, so earlier ones keep
    /// their positions.
    pub fn apply_lsp_edits(&self, edits: &[TextEdit], encoding: Encoding) {
        let Some(buffer) = self.text_buffer() else { return };
        let mut resolved: Vec<(i32, i32, &str)> = edits
            .iter()
            .filter_map(|e| {
                let start = self.iter_at_lsp(e.range.start, encoding)?;
                let end = self.iter_at_lsp(e.range.end, encoding)?;
                Some((start.offset(), end.offset(), e.new_text.as_str()))
            })
            .collect();
        resolved.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        buffer.begin_user_action();
        for (start, end, text) in resolved {
            let mut from = buffer.iter_at_offset(start);
            let mut to = buffer.iter_at_offset(end);
            buffer.delete(&mut from, &mut to);
            let mut at = buffer.iter_at_offset(start);
            buffer.insert(&mut at, text);
        }
        buffer.end_user_action();
    }

    /// Show a language server's diagnostics: a wavy underline under each
    /// problem, an icon in the gutter, and the message on hover. They replace
    /// the previous ones, and move with the text until the next arrive.
    pub fn show_lsp_diagnostics(&self, diagnostics: &[Diagnostic], encoding: Encoding) {
        let Some(buffer) = self.text_buffer() else { return };
        self.clear_lsp_diagnostics();
        let table = buffer.tag_table();
        let mut kept = Vec::new();
        for diagnostic in diagnostics {
            if diagnostic.severity == LspSeverity::Hint {
                continue;
            }
            let (Some(mut start), Some(mut end)) =
                (self.iter_at_lsp(diagnostic.range.start, encoding), self.iter_at_lsp(diagnostic.range.end, encoding))
            else {
                continue;
            };
            // Make an empty range visible: one character, or the one before.
            if start == end {
                if !end.ends_line() {
                    end.forward_char();
                } else if start.starts_line() {
                    end.forward_to_line_end();
                } else {
                    start.backward_char();
                }
            }
            let (tag_name, category) = lsp_style(diagnostic.severity);
            if let Some(tag) = table.lookup(tag_name) {
                buffer.apply_tag(&tag, &start, &end);
            }
            let mark = sourceview5::Mark::builder().category(category).build();
            buffer.add_mark(&mark, &start);
            let end_mark = buffer.create_mark(None, &end, false);
            kept.push((mark, end_mark, diagnostic.clone()));
        }
        *self.imp().lsp_marks.borrow_mut() = kept;
    }

    pub fn clear_lsp_diagnostics(&self) {
        let Some(buffer) = self.text_buffer() else { return };
        for (mark, end, _) in self.imp().lsp_marks.borrow_mut().drain(..) {
            buffer.delete_mark(&mark);
            buffer.delete_mark(&end);
        }
        for name in ["lsp-error", "lsp-warning", "lsp-info"] {
            if let Some(tag) = buffer.tag_table().lookup(name) {
                buffer.remove_tag(&tag, &buffer.start_iter(), &buffer.end_iter());
            }
        }
    }

    /// The language server's problems covering `iter`, most severe first.
    pub fn lsp_diagnostics_at(&self, iter: &gtk4::TextIter) -> Vec<Diagnostic> {
        self.lsp_diagnostics_in(iter.offset(), iter.offset())
    }

    /// The language server's problems touching the text from character
    /// offset `from` to `to`, worst first.
    pub fn lsp_diagnostics_in(&self, from: i32, to: i32) -> Vec<Diagnostic> {
        let Some(buffer) = self.text_buffer() else { return Vec::new() };
        let mut found: Vec<Diagnostic> = self
            .imp()
            .lsp_marks
            .borrow()
            .iter()
            .filter(|(start, end, _)| {
                let (start, end) = (buffer.iter_at_mark(start), buffer.iter_at_mark(end));
                start.offset() <= to && from <= end.offset()
            })
            .map(|(_, _, d)| d.clone())
            .collect();
        found.sort_by_key(|d| d.severity);
        found
    }

    /// The language server's problems with where each now starts (line and
    /// character column, from 0), following edits made since.
    pub fn lsp_problem_list(&self) -> Vec<(u32, u32, Diagnostic)> {
        let Some(buffer) = self.text_buffer() else { return Vec::new() };
        self.imp()
            .lsp_marks
            .borrow()
            .iter()
            .map(|(start, _, d)| {
                let at = buffer.iter_at_mark(start);
                (at.line().max(0) as u32, at.line_offset().max(0) as u32, d.clone())
            })
            .collect()
    }

    /// How many errors and warnings the language server reports.
    pub fn lsp_problem_counts(&self) -> (usize, usize) {
        let marks = self.imp().lsp_marks.borrow();
        let count = |s: LspSeverity| marks.iter().filter(|(_, _, d)| d.severity == s).count();
        (count(LspSeverity::Error), count(LspSeverity::Warning))
    }

    /// Wavy underlines and gutter icons for language server problems.
    fn setup_lsp_marks(&self, source_view: &sourceview5::View) {
        let table = source_view.buffer().tag_table();
        for (name, rgba, wavy) in [
            ("lsp-error", (0.88, 0.11, 0.14), true),
            ("lsp-warning", (0.90, 0.45, 0.0), true),
            ("lsp-info", (0.21, 0.52, 0.89), false),
        ] {
            let tag = gtk4::TextTag::builder()
                .name(name)
                .underline(if wavy { pango::Underline::Error } else { pango::Underline::Single })
                .underline_rgba(&gtk4::gdk::RGBA::new(rgba.0, rgba.1, rgba.2, 1.0))
                .build();
            table.add(&tag);
        }
        for (severity, icon, priority) in [
            (LspSeverity::Error, "dialog-error-symbolic", 28),
            (LspSeverity::Warning, "dialog-warning-symbolic", 18),
            (LspSeverity::Information, "dialog-information-symbolic", 4),
        ] {
            let attributes = sourceview5::MarkAttributes::new();
            attributes.set_icon_name(icon);
            let editor = self.downgrade();
            attributes.connect_query_tooltip_text(move |_, mark| {
                editor
                    .upgrade()
                    .and_then(|e| {
                        e.imp().lsp_marks.borrow().iter().find(|(m, _, _)| m == mark).map(|(_, _, d)| d.describe())
                    })
                    .unwrap_or_default()
            });
            source_view.set_mark_attributes(lsp_style(severity).1, &attributes, priority);
        }
    }

    /// Gutter icons for the problems a build reports, with the message as
    /// the icon's tooltip.
    fn setup_build_marks(&self, source_view: &sourceview5::View) {
        for (severity, icon, rgba, priority) in [
            (Severity::Error, "dialog-error-symbolic", (0.88, 0.11, 0.14, 0.16), 30),
            (Severity::Warning, "dialog-warning-symbolic", (0.90, 0.38, 0.0, 0.14), 20),
            (Severity::Note, "dialog-information-symbolic", (0.21, 0.52, 0.89, 0.0), 5),
        ] {
            let attributes = sourceview5::MarkAttributes::new();
            attributes.set_icon_name(icon);
            if rgba.3 > 0.0 {
                attributes.set_background(&gtk4::gdk::RGBA::new(rgba.0, rgba.1, rgba.2, rgba.3));
            }
            let editor = self.downgrade();
            attributes.connect_query_tooltip_text(move |_, mark| {
                editor
                    .upgrade()
                    .and_then(|e| {
                        e.imp().build_marks.borrow().iter().find(|(m, _)| m == mark).map(|(_, text)| text.clone())
                    })
                    .unwrap_or_default()
            });
            source_view.set_mark_attributes(build_mark_category(severity), &attributes, priority);
        }
    }

    /// Mark the lines (1-based) a build reported problems on, replacing the
    /// previous build's marks. The marks then move with the text as it is
    /// edited.
    pub fn show_build_problems(&self, problems: &[(u32, Severity, String)]) {
        let Some(buffer) = self.imp().source_view.borrow().as_ref().map(|v| v.buffer()) else { return };
        for (mark, _) in self.imp().build_marks.borrow_mut().drain(..) {
            buffer.delete_mark(&mark);
        }
        let last = (buffer.line_count() - 1).max(0);
        let mut marks = Vec::with_capacity(problems.len());
        for (line, severity, message) in problems {
            let Some(iter) = buffer.iter_at_line((*line as i32 - 1).clamp(0, last)) else { continue };
            let mark = sourceview5::Mark::builder().category(build_mark_category(*severity)).build();
            buffer.add_mark(&mark, &iter);
            marks.push((mark, message.clone()));
        }
        *self.imp().build_marks.borrow_mut() = marks;
    }

    /// Replace every match of `re` in the document, line by line as Replace
    /// in Files does, as one undoable step. Only the changed lines are
    /// rewritten, so the cursor, bookmarks, and other marks stay put.
    /// Returns how many matches were replaced.
    pub fn replace_matches(&self, re: &regex::Regex, with: &crate::editor::replace::Replacement) -> usize {
        let changes = crate::editor::replace::changed_lines(&self.text(), re, with);
        if changes.is_empty() {
            return 0;
        }
        let Some(buffer) = self.imp().source_view.borrow().as_ref().map(|v| v.buffer()) else { return 0 };
        buffer.begin_user_action();
        // Bottom up, so a replacement cannot shift the lines still to come.
        for (line, new_text, _) in changes.iter().rev() {
            let Some(mut start) = buffer.iter_at_line(*line as i32) else { continue };
            let mut end = start;
            if !end.ends_line() {
                end.forward_to_line_end();
            }
            buffer.delete(&mut start, &mut end);
            if let Some(mut at) = buffer.iter_at_line(*line as i32) {
                buffer.insert(&mut at, new_text);
            }
        }
        buffer.end_user_action();
        changes.iter().map(|(_, _, count)| count).sum()
    }

    /// Which build the problem marks are from, as numbered by the window.
    pub fn build_generation(&self) -> u64 {
        self.imp().build_generation.get()
    }

    pub fn set_build_generation(&self, generation: u64) {
        self.imp().build_generation.set(generation);
    }

    /// The lines (1-based) marked with build problems, for tests.
    #[cfg(test)]
    pub(crate) fn build_problem_lines(&self) -> Vec<(i32, String)> {
        let Some(buffer) = self.imp().source_view.borrow().as_ref().map(|v| v.buffer()) else { return Vec::new() };
        self.imp()
            .build_marks
            .borrow()
            .iter()
            .map(|(mark, message)| (buffer.iter_at_mark(mark).line() + 1, message.clone()))
            .collect()
    }

    /// Move the cursor to `line` (1-based) and `column` (1-based), clamped
    /// to the text, and scroll it into view.
    pub fn goto_position(&self, line: i32, column: Option<u32>) {
        self.goto_line(line);
        let Some(column) = column.filter(|c| *c > 1) else { return };
        if let Some(view) = self.imp().source_view.borrow().as_ref() {
            let buffer = view.buffer();
            let mut iter = buffer.iter_at_mark(&buffer.get_insert());
            let mut end = iter;
            if !end.ends_line() {
                end.forward_to_line_end();
            }
            let offset = (column as i32 - 1).min(end.line_offset());
            iter.set_line_offset(offset);
            buffer.place_cursor(&iter);
            view.scroll_to_mark(&buffer.get_insert(), 0.1, false, 0.0, 0.5);
        }
    }

    /// Put the keyboard focus in the text.
    pub fn focus_text(&self) {
        if let Some(view) = self.imp().source_view.borrow().as_ref() {
            view.grab_focus();
        }
    }

    /// Add a bookmark on the cursor's line, or remove the one there.
    pub fn toggle_bookmark(&self) {
        let line = self.cursor_position().0 - 1;
        self.toggle_bookmark_at(line);
    }

    /// Add or remove a bookmark on `line` (0-based).
    pub fn toggle_bookmark_at(&self, line: i32) {
        let borrow = self.imp().source_view.borrow();
        let Some(source_view) = borrow.as_ref() else { return };
        let buffer = source_view.buffer();

        let mut bookmarks = self.imp().bookmarks.borrow_mut();
        let (here, elsewhere): (Vec<_>, Vec<_>) = bookmarks
            .drain(..)
            .partition(|mark| buffer.iter_at_mark(mark).line() == line);
        *bookmarks = elsewhere;
        if !here.is_empty() {
            // Edits can bring two bookmarks onto one line; remove them all.
            for mark in here {
                buffer.delete_mark(&mark);
            }
            return;
        }
        let Some(start) = buffer.iter_at_line(line) else { return };
        // Right gravity keeps the bookmark with its line's text when a new
        // line is inserted at the start of it.
        let mark = sourceview5::Mark::builder().category(BOOKMARK).left_gravity(false).build();
        buffer.add_mark(&mark, &start);
        bookmarks.push(mark);
    }

    /// The bookmarked lines (0-based), in order.
    pub fn bookmarked_lines(&self) -> Vec<i32> {
        let borrow = self.imp().source_view.borrow();
        let Some(source_view) = borrow.as_ref() else { return Vec::new() };
        let buffer = source_view.buffer();
        let mut lines: Vec<i32> = self
            .imp()
            .bookmarks
            .borrow()
            .iter()
            .map(|mark| buffer.iter_at_mark(mark).line())
            .collect();
        lines.sort_unstable();
        lines.dedup();
        lines
    }

    /// Move to the next bookmark after the cursor's line (or the previous one
    /// before it), wrapping around the document. Returns false if there are
    /// no bookmarks.
    pub fn goto_bookmark(&self, forward: bool) -> bool {
        let lines = self.bookmarked_lines();
        let current = self.cursor_position().0 - 1;
        let target = if forward {
            lines.iter().find(|&&l| l > current).or(lines.first())
        } else {
            lines.iter().rev().find(|&&l| l < current).or(lines.last())
        };
        match target {
            Some(&line) => {
                self.goto_line(line + 1);
                true
            }
            None => false,
        }
    }

    pub fn clear_bookmarks(&self) {
        let borrow = self.imp().source_view.borrow();
        let Some(source_view) = borrow.as_ref() else { return };
        let buffer = source_view.buffer();
        for mark in self.imp().bookmarks.borrow_mut().drain(..) {
            buffer.delete_mark(&mark);
        }
    }

    /// Run `replace`, which rewrites the whole text, keeping bookmarks on the
    /// same line numbers. Otherwise every bookmark would collapse onto one
    /// line when its text is deleted and re-inserted.
    fn keeping_bookmarks<T>(&self, replace: impl FnOnce() -> T) -> T {
        let Some(buffer) = self.imp().source_view.borrow().as_ref().map(|v| v.buffer()) else {
            return replace();
        };
        // One mark per line, in line order, remembering each mark's line.
        let mut placed: Vec<(i32, sourceview5::Mark)> = self
            .imp()
            .bookmarks
            .borrow_mut()
            .drain(..)
            .map(|mark| (buffer.iter_at_mark(&mark).line(), mark))
            .collect();
        placed.sort_by_key(|(line, _)| *line);
        let mut kept: Vec<(i32, sourceview5::Mark)> = Vec::with_capacity(placed.len());
        for (line, mark) in placed {
            if kept.last().map(|(l, _)| *l) == Some(line) {
                buffer.delete_mark(&mark);
            } else {
                kept.push((line, mark));
            }
        }

        let result = replace();

        let last = (buffer.line_count() - 1).max(0);
        for (line, mark) in &kept {
            if let Some(iter) = buffer.iter_at_line((*line).min(last)) {
                buffer.move_mark(mark, &iter);
            }
        }
        *self.imp().bookmarks.borrow_mut() = kept.into_iter().map(|(_, mark)| mark).collect();
        result
    }

    /// Offer completions for words from the open documents as you type (and
    /// on Ctrl+Space).
    pub fn set_word_completion(&self, enabled: bool) {
        if self.imp().word_completion.get() == enabled {
            return;
        }
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let completion = source_view.completion();
            if enabled {
                completion.add_provider(&shared_words());
            } else {
                completion.remove_provider(&shared_words());
            }
            self.imp().word_completion.set(enabled);
        }
    }

    fn setup_auto_close_brackets(&self, source_view: &sourceview5::View) {
        // Weak: the view the controller is on belongs to this editor.
        let view = self.downgrade();
        let key_controller = gtk4::EventControllerKey::new();
        // Ahead of the text view's own key handling, which takes every key
        // that types (through its input method) and lets none go on.
        key_controller.set_propagation_phase(gtk4::PropagationPhase::Capture);

        key_controller.connect_key_pressed(move |_, key, _keycode, state| {
            let Some(view) = view.upgrade() else { return glib::Propagation::Proceed };
            let command = state.intersects(
                gtk4::gdk::ModifierType::CONTROL_MASK
                    | gtk4::gdk::ModifierType::ALT_MASK
                    | gtk4::gdk::ModifierType::SUPER_MASK,
            );
            // In Vim's Normal mode, brackets are motions.
            if command || !view.vim_inserting() {
                return glib::Propagation::Proceed;
            }
            if let Some(ch) = key.to_unicode() {
                // A macro plays it back by typing it, not by inserting what
                // it inserted.
                let typing = view.imp().macro_typing.replace(false);
                if view.type_bracket(ch) {
                    super::macros::record(super::macros::Step::Type { typed: ch.to_string() });
                    return glib::Propagation::Stop;
                }
                view.imp().macro_typing.set(typing);
            }
            glib::Propagation::Proceed
        });

        source_view.add_controller(key_controller);
    }

    /// Type `ch` as the brackets setting has it: an opening bracket or quote
    /// gets its closing one too, and a closing one already at the cursor is
    /// stepped over (see [`super::brackets`]). Returns whether it did either
    /// (otherwise `ch` is typed as usual).
    pub fn type_bracket(&self, ch: char) -> bool {
        use super::brackets::Typed;
        let Some(buffer) = self.text_buffer() else { return false };
        // Over a selection: the pair goes around it, or it is replaced.
        if let Some((start, end)) = buffer.selection_bounds() {
            let Some(close) = self.imp().closing.borrow().surround(ch) else { return false };
            self.surround_selection(&buffer, ch, close, start.offset(), end.offset());
            return true;
        }
        let cursor = buffer.iter_at_offset(buffer.cursor_position());
        let mut line_start = cursor;
        line_start.set_line_offset(0);
        let line_before = buffer.text(&line_start, &cursor, false);
        let after = (!cursor.is_end()).then(|| cursor.char());
        let language = self.language_id();
        match super::brackets::typed(ch, &line_before, after, language.as_deref(), &self.imp().closing.borrow()) {
            Typed::Pair(close) => self.insert_bracket_pair(ch, close),
            Typed::StepOver => self.skip_closing_bracket(),
            Typed::Plain => return false,
        }
        true
    }

    /// Record what is done here in a macro, while one is being recorded:
    /// editing keys by name, typing as the text it puts in (through an
    /// input method too). Completion does not pop up meanwhile, so the
    /// macro plays back the same.
    fn setup_macro_recording(&self, source_view: &sourceview5::View) {
        use super::macros;
        let keys = gtk4::EventControllerKey::new();
        // On the editor, in the capture phase: ahead of everything the text
        // view does with keys.
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let target = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(editor) = target.upgrade() else { return glib::Propagation::Proceed };
            let recording = macros::is_recording();
            editor.block_completion_for_macro(recording);
            let in_text = editor.source_view().is_some_and(|v| v.is_focus());
            let typing = recording && in_text && macros::key_pressed(key, state) == macros::Pressed::Typing;
            editor.imp().macro_typing.set(typing);
            glib::Propagation::Proceed
        });
        self.add_controller(keys);

        let target = self.downgrade();
        source_view.buffer().connect_insert_text(move |_, _, text| {
            let Some(editor) = target.upgrade() else { return };
            if editor.imp().macro_typing.get() {
                macros::record(macros::Step::Type { typed: text.to_string() });
            }
        });
        // Text put in other than by typing (a click to paste, a menu
        // command) is not typing.
        let target = self.downgrade();
        let focus = gtk4::EventControllerFocus::new();
        focus.connect_leave(move |_| {
            if let Some(editor) = target.upgrade() {
                editor.imp().macro_typing.set(false);
            }
        });
        source_view.add_controller(focus);
        let target = self.downgrade();
        let click = gtk4::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk4::PropagationPhase::Capture);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(editor) = target.upgrade() {
                editor.imp().macro_typing.set(false);
            }
        });
        source_view.add_controller(click);
    }

    /// Keys for every caret while there are several; the mouse adds them.
    fn setup_cursors(&self, source_view: &sourceview5::View) {
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let target = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(editor) = target.upgrade() else { return glib::Propagation::Proceed };
            if editor.vim_mode() {
                return glib::Propagation::Proceed;
            }
            if super::cursors::key_pressed(&editor, key, state) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.add_controller(keys);
        if let Some(view) = source_view.downcast_ref::<super::caret_view::CaretView>() {
            super::cursors::setup_mouse(self, view);
        }
    }

    /// Keep completion from popping up while there are several carets.
    pub(crate) fn block_completion_for_cursors(&self, block: bool) {
        if self.imp().cursors_block_completion.get() == block {
            return;
        }
        let Some(view) = self.source_view() else { return };
        let completion = sourceview5::prelude::ViewExt::completion(&view);
        if block {
            completion.block_interactive();
        } else {
            completion.unblock_interactive();
        }
        self.imp().cursors_block_completion.set(block);
    }

    /// Show `pane` beside the text, `width` wide (the preview, which goes
    /// with whichever document is in front), taking it from beside another
    /// document's if it is there.
    pub fn show_beside(&self, pane: &gtk4::Widget, width: i32) {
        let Some(paned) = self.imp().side_paned.borrow().clone() else { return };
        if paned.end_child().as_ref() == Some(pane) {
            return;
        }
        if let Some(other) = pane.parent().and_downcast::<gtk4::Paned>() {
            other.set_end_child(None::<&gtk4::Widget>);
        }
        paned.set_end_child(Some(pane));
        paned.set_resize_end_child(false);
        paned.set_shrink_end_child(false);
        // Its width, once the document has one (it may be coming forward).
        paned.add_tick_callback(move |paned, _| {
            let total = paned.width();
            if total <= 0 {
                return glib::ControlFlow::Continue;
            }
            // (Wider than the document, it takes the whole of it, as it
            // was left.)
            paned.set_position((total - width).max(0));
            glib::ControlFlow::Break
        });
    }

    /// Be told whenever the text changes (replacing whoever was told before).
    pub fn connect_text_changed(&self, f: impl Fn() + 'static) {
        self.imp().text_changed_callback.replace(Some(Box::new(f)));
    }

    /// How many edits the text has had: a different number, different text.
    pub fn edit_count(&self) -> u64 {
        self.imp().edits.get()
    }

    /// Which brackets and quotes close themselves as they are typed.
    pub fn closing(&self) -> super::brackets::Closing {
        self.imp().closing.borrow().clone()
    }

    /// Tell whoever follows the cursor that it (or the carets) changed.
    pub(crate) fn notify_cursor_moved(&self) {
        let (line, column) = self.cursor_position();
        if let Some(callback) = self.imp().cursor_callback.borrow().as_ref() {
            callback(line, column);
        }
    }

    /// Be told brief news to show (such as "No more places to add").
    pub fn connect_notice<F: Fn(&str) + 'static>(&self, callback: F) {
        self.imp().notice_callback.replace(Some(Box::new(callback)));
    }

    /// Make what `insert` puts in a paste, cleaned as pasted text is (for
    /// pastes made other than through GTK's: the middle button's, and that
    /// of several carets).
    pub(crate) fn as_paste<R>(&self, insert: impl FnOnce() -> R) -> R {
        let was = self.imp().pasting.replace(true);
        let result = insert();
        self.imp().pasting.set(was);
        result
    }

    /// Keep a draft of unsaved changes (see [`super::drafts`]): written
    /// within two seconds of a change, however long typing goes on; let go
    /// once the document is saved (or its changes undone).
    fn setup_drafts(&self, source_view: &sourceview5::View) {
        let buffer = source_view.buffer();
        let editor = self.downgrade();
        // (GTK marks the text modified after this is told of the change:
        // whether it is, the draft's writing sees.)
        buffer.connect_changed(move |_| {
            if let Some(editor) = editor.upgrade() {
                editor.draft_soon();
            }
        });
        let editor = self.downgrade();
        buffer.connect_modified_changed(move |buffer| {
            if let (Some(editor), false) = (editor.upgrade(), buffer.is_modified()) {
                editor.forget_draft();
            }
        });
    }

    fn draft_soon(&self) {
        if self.imp().draft_timer.borrow().is_some() || !super::drafts::keeping() {
            return;
        }
        let editor = self.downgrade();
        let timer = glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
            if let Some(editor) = editor.upgrade() {
                editor.imp().draft_timer.replace(None);
                editor.write_draft();
            }
        });
        self.imp().draft_timer.replace(Some(timer));
    }

    /// Write the draft of the unsaved changes now. Whether nothing is left
    /// to lose: the draft is written, or there was nothing to keep.
    pub fn write_draft(&self) -> bool {
        if let Some(timer) = self.imp().draft_timer.take() {
            timer.remove();
        }
        if !self.is_modified() {
            return true;
        }
        let id = self.imp().draft_id.borrow_mut().get_or_insert_with(super::drafts::new_id).clone();
        let draft = super::drafts::Draft {
            id,
            path: self.file_path(),
            language: self.language_id(),
            text: self.text(),
            cursor: self.text_buffer().map(|b| b.cursor_position()).unwrap_or(0),
            written: super::drafts::now(),
            base: self.imp().disk_state.get().map(|state| state.hash),
        };
        match super::drafts::save(&draft) {
            Ok(()) => super::drafts::keeping(),
            Err(e) => {
                log::warn!("Could not keep a draft of unsaved changes: {}", e);
                false
            }
        }
    }

    /// Let the draft go: the changes are saved, or the user let them go.
    pub fn forget_draft(&self) {
        if let Some(timer) = self.imp().draft_timer.take() {
            timer.remove();
        }
        if let Some(id) = self.imp().draft_id.take() {
            super::drafts::remove(&id);
        }
    }

    /// Give back the unsaved changes of `draft` (left by indiEdit's last run),
    /// still unsaved, and keep its draft as this document's.
    pub fn restore_draft(&self, draft: &super::drafts::Draft) {
        let Some(buffer) = self.text_buffer() else { return };
        if let Some(language) = draft.language.as_deref() {
            if self.language_id().as_deref() != Some(language) {
                self.choose_language(Some(language));
            }
        }
        self.imp().draft_id.replace(Some(draft.id.clone()));
        // (Not with set_text, which is for what can't be undone.)
        buffer.begin_user_action();
        buffer.delete(&mut buffer.start_iter(), &mut buffer.end_iter());
        buffer.insert(&mut buffer.start_iter(), &draft.text);
        buffer.end_user_action();
        buffer.set_modified(true);
        buffer.place_cursor(&buffer.iter_at_offset(draft.cursor));
        if let Some(view) = self.source_view() {
            view.scroll_to_mark(&buffer.get_insert(), 0.1, false, 0.0, 0.0);
        }
        // The file was changed by another program after the changes were
        // made (a git pull before the restart): those changes were made to
        // the file as it was, so say so, as for any change on disk, and
        // keep auto-save from writing over the other program's version.
        if let (Some(base), Some(now)) = (draft.base, self.imp().disk_state.get()) {
            if now.hash != base {
                self.imp().disk_state.set(Some(DiskState { stamp: None, hash: base }));
                self.check_disk();
            }
        }
    }

    /// Say `text` in the status bar.
    pub(crate) fn notice(&self, text: &str) {
        self.notice_for_cursors(text);
    }

    /// Pasted text loses the invisible characters at the start of its lines
    /// (copied with text from email and web pages), where they mean nothing
    /// and stop a line being read as Markdown: a "> quote" whose ">" follows
    /// a zero-width space is no quote. Part of the paste, as one undo.
    fn setup_paste_cleaning(&self, source_view: &sourceview5::View) {
        let editor = self.downgrade();
        source_view.connect_paste_clipboard(move |_| {
            if let Some(editor) = editor.upgrade() {
                editor.imp().pasting.set(true);
            }
        });
        let buffer = source_view.buffer();
        let editor = self.downgrade();
        buffer.connect_paste_done(move |buffer, _| {
            if let Some(editor) = editor.upgrade() {
                editor.imp().pasting.set(false);
            }
            // Up and Down go on from where the paste left the cursor. The
            // view keeps the column they go to from before the paste (typing
            // resets it; pasting doesn't), and resets it when the cursor is
            // put somewhere: here, where it is.
            let insert = buffer.iter_at_mark(&buffer.get_insert());
            let bound = buffer.iter_at_mark(&buffer.selection_bound());
            buffer.select_range(&insert, &bound);
        });
        let editor = self.downgrade();
        buffer.connect_insert_text(move |buffer, location, text| {
            let Some(editor) = editor.upgrade() else { return };
            if !editor.imp().pasting.get() {
                return;
            }
            let (cleaned, removed) = super::transforms::trim_invisible_line_starts(text, location.starts_line());
            if removed == 0 {
                return;
            }
            // The cleaned text goes in instead, where the pasted text would
            // have, and the place given is moved past it, as GTK's own
            // insertion would.
            buffer.stop_signal_emission_by_name("insert-text");
            let mut at = *location;
            buffer.insert(&mut at, &cleaned);
            *location = at;
            editor.notice(&if removed == 1 {
                "Left out an invisible character from the start of a pasted line".to_string()
            } else {
                format!("Left out {removed} invisible characters from the starts of pasted lines")
            });
        });
    }

    pub(crate) fn notice_for_cursors(&self, text: &str) {
        if let Some(callback) = self.imp().notice_callback.borrow().as_ref() {
            callback(text);
        }
    }

    /// How many carets the document has.
    pub fn cursor_count(&self) -> usize {
        super::cursors::count(self)
    }

    /// Keep completion from popping up while a macro is recorded.
    fn block_completion_for_macro(&self, block: bool) {
        if self.imp().macro_blocks_completion.get() == block {
            return;
        }
        let Some(view) = self.source_view() else { return };
        let completion = sourceview5::prelude::ViewExt::completion(&view);
        if block {
            completion.block_interactive();
        } else {
            completion.unblock_interactive();
        }
        self.imp().macro_blocks_completion.set(block);
    }

    /// Put `open` before the text from `start` to `end` and `close` after it,
    /// keeping that text selected (as it was, from either end), so another
    /// pair can go around it.
    fn surround_selection(&self, buffer: &gtk4::TextBuffer, open: char, close: char, start: i32, end: i32) {
        let backwards = buffer.cursor_position() == start;
        buffer.begin_user_action();
        buffer.insert(&mut buffer.iter_at_offset(end), &close.to_string());
        buffer.insert(&mut buffer.iter_at_offset(start), &open.to_string());
        let (inner_start, inner_end) = (buffer.iter_at_offset(start + 1), buffer.iter_at_offset(end + 1));
        if backwards {
            buffer.select_range(&inner_start, &inner_end);
        } else {
            buffer.select_range(&inner_end, &inner_start);
        }
        buffer.end_user_action();
    }

    fn insert_bracket_pair(&self, open: char, close: char) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            buffer.begin_user_action();

            let mut insert_iter = buffer.iter_at_offset(buffer.cursor_position());
            buffer.insert(&mut insert_iter, &format!("{}{}", open, close));

            // Move cursor between the brackets
            let cursor_pos = buffer.cursor_position();
            let new_iter = buffer.iter_at_offset(cursor_pos - 1);
            buffer.place_cursor(&new_iter);

            buffer.end_user_action();
        }
    }

    fn skip_closing_bracket(&self) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let cursor_pos = buffer.cursor_position();
            let new_iter = buffer.iter_at_offset(cursor_pos + 1);
            buffer.place_cursor(&new_iter);
        }
    }

    fn connect_buffer_signals(&self) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            // GTK tracks whether the text differs from what was last loaded or
            // saved; follow its flag rather than re-deriving it on every edit.
            // Weak references: the buffer belongs to this editor, and a strong
            // one would keep a closed tab's editor, and its text, alive.
            let view = self.downgrade();
            source_view.buffer().connect_modified_changed(move |_| {
                if let Some(view) = view.upgrade() {
                    view.on_modified_changed();
                }
            });

            let view = self.downgrade();
            source_view.buffer().connect_notify_local(
                Some("cursor-position"),
                move |_, _| {
                    if let Some(view) = view.upgrade() {
                        view.on_cursor_moved();
                    }
                },
            );

            // Counts edits, to tell whether the user has typed since a moment
            // of interest (see `check_disk`).
            let view = self.downgrade();
            source_view.buffer().connect_changed(move |_| {
                if let Some(view) = view.upgrade() {
                    view.imp().edits.set(view.imp().edits.get() + 1);
                    if let Some(callback) = view.imp().text_changed_callback.borrow().as_ref() {
                        callback();
                    }
                }
            });
        }
    }

    fn on_modified_changed(&self) {
        let is_modified = self.is_modified();
        if let Some(callback) = self.imp().modified_callback.borrow().as_ref() {
            callback(is_modified);
        }
    }

    fn on_cursor_moved(&self) {
        if let Some(callback) = self.imp().cursor_callback.borrow().as_ref() {
            let (line, col) = self.cursor_position();
            callback(line, col);
        }
    }

    /// Open `path`, detecting its encoding and line endings.
    pub fn load_file(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let (bytes, disk_state) = disk::read(path)?;
        let decoded = codec::decode(&bytes, None)?;
        self.replace_text(&decoded.text)?;

        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            if let Some(sv_buffer) = buffer.downcast_ref::<sourceview5::Buffer>() {
                let lang_manager = sourceview5::LanguageManager::default();

                let content_type = gio::content_type_guess(
                    Some(path.to_string_lossy().as_ref()),
                    &[],
                );

                if let Some(language) = lang_manager
                    .guess_language(Some(path), Some(content_type.0.as_str()))
                {
                    sv_buffer.set_language(Some(&language));
                    self.imp().language_name.replace(language.name().to_string());
                }

                sv_buffer.set_highlight_syntax(true);
            }

            buffer.place_cursor(&buffer.start_iter());
        }

        self.imp().forced_encoding.set(None);
        self.finish_load(path, &decoded, disk_state);
        Ok(())
    }

    /// Read this document's file again, decoding it as `encoding`: the fix
    /// when detection guessed wrong. Unsaved changes are discarded, so ask
    /// first. The cursor stays on the same line.
    pub fn reload_with_encoding(
        &self,
        encoding: &'static encoding_rs::Encoding,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let path = self.saved_path()?;
        let (bytes, disk_state) = disk::read(&path)?;
        let decoded = codec::decode(&bytes, Some(encoding))?;
        let line = self.cursor_position().0;
        self.keeping_bookmarks(|| self.replace_text(&decoded.text))?;
        self.place_cursor_on_line(line);
        self.imp().forced_encoding.set(Some(encoding));
        self.finish_load(&path, &decoded, disk_state);
        Ok(())
    }

    /// Read this document's file again, replacing the text as one step that
    /// Undo reverses, so unsaved changes it discards can be brought back.
    /// The cursor stays on the same line.
    pub fn reload(&self) -> Result<(), Box<dyn std::error::Error>> {
        let path = self.saved_path()?;
        let (bytes, disk_state) = disk::read(&path)?;
        self.reload_from(&path, &bytes, disk_state)
    }

    fn reload_from(
        &self,
        path: &Path,
        bytes: &[u8],
        disk_state: DiskState,
    ) -> Result<(), Box<dyn std::error::Error>> {
        // Keep an encoding the user chose; otherwise detect afresh, as the
        // other program may have written a different one.
        let decoded = codec::decode(bytes, self.imp().forced_encoding.get())?;
        let line = self.cursor_position().0;
        let scroll = self.imp().scrolled_window.borrow().as_ref().map(|s| s.vadjustment().value());

        if let Some(buffer) = self.imp().source_view.borrow().as_ref().map(|v| v.buffer()) {
            self.keeping_bookmarks(|| {
                buffer.begin_user_action();
                buffer.delete(&mut buffer.start_iter(), &mut buffer.end_iter());
                buffer.insert(&mut buffer.start_iter(), &decoded.text);
                buffer.end_user_action();
            });
        }
        self.place_cursor_on_line(line);
        if let (Some(value), Some(scrolled)) = (scroll, self.imp().scrolled_window.borrow().as_ref()) {
            scrolled.vadjustment().set_value(value);
        }
        self.finish_load(path, &decoded, disk_state);
        Ok(())
    }

    fn saved_path(&self) -> Result<std::path::PathBuf, String> {
        self.imp()
            .file_path
            .borrow()
            .clone()
            .ok_or_else(|| "This document has not been saved to a file yet.".to_string())
    }

    /// Put `text` in the buffer, replacing everything, as a step that cannot
    /// be undone. Checks that all of it arrived: GTK silently drops text it
    /// cannot hold, and an editor showing half a file would save half a file.
    fn replace_text(&self, text: &str) -> Result<(), String> {
        let borrow = self.imp().source_view.borrow();
        let Some(source_view) = borrow.as_ref() else { return Ok(()) };
        let buffer = source_view.buffer();
        buffer.set_text(text);
        if buffer.char_count() as usize != text.chars().count() {
            buffer.set_text("");
            return Err("The file could not be loaded completely, so it was not opened.".into());
        }
        Ok(())
    }

    fn place_cursor_on_line(&self, line: i32) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let target = (line - 1).clamp(0, (buffer.line_count() - 1).max(0));
            if let Some(iter) = buffer.iter_at_line(target) {
                buffer.place_cursor(&iter);
            }
        }
    }

    /// Record what was just read from `path`, and warn if saving it back
    /// unchanged would not reproduce the file.
    fn finish_load(&self, path: &Path, decoded: &codec::Decoded, disk_state: DiskState) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            // Replacing the text marks the buffer modified, but it now matches
            // what is on disk.
            source_view.buffer().set_modified(false);
        }
        self.imp().file_path.replace(Some(path.to_path_buf()));
        self.imp().format.set(decoded.format);
        self.imp().inexact.set(decoded.inexact);
        self.imp().disk_state.set(Some(disk_state));
        self.imp().deleted_at.set(None);
        self.watch(path);

        // Problems a build found in the text that was here no longer apply.
        self.show_build_problems(&[]);
        self.imp().detected_indent.set(indent::detect(&decoded.text));
        self.imp().project.set(editorconfig::for_file(path));
        if decoded.text.is_empty() {
            // Nothing in the file says how it should be written yet.
            self.adopt_project_format();
        }
        self.apply_style();

        let encoding = decoded.format.encoding_label();
        let warning = match decoded.inexact {
            None => None,
            Some(Inexact::MixedLineEndings) => Some(format!(
                "This file mixes line endings. Saving will make them all {}; to use a different \
                 ending, choose one from Document \u{25b8} Line Endings.",
                decoded.format.line_ending.label()
            )),
            Some(Inexact::InvalidBytes) => Some(format!(
                "Parts of this file could not be read as {} and are shown as \u{FFFD}. If the text \
                 looks wrong, choose its encoding from Document \u{25b8} Reopen with Encoding.",
                encoding
            )),
            Some(Inexact::NotRoundTrip) => Some(format!(
                "Some characters in this file are stored in an unusual form of {}, so saving it \
                 will change those bytes.",
                encoding
            )),
        };
        match warning {
            Some(message) => self.show_banner(&message, vec![dismiss_action()]),
            None => self.hide_banner(),
        }
        self.notify_format_changed();
        self.git_refresh();
    }

    /// Save to `path` in the document's format. A failure part way through
    /// leaves the file as it was (see `safe_write`).
    pub fn save_file(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let current = self.imp().file_path.borrow().clone();
        if current.as_deref() != Some(path) {
            // The new location may have its own .editorconfig settings, and
            // a document saved for the first time takes its line ending and
            // encoding from them.
            self.imp().project.set(editorconfig::for_file(path));
            if current.is_none() {
                self.adopt_project_format();
            }
            self.apply_style();
        }
        self.apply_save_rules();
        let bytes = codec::encode(&self.text(), &self.format())?;
        // In one step: a failure part way leaves the file as it was.
        super::safe_write::write(path, &bytes)?;

        self.imp().file_path.replace(Some(path.to_path_buf()));
        // The file now holds exactly what was saved.
        self.imp().inexact.set(None);
        self.imp().disk_state.set(Some(DiskState::written(path, &bytes)));
        self.imp().deleted_at.set(None);
        self.watch(path);
        self.hide_banner();
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            source_view.buffer().set_modified(false);
        }
        // Its language server follows it under its (possibly new) name, and
        // some servers check a file again only when it is saved.
        let servers = crate::lsp::manager();
        servers.attach(self);
        servers.saved(self);
        self.git_refresh();
        // A macros file that cannot be read is reported.
        if super::macros::library_path() == path {
            match super::macros::Library::load(path) {
                Ok(_) => self.hide_banner(),
                Err(e) => self.show_banner(&format!("These macros cannot be read: {}", e), vec![dismiss_action()]),
            }
        }
        // Saving the snippets file puts the changes to use.
        if super::snippet_view::library_path() == path {
            match super::snippet_view::reload() {
                Ok(_) => self.hide_banner(),
                Err(e) => self.show_banner(&format!("These snippets were not put to use: {}", e), vec![dismiss_action()]),
            }
        }
        Ok(())
    }

    /// Whether another program has changed the file since it was opened or
    /// last saved (or since the user chose to keep their version). Saving now
    /// would overwrite that program's changes.
    pub fn changed_on_disk(&self) -> bool {
        let (Some(path), Some(known)) = (self.imp().file_path.borrow().clone(), self.imp().disk_state.get())
        else {
            return false;
        };
        matches!(disk::compare(&path, &known), disk::Change::Modified(..))
    }

    /// Say `message` in the banner above the document, with an OK button.
    pub fn show_message_banner(&self, message: &str) {
        self.show_banner(message, vec![dismiss_action()]);
    }

    /// Say that `server` waits for `root` to be trusted, offering to trust
    /// it (see `config::trust`).
    pub fn offer_folder_trust(&self, root: &Path, server: &str) {
        let trust = root.to_path_buf();
        let decline = root.to_path_buf();
        self.show_banner(
            &format!(
                "{server} isn't started for {}, because it can run code from the folder. Trust the folder if you know where it came from.",
                root.display()
            ),
            vec![
                ("Trust Folder".to_string(), Box::new(move |_: &EditorView| crate::lsp::manager().trust_folder(&trust))),
                ("Not Now".to_string(), Box::new(move |_: &EditorView| crate::lsp::manager().decline_folder(&decline))),
            ],
        );
    }

    /// Whether the document's file has gone since it was opened or saved
    /// (deleted, or moved away by another program). Saving now would bring
    /// it back.
    pub fn missing_on_disk(&self) -> bool {
        let (Some(path), Some(known)) = (self.imp().file_path.borrow().clone(), self.imp().disk_state.get())
        else {
            return false;
        };
        self.imp().deleted_at.get().is_some() || matches!(disk::compare(&path, &known), disk::Change::Missing)
    }

    /// Look for changes to the file on disk and respond to them: reload a
    /// document without unsaved changes; offer a choice for one with them;
    /// and flag a file that has disappeared. Runs when the file monitor
    /// reports activity and when the window regains focus.
    pub fn check_disk(&self) {
        let (Some(path), Some(known)) = (self.imp().file_path.borrow().clone(), self.imp().disk_state.get())
        else {
            return;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string());

        let (bytes, current) = match disk::compare(&path, &known) {
            disk::Change::Unchanged(current) => {
                self.imp().disk_state.set(Some(current));
                if self.imp().deleted_at.get().is_some() {
                    // The file is back as it was, such as after a checkout of
                    // another branch and back.
                    self.recover_from_deletion();
                }
                return;
            }
            disk::Change::Missing => {
                if self.imp().deleted_at.get().is_none() {
                    self.imp().deleted_at.set(Some((self.is_modified(), self.imp().edits.get())));
                    // Keep the file known as it was, so that when it comes
                    // back the same, nothing needs saying.
                    self.mark_modified();
                    self.show_banner(
                        &format!(
                            "\u{201c}{}\u{201d} was deleted or moved by another program. \
                             Save to keep this document.",
                            name
                        ),
                        vec![dismiss_action()],
                    );
                }
                return;
            }
            disk::Change::Modified(bytes, current) => (bytes, current),
        };

        let untouched_since_deletion = self.recover_from_deletion();
        if !self.is_modified() || untouched_since_deletion {
            // Nothing of the user's to lose: show the new version.
            if let Err(e) = self.reload_from(&path, &bytes, current) {
                log::warn!("Could not reload {:?}: {}", path, e);
            }
            return;
        }

        self.show_banner(
            &format!(
                "\u{201c}{}\u{201d} was changed by another program. Reload to see its version \
                 (Undo brings yours back), or keep yours and overwrite it when you save.",
                name
            ),
            vec![
                (
                    "Reload".to_string(),
                    Box::new(|editor: &EditorView| {
                        if let Err(e) = editor.reload() {
                            log::warn!("Could not reload: {}", e);
                        }
                    }),
                ),
                (
                    "Keep Mine".to_string(),
                    Box::new(|editor: &EditorView| editor.keep_my_version()),
                ),
            ],
        );
    }

    /// Accept the file as it now is on disk without loading it, so the next
    /// save overwrites it without asking.
    pub fn keep_my_version(&self) {
        if let Some(path) = self.imp().file_path.borrow().clone() {
            if let Ok((_, state)) = disk::read(&path) {
                self.imp().disk_state.set(Some(state));
            }
        }
        self.hide_banner();
    }

    /// After the file reappears, undo what noticing its deletion did. Returns
    /// whether the document had no unsaved changes when the file disappeared
    /// and none since, in which case it is safe to treat as unmodified.
    fn recover_from_deletion(&self) -> bool {
        let Some((was_modified, edits)) = self.imp().deleted_at.take() else {
            return false;
        };
        self.hide_banner();
        let untouched = !was_modified && self.imp().edits.get() == edits;
        if untouched {
            if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
                source_view.buffer().set_modified(false);
            }
        }
        untouched
    }

    /// Watch `path` for changes by other programs. File monitors report in
    /// bursts while a file is written, so checks wait for a short lull.
    fn watch(&self, path: &Path) {
        if self.imp().monitor.borrow().as_ref().map(|(p, _)| p.as_path()) == Some(path) {
            return;
        }
        let monitor = match gio::File::for_path(path)
            .monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        {
            Ok(monitor) => monitor,
            Err(e) => {
                // The focus check still catches changes, just later.
                log::warn!("Cannot watch {:?} for changes: {}", path, e);
                self.imp().monitor.replace(None);
                return;
            }
        };
        let editor = self.downgrade();
        monitor.connect_changed(move |_, _, _, _| {
            if let Some(editor) = editor.upgrade() {
                editor.schedule_disk_check();
            }
        });
        if let Some((_, old)) = self.imp().monitor.replace(Some((path.to_path_buf(), monitor))) {
            old.cancel();
        }
    }

    fn schedule_disk_check(&self) {
        const SETTLE: std::time::Duration = std::time::Duration::from_millis(150);
        if let Some(pending) = self.imp().disk_check.take() {
            pending.remove();
        }
        let editor = self.downgrade();
        let source = glib::timeout_add_local_once(SETTLE, move || {
            if let Some(editor) = editor.upgrade() {
                editor.imp().disk_check.replace(None);
                editor.check_disk();
            }
        });
        self.imp().disk_check.replace(Some(source));
    }

    /// How the document will be written: encoding, byte order mark, and line
    /// endings. New documents are UTF-8 with LF.
    pub fn format(&self) -> FileFormat {
        self.imp().format.get()
    }

    /// Choose the line ending to save with. Counts as an unsaved change.
    pub fn set_line_ending(&self, ending: LineEnding) {
        let mut format = self.format();
        if format.line_ending == ending {
            return;
        }
        format.line_ending = ending;
        self.imp().format.set(format);
        self.mark_modified();
        self.notify_format_changed();
    }

    /// Choose the encoding to save with. Counts as an unsaved change. Refused,
    /// with the first offending character, if the encoding cannot represent
    /// the document.
    pub fn set_encoding(&self, choice: &EncodingChoice) -> Result<(), codec::EncodeError> {
        let mut format = self.format();
        if format.encoding == choice.encoding && format.bom == choice.bom {
            return Ok(());
        }
        format.encoding = choice.encoding;
        format.bom = choice.bom;
        codec::encode(&self.text(), &format)?;
        self.imp().format.set(format);
        self.mark_modified();
        self.notify_format_changed();
        Ok(())
    }

    /// Why saving would change parts of the file the user has not edited, if
    /// it would: the file had bytes that could not be read in its encoding.
    pub fn save_risk(&self) -> Option<String> {
        let encoding = self.format().encoding_label();
        match self.imp().inexact.get()? {
            Inexact::MixedLineEndings => None,
            Inexact::InvalidBytes => Some(format!(
                "Parts of this file could not be read as {} and are shown as \u{FFFD}. Saving \
                 writes that character in place of the original bytes.",
                encoding
            )),
            Inexact::NotRoundTrip => Some(format!(
                "Some characters in this file are stored in an unusual form of {}, and saving \
                 writes them in the standard form.",
                encoding
            )),
        }
    }

    fn mark_modified(&self) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            source_view.buffer().set_modified(true);
        }
    }

    /// Be told when the encoding or line ending changes, for the status bar.
    pub fn connect_format_changed<F: Fn() + 'static>(&self, callback: F) {
        self.imp().format_callback.replace(Some(Box::new(callback)));
    }

    fn notify_format_changed(&self) {
        if let Some(callback) = self.imp().format_callback.borrow().as_ref() {
            callback();
        }
    }

    fn build_banner(&self) -> gtk4::Revealer {
        install_banner_style();

        let label = gtk4::Label::new(None);
        label.set_wrap(true);
        label.set_xalign(0.0);
        label.set_hexpand(true);

        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        buttons.set_valign(gtk4::Align::Center);

        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        bar.add_css_class("indiedit-banner");
        bar.append(&gtk4::Image::from_icon_name("dialog-warning-symbolic"));
        bar.append(&label);
        bar.append(&buttons);

        let revealer = gtk4::Revealer::new();
        revealer.set_transition_type(gtk4::RevealerTransitionType::SlideDown);
        revealer.set_child(Some(&bar));

        self.imp().banner.replace(Some(imp::Banner { revealer: revealer.clone(), label, buttons }));
        revealer
    }

    /// Show a notice above the text with a button for each action, replacing
    /// any notice already showing.
    pub fn show_banner(&self, message: &str, actions: Vec<BannerAction>) {
        let borrow = self.imp().banner.borrow();
        let Some(banner) = borrow.as_ref() else { return };
        banner.label.set_text(message);
        while let Some(child) = banner.buttons.first_child() {
            banner.buttons.remove(&child);
        }
        for (label, action) in actions {
            let button = gtk4::Button::with_label(&label);
            let editor = self.downgrade();
            button.connect_clicked(move |_| {
                if let Some(editor) = editor.upgrade() {
                    action(&editor);
                }
            });
            banner.buttons.append(&button);
        }
        banner.revealer.set_reveal_child(true);
    }

    pub fn hide_banner(&self) {
        if let Some(banner) = self.imp().banner.borrow().as_ref() {
            banner.revealer.set_reveal_child(false);
        }
    }

    /// The notice showing above the text, if any.
    #[cfg(test)]
    pub(crate) fn banner_text(&self) -> Option<String> {
        let borrow = self.imp().banner.borrow();
        let banner = borrow.as_ref()?;
        banner.revealer.reveals_child().then(|| banner.label.text().to_string())
    }

    /// The banner's buttons, for tests to press.
    #[cfg(test)]
    pub(crate) fn banner_buttons(&self) -> Vec<gtk4::Button> {
        let mut buttons = Vec::new();
        if let Some(banner) = self.imp().banner.borrow().as_ref() {
            let mut child = banner.buttons.first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                if let Ok(button) = widget.downcast::<gtk4::Button>() {
                    buttons.push(button);
                }
            }
        }
        buttons
    }

    pub fn is_modified(&self) -> bool {
        self.imp().source_view.borrow()
            .as_ref()
            .map(|v| v.buffer().is_modified())
            .unwrap_or(false)
    }

    pub fn text(&self) -> String {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            buffer.text(&buffer.start_iter(), &buffer.end_iter(), true).to_string()
        } else {
            String::new()
        }
    }

    pub fn cursor_position(&self) -> (i32, i32) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let cursor = buffer.cursor_position();
            let iter = buffer.iter_at_offset(cursor);
            let line = iter.line() + 1;
            let col = iter.line_offset() + 1;
            return (line, col);
        }
        (1, 1)
    }

    pub fn selection_info(&self) -> (usize, usize) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            if let Some((start, end)) = buffer.selection_bounds() {
                let start_line = start.line();
                let end_line = end.line();
                let lines = (end_line - start_line + 1) as usize;
                let chars = (end.offset() - start.offset()) as usize;
                return (lines, chars);
            }
        }
        (0, 0)
    }

    pub fn language_name(&self) -> String {
        self.imp().language_name.borrow().clone()
    }

    pub(crate) fn source_view(&self) -> Option<sourceview5::View> {
        self.imp().source_view.borrow().clone()
    }

    pub fn goto_line(&self, line: i32) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let line_count = buffer.line_count();
            let target_line = (line - 1).clamp(0, line_count - 1);
            let iter = buffer.iter_at_line(target_line);
            if let Some(iter) = iter {
                buffer.place_cursor(&iter);
                scroll_to_cursor_when_ready(source_view);
            }
        }
    }

    pub fn update_font(&self, settings: &Settings) {
        if let Some(css_provider) = self.imp().css_provider.borrow().as_ref() {
            let font_family = settings.font_family.replace("'", "\\'");
            let css = format!(
                "textview {{ font-family: '{}'; font-size: {}pt; }}",
                font_family, settings.font_size
            );
            css_provider.load_from_string(&css);
        }
        self.imp().font_size.set(settings.font_size);
        if self.imp().focus_mode.get() {
            self.apply_focus_look();
        }
    }

    /// Focus mode, for writing: the text alone, in a column of comfortable
    /// width (about seventy characters) in the middle, in the desktop's
    /// own font with room between the lines, wrapped at words; no line
    /// numbers or anything else beside it (minimap, margin line), and the
    /// line the cursor is on not highlighted. `on` false: the document as
    /// before, as the preferences have it.
    pub fn set_focus_mode(&self, on: bool) {
        let imp = self.imp();
        if imp.focus_mode.get() == on {
            return;
        }
        let Some(view) = imp.source_view.borrow().clone() else { return };
        imp.focus_mode.set(on);
        if on {
            imp.focus_saved.set(Some(FocusSaved::of(self, &view)));
            let provider = gtk4::CssProvider::new();
            #[allow(deprecated)]
            view.style_context().add_provider(&provider, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
            imp.focus_css.replace(Some(provider));
            if !imp.focus_follows_width.get() {
                // The column stays in the middle as the window's width changes.
                imp.focus_follows_width.set(true);
                let editor = self.downgrade();
                view.hadjustment().unwrap().connect_page_size_notify(move |_| {
                    let Some(editor) = editor.upgrade() else { return };
                    if editor.imp().focus_mode.get() {
                        // Not while the view is being laid out.
                        glib::idle_add_local_once(move || editor.place_focus_column());
                    }
                });
            }
            self.apply_focus_look();
        } else {
            if let Some(provider) = imp.focus_css.take() {
                #[allow(deprecated)]
                view.style_context().remove_provider(&provider);
            }
            if let Some(saved) = imp.focus_saved.take() {
                saved.restore(self, &view);
            }
            // The margin line, if the document has one.
            self.apply_style();
        }
    }

    /// Whether focus mode is on.
    pub fn focus_mode(&self) -> bool {
        self.imp().focus_mode.get()
    }

    /// The font focus mode writes in: the desktop's, as large as the
    /// editor's.
    fn focus_font(&self) -> pango::FontDescription {
        let desktop = gtk4::Settings::default()
            .and_then(|s| s.gtk_font_name())
            .map(|name| pango::FontDescription::from_string(&name))
            .and_then(|font| font.family())
            .map(|family| family.to_string())
            .filter(|family| !family.is_empty())
            .unwrap_or_else(|| "Sans".to_string());
        let mut font = pango::FontDescription::new();
        font.set_family(&desktop);
        font.set_size(self.imp().font_size.get().max(1) as i32 * pango::SCALE);
        font
    }

    fn apply_focus_look(&self) {
        let imp = self.imp();
        let Some(view) = imp.source_view.borrow().clone() else { return };
        let font = self.focus_font();
        if let Some(provider) = imp.focus_css.borrow().as_ref() {
            let family = font.family().unwrap_or_default().replace('\'', "\\'");
            provider.load_from_string(&format!(
                "textview {{ font-family: '{}'; font-size: {}pt; }}",
                family,
                font.size() / pango::SCALE
            ));
        }
        view.set_wrap_mode(gtk4::WrapMode::Word);
        view.set_highlight_current_line(false);
        view.set_show_right_margin(false);
        sourceview5::prelude::ViewExt::gutter(&view, gtk4::TextWindowType::Left).set_visible(false);
        if let Some(minimap) = imp.minimap.borrow().as_ref() {
            minimap.set_visible(false);
        }
        // Lines a third as far apart again as the font has them, about.
        let line = self.focus_line_height(&view, &font);
        let gap = (line / 3).max(2);
        view.set_pixels_above_lines(0);
        view.set_pixels_below_lines(gap);
        view.set_pixels_inside_wrap(gap);
        view.set_top_margin(line * 2);
        view.set_bottom_margin(line * 2);
        self.place_focus_column();
    }

    /// A line's height in `font`, in pixels.
    fn focus_line_height(&self, view: &sourceview5::View, font: &pango::FontDescription) -> i32 {
        let layout = view.create_pango_layout(Some("Ag"));
        layout.set_font_description(Some(font));
        layout.pixel_size().1.max(1)
    }

    /// How wide focus mode's column is: seventy characters of prose.
    fn focus_column_width(&self, view: &sourceview5::View) -> i32 {
        const PROSE: &str = "A line of ordinary prose, written to measure how wide seventy characters are. ";
        let sample: String = PROSE.chars().cycle().take(70).collect();
        let layout = view.create_pango_layout(Some(&sample));
        layout.set_font_description(Some(&self.focus_font()));
        layout.pixel_size().0
    }

    /// Put focus mode's column in the middle of the view, as wide as it can
    /// be up to its width.
    fn place_focus_column(&self) {
        let Some(view) = self.imp().source_view.borrow().clone() else { return };
        if !self.imp().focus_mode.get() {
            return;
        }
        let width = view.hadjustment().map(|a| a.page_size() as i32).unwrap_or(0).max(view.width());
        if width <= 0 {
            return;
        }
        let side = ((width - self.focus_column_width(&view)) / 2).max(FOCUS_LEAST_MARGIN);
        if view.left_margin() != side {
            view.set_left_margin(side);
        }
        if view.right_margin() != side {
            view.set_right_margin(side);
        }
    }

    /// The margins either side of focus mode's column, for tests.
    #[cfg(test)]
    pub(crate) fn focus_margins(&self) -> (i32, i32, i32) {
        let view = self.imp().source_view.borrow().clone().unwrap();
        (view.left_margin(), view.right_margin(), view.width())
    }

    pub fn update_settings(&self, settings: &Settings) {
        // In focus mode, the settings are put in place under it.
        let focused = self.focus_mode();
        self.set_focus_mode(false);
        if let Some(git) = self.git() {
            git.set_enabled(settings.git_changes);
        }
        self.imp().snippets_on.set(settings.snippets);
        self.imp().closing.replace(super::brackets::Closing::from_settings(settings));
        if let Some(spelling) = self.imp().spelling.borrow().clone() {
            spelling.set_language(&settings.spell_language);
            spelling.set_enabled(settings.spell_check);
        }
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            // Word wrap
            if settings.word_wrap {
                source_view.set_wrap_mode(gtk4::WrapMode::Word);
            } else {
                source_view.set_wrap_mode(gtk4::WrapMode::None);
            }

            // Line numbers
            source_view.set_show_line_numbers(settings.show_line_numbers);

            // Highlight current line
            source_view.set_highlight_current_line(settings.highlight_current_line);

            source_view.set_auto_indent(settings.auto_indent);

            // Bracket matching
            if let Some(buffer) = source_view.buffer().downcast_ref::<sourceview5::Buffer>() {
                buffer.set_highlight_matching_brackets(settings.bracket_matching);
            }

            // Color scheme
            let scheme_manager = sourceview5::StyleSchemeManager::default();
            if let Some(scheme) = scheme_manager.scheme(&settings.color_scheme) {
                if let Some(buffer) = source_view.buffer().downcast_ref::<sourceview5::Buffer>() {
                    buffer.set_style_scheme(Some(&scheme));
                }
            }
        }

        // Minimap visibility
        if let Some(minimap) = self.imp().minimap.borrow().as_ref() {
            minimap.set_visible(settings.show_minimap);
        }

        self.set_word_completion(settings.word_completion);

        // Tab width, spaces or tabs, and right margin, under any per-file
        // settings.
        self.imp().style_prefs.set(StylePrefs::from(settings));
        self.apply_style();
        self.set_vim_mode(settings.vim_mode);

        // Update font
        self.update_font(settings);
        self.set_focus_mode(focused);
    }

    pub fn connect_modified_changed<F: Fn(bool) + 'static>(&self, callback: F) {
        self.imp().modified_callback.replace(Some(Box::new(callback)));
    }

    pub fn connect_cursor_moved<F: Fn(i32, i32) + 'static>(&self, callback: F) {
        self.imp().cursor_callback.replace(Some(Box::new(callback)));
    }

    pub fn set_text(&self, text: &str) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            source_view.buffer().set_text(text);
        }
    }

    pub fn get_text(&self) -> String {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            buffer.text(&buffer.start_iter(), &buffer.end_iter(), true).to_string()
        } else {
            String::new()
        }
    }

    /// Search for `query` from now on (as find next and previous do), and go
    /// to its first match from the cursor, as one types it.
    pub fn find_text(&self, query: &str, case_sensitive: bool, use_regex: bool, whole_word: bool) {
        self.set_search(query, case_sensitive, use_regex, whole_word);
        // From the start of the selection, so a match already selected (as
        // the query grows) stays.
        let Some(buffer) = self.text_buffer() else { return };
        let from = buffer.selection_bounds().map(|(start, _)| start).unwrap_or_else(|| buffer.iter_at_offset(buffer.cursor_position()));
        self.go_to_match(true, &from);
    }

    /// Search for `query` from now on, highlighting it, without moving.
    pub fn set_search(&self, query: &str, case_sensitive: bool, use_regex: bool, whole_word: bool) {
        let Some(buffer) = self.source_buffer() else { return };
        let search_settings = sourceview5::SearchSettings::new();
        search_settings.set_case_sensitive(case_sensitive);
        search_settings.set_regex_enabled(use_regex);
        search_settings.set_at_word_boundaries(whole_word);
        search_settings.set_wrap_around(true);
        search_settings.set_search_text(Some(query));
        let search_context = sourceview5::SearchContext::new(&buffer, Some(&search_settings));
        self.imp().search_context.replace(Some(search_context));
    }

    /// What is being searched for, if anything.
    pub fn searching_for(&self) -> Option<String> {
        let context = self.imp().search_context.borrow().clone()?;
        context.settings().search_text().map(|t| t.to_string()).filter(|t| !t.is_empty())
    }

    /// Select the next match after the one selected (or the cursor), round
    /// to the first after the last.
    pub fn find_next(&self) {
        let Some(buffer) = self.text_buffer() else { return };
        let from = buffer.selection_bounds().map(|(_, end)| end).unwrap_or_else(|| buffer.iter_at_offset(buffer.cursor_position()));
        self.go_to_match(true, &from);
    }

    /// Select the match before the one selected (or the cursor), round to
    /// the last before the first.
    pub fn find_prev(&self) {
        let Some(buffer) = self.text_buffer() else { return };
        let from = buffer.selection_bounds().map(|(start, _)| start).unwrap_or_else(|| buffer.iter_at_offset(buffer.cursor_position()));
        self.go_to_match(false, &from);
    }

    /// Select the first match `forward` of `from` (or back from it), and
    /// bring it into view. Says whether there was one.
    fn go_to_match(&self, forward: bool, from: &gtk4::TextIter) -> bool {
        let Some(source_view) = self.imp().source_view.borrow().clone() else { return false };
        let Some(search_context) = self.imp().search_context.borrow().clone() else { return false };
        let found = if forward { search_context.forward(from) } else { search_context.backward(from) };
        let Some((match_start, match_end, _wrapped)) = found else { return false };
        source_view.buffer().select_range(&match_start, &match_end);
        source_view.scroll_to_iter(&mut match_start.clone(), 0.1, false, 0.0, 0.5);
        true
    }

    pub fn replace_current(&self, replacement: &str) {
        if let (Some(source_view), Some(search_context)) = (
            self.imp().source_view.borrow().as_ref(),
            self.imp().search_context.borrow().as_ref(),
        ) {
            let buffer = source_view.buffer();
            if let Some((start, end)) = buffer.selection_bounds() {
                let mut match_start = start;
                let mut match_end = end;
                let _ = search_context.replace(&mut match_start, &mut match_end, replacement);
                self.find_next();
            }
        }
    }

    pub fn replace_all(&self, replacement: &str) -> u32 {
        if let Some(search_context) = self.imp().search_context.borrow().as_ref() {
            match search_context.replace_all(replacement) {
                Ok(_) => search_context.occurrences_count() as u32,
                Err(_) => 0,
            }
        } else {
            0
        }
    }

    pub fn clear_search(&self) {
        self.imp().search_context.replace(None);
    }

    /// Current match position and total occurrence count for the active search,
    /// as reported by GtkSourceView. Either value may be 0 when unknown (the
    /// total is computed asynchronously after a search is set).
    pub fn search_match_info(&self) -> (i32, i32) {
        if let (Some(source_view), Some(ctx)) = (
            self.imp().source_view.borrow().as_ref(),
            self.imp().search_context.borrow().as_ref(),
        ) {
            let total = ctx.occurrences_count();
            let buffer = source_view.buffer();
            let pos = if let Some((start, end)) = buffer.selection_bounds() {
                ctx.occurrence_position(&start, &end)
            } else {
                0
            };
            return (pos.max(0), total.max(0));
        }
        (0, 0)
    }

    /// Highlight the document as `id` (a GtkSourceView language), or as
    /// plain text, because the user chose it: saving the document under a
    /// new name keeps it.
    pub fn choose_language(&self, id: Option<&str>) {
        match id {
            Some(id) => self.set_language(id),
            None => {
                if let Some(buffer) = self.source_buffer() {
                    buffer.set_language(None);
                }
                self.imp().language_name.replace("Plain Text".to_string());
            }
        }
        self.imp().language_chosen.set(true);
    }

    /// Highlight the document as the language its new name `path` suggests
    /// (as a new document is saved, say), unless the user chose one, or the
    /// name suggests none. Says whether the language changed.
    pub fn adopt_language_of(&self, path: &Path) -> bool {
        if self.imp().language_chosen.get() {
            return false;
        }
        let manager = sourceview5::LanguageManager::default();
        let content_type = gio::content_type_guess(Some(path.to_string_lossy().as_ref()), &[]);
        let Some(language) = manager.guess_language(Some(path), Some(content_type.0.as_str())) else {
            return false;
        };
        if self.language_id().as_deref() == Some(language.id().as_str()) {
            return false;
        }
        self.set_language(&language.id());
        true
    }

    /// Force a specific GtkSourceView language by id (e.g. "diff"), enabling
    /// syntax highlighting. Used when opening generated documents.
    pub fn set_language(&self, id: &str) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            if let Some(buffer) = source_view.buffer().downcast_ref::<sourceview5::Buffer>() {
                let lang_manager = sourceview5::LanguageManager::default();
                if let Some(language) = lang_manager.language(id) {
                    buffer.set_language(Some(&language));
                    buffer.set_highlight_syntax(true);
                    self.imp().language_name.replace(language.name().to_string());
                }
            }
        }
    }

    /// Wrap the current selection in `open`/`close`, or insert the pair at the
    /// cursor (placing the caret between them) when there is no selection.
    pub fn wrap_selection(&self, open: &str, close: &str) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            buffer.begin_user_action();
            if let Some((mut start, mut end)) = buffer.selection_bounds() {
                let inner = buffer.text(&start, &end, true).to_string();
                let start_offset = start.offset();
                buffer.delete(&mut start, &mut end);
                let mut iter = buffer.iter_at_offset(start_offset);
                buffer.insert(&mut iter, &format!("{}{}{}", open, inner, close));
            } else {
                let pos = buffer.cursor_position();
                let mut iter = buffer.iter_at_offset(pos);
                buffer.insert(&mut iter, &format!("{}{}", open, close));
                let caret = buffer.iter_at_offset(pos + open.chars().count() as i32);
                buffer.place_cursor(&caret);
            }
            buffer.end_user_action();
        }
    }

    /// Bold or italic in Markdown: the selection's paragraphs, list items,
    /// quotes and headings each get (or lose) their markers, as one undo, and
    /// the result stays selected; with nothing selected, the markers go in
    /// with the cursor between them.
    pub fn toggle_emphasis(&self, emphasis: super::emphasis::Emphasis) {
        let Some(buffer) = self.text_buffer() else { return };
        let Some((start, end)) = buffer.selection_bounds() else {
            let marker = emphasis.marker();
            self.wrap_selection(marker, marker);
            return;
        };
        let text = buffer.text(&start, &end, true).to_string();
        let changed = super::emphasis::toggle(&text, start.starts_line(), emphasis);
        if changed == text {
            return;
        }
        let from = start.offset();
        buffer.begin_user_action();
        let (mut a, mut b) = (start, end);
        buffer.delete(&mut a, &mut b);
        buffer.insert(&mut buffer.iter_at_offset(from), &changed);
        buffer.end_user_action();
        let to = from + changed.chars().count() as i32;
        buffer.select_range(&buffer.iter_at_offset(to), &buffer.iter_at_offset(from));
    }

    /// Ctrl+K: a link of the selection, `[words](|)` in Markdown and
    /// `<a href="|">words</a>` elsewhere, with the cursor where the address
    /// goes (or, for a selected address, where the words go); Tab then moves
    /// to the next place and past the link. In Markdown, inside a link it
    /// takes the link off and leaves its words selected. One undo either way.
    /// Fails, saying why, for a selection a link can't be made of.
    pub fn toggle_link(&self) -> Result<(), String> {
        use super::links::{self, Link};
        let Some(buffer) = self.text_buffer() else { return Ok(()) };
        let (start, end) = buffer.selection_bounds().unwrap_or_else(|| {
            let cursor = buffer.iter_at_mark(&buffer.get_insert());
            (cursor, cursor)
        });
        let chosen = buffer.text(&start, &end, true).to_string();
        let markdown = self.is_markdown();
        let link = if markdown {
            let document = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true).to_string();
            let from = buffer.text(&buffer.start_iter(), &start, true).len();
            links::toggle_markdown(&document, from..from + chosen.len())
        } else {
            links::new_html(&chosen)
        };
        match link {
            Link::Refused(why) => Err(why.to_string()),
            Link::Unlink { range, text } => {
                let document = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true).to_string();
                let from = document[..range.start].chars().count() as i32;
                let to = document[..range.end].chars().count() as i32;
                buffer.begin_user_action();
                buffer.delete(&mut buffer.iter_at_offset(from), &mut buffer.iter_at_offset(to));
                buffer.insert(&mut buffer.iter_at_offset(from), &text);
                buffer.end_user_action();
                let end = from + text.chars().count() as i32;
                buffer.select_range(&buffer.iter_at_offset(end), &buffer.iter_at_offset(from));
                Ok(())
            }
            Link::New { lead, text, address, trail } => {
                // The places to type, in order: the empty one first.
                let (first, second) = match (text.is_empty(), address.is_empty()) {
                    (true, true) if markdown => ("$1", "$2"),
                    (true, true) => ("$2", "$1"),
                    _ => ("$1", "$1"),
                };
                let escape = super::snippets::escape;
                let words = if text.is_empty() { first.to_string() } else { escape(&text) };
                let place = if address.is_empty() { second.to_string() } else { escape(&address) };
                let body = if markdown {
                    format!("{}[{words}]({place})$0{}", escape(&lead), escape(&trail))
                } else {
                    format!("{}<a href=\"{place}\">{words}</a>$0{}", escape(&lead), escape(&trail))
                };
                buffer.begin_user_action();
                let (mut a, mut b) = (start, end);
                buffer.delete(&mut a, &mut b);
                let mut at = buffer.iter_at_mark(&buffer.get_insert());
                if chosen.contains('\n') {
                    // A snippet would indent the words' later lines.
                    let plain = super::snippets::plain(&super::snippets::parse(&body));
                    let cursor = super::snippets::parse(&body)
                        .iter()
                        .take_while(|part| !matches!(part, super::snippets::Part::Stop(1, _)))
                        .map(|part| match part {
                            super::snippets::Part::Text(t) | super::snippets::Part::Stop(_, t) => t.chars().count(),
                            _ => 0,
                        })
                        .sum::<usize>() as i32;
                    let offset = at.offset();
                    buffer.insert(&mut at, &plain);
                    buffer.place_cursor(&buffer.iter_at_offset(offset + cursor));
                } else {
                    super::snippet_view::push(self, &body, "", &mut at);
                }
                buffer.end_user_action();
                Ok(())
            }
        }
    }

    /// Whether the document is Markdown (by its language, chosen or found).
    pub fn is_markdown(&self) -> bool {
        self.language_id().as_deref() == Some("markdown")
    }

    /// Insert text at the cursor within a single undo group.
    pub fn insert_text(&self, text: &str) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            buffer.begin_user_action();
            let mut iter = buffer.iter_at_offset(buffer.cursor_position());
            buffer.insert(&mut iter, text);
            buffer.end_user_action();
        }
    }

    /// Insert a closing tag for the nearest still-open HTML tag before the cursor.
    pub fn close_current_tag(&self) {
        let before = {
            let borrow = self.imp().source_view.borrow();
            let source_view = match borrow.as_ref() {
                Some(v) => v,
                None => return,
            };
            let buffer = source_view.buffer();
            let pos = buffer.cursor_position();
            buffer
                .text(&buffer.start_iter(), &buffer.iter_at_offset(pos), true)
                .to_string()
        };
        if let Some(tag) = crate::editor::markup::find_unclosed_tag(&before) {
            self.insert_text(&format!("</{}>", tag));
        }
    }

    pub fn duplicate_line(&self) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let cursor_pos = buffer.cursor_position();
            let iter = buffer.iter_at_offset(cursor_pos);
            let line = iter.line();

            let line_start = buffer.iter_at_line(line);
            let line_end = if line + 1 < buffer.line_count() {
                buffer.iter_at_line(line + 1)
            } else {
                Some(buffer.end_iter())
            };

            if let (Some(start), Some(end)) = (line_start, line_end) {
                let line_text = buffer.text(&start, &end, true);
                let insert_text = if line_text.ends_with('\n') {
                    line_text.to_string()
                } else {
                    format!("\n{}", line_text)
                };

                buffer.insert(&mut end.clone(), &insert_text);
            }
        }
    }

    pub fn delete_line(&self) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let cursor_pos = buffer.cursor_position();
            let iter = buffer.iter_at_offset(cursor_pos);
            let line = iter.line();

            let line_start = buffer.iter_at_line(line);
            let line_end = if line + 1 < buffer.line_count() {
                buffer.iter_at_line(line + 1)
            } else {
                Some(buffer.end_iter())
            };

            if let (Some(mut start), Some(mut end)) = (line_start, line_end) {
                buffer.delete(&mut start, &mut end);
            }
        }
    }

    pub fn move_line_up(&self) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let cursor_pos = buffer.cursor_position();
            let iter = buffer.iter_at_offset(cursor_pos);
            let line = iter.line();

            if line > 0 {
                let line_start = buffer.iter_at_line(line);
                let line_end = if line + 1 < buffer.line_count() {
                    buffer.iter_at_line(line + 1)
                } else {
                    Some(buffer.end_iter())
                };

                if let (Some(mut start), Some(mut end)) = (line_start, line_end) {
                    let line_text = buffer.text(&start, &end, true).to_string();
                    buffer.delete(&mut start, &mut end);

                    let prev_line_start = buffer.iter_at_line(line - 1);
                    if let Some(mut insert_iter) = prev_line_start {
                        buffer.insert(&mut insert_iter, &line_text);
                    }
                }
            }
        }
    }

    pub fn move_line_down(&self) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let cursor_pos = buffer.cursor_position();
            let iter = buffer.iter_at_offset(cursor_pos);
            let line = iter.line();

            if line + 1 < buffer.line_count() {
                let line_start = buffer.iter_at_line(line);
                let line_end = buffer.iter_at_line(line + 1);

                if let (Some(mut start), Some(mut end)) = (line_start, line_end) {
                    let line_text = buffer.text(&start, &end, true).to_string();
                    buffer.delete(&mut start, &mut end);

                    let next_line_end = if line + 1 < buffer.line_count() {
                        buffer.iter_at_line(line + 1)
                    } else {
                        Some(buffer.end_iter())
                    };

                    if let Some(mut insert_iter) = next_line_end {
                        buffer.insert(&mut insert_iter, &line_text);
                    }
                }
            }
        }
    }

    pub fn undo(&self) {
        // Back to one caret: the others would be left where the text was.
        super::cursors::clear(self);
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            if let Some(buffer) = source_view.buffer().downcast_ref::<sourceview5::Buffer>() {
                if buffer.can_undo() {
                    buffer.undo();
                }
            }
        }
    }

    pub fn redo(&self) {
        // Back to one caret: the others would be left where the text was.
        super::cursors::clear(self);
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            if let Some(buffer) = source_view.buffer().downcast_ref::<sourceview5::Buffer>() {
                if buffer.can_redo() {
                    buffer.redo();
                }
            }
        }
    }

    pub fn cut(&self) {
        if super::cursors::active(self) {
            super::cursors::cut(self);
            return;
        }
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let clipboard = source_view.clipboard();
            buffer.cut_clipboard(&clipboard, true);
        }
    }

    pub fn copy(&self) {
        if super::cursors::active(self) {
            super::cursors::copy(self);
            return;
        }
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let clipboard = source_view.clipboard();
            buffer.copy_clipboard(&clipboard);
        }
    }

    pub fn paste(&self) {
        if super::cursors::active(self) {
            super::cursors::paste(self);
            return;
        }
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let clipboard = source_view.clipboard();
            self.imp().pasting.set(true);
            buffer.paste_clipboard(&clipboard, None, true);
        }
    }

    pub fn select_all(&self) {
        super::cursors::clear(self);
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
        }
    }

    pub fn toggle_comment(&self) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let selection = buffer.selection_bounds();

            let (start_line, end_line) = if let Some((start, end)) = selection {
                (start.line(), end.line())
            } else {
                let line = buffer.iter_at_offset(buffer.cursor_position()).line();
                (line, line)
            };

            // Determine comment prefix based on language
            let language_name = self.imp().language_name.borrow().to_lowercase();
            let comment_prefix = Self::get_comment_prefix(&language_name);

            buffer.begin_user_action();
            for line in start_line..=end_line {
                if let Some(line_start) = buffer.iter_at_line(line) {
                    let mut line_end = line_start.clone();
                    line_end.forward_to_line_end();
                    let line_text = buffer.text(&line_start, &line_end, true).to_string();

                    let trimmed = line_text.trim_start();
                    if trimmed.starts_with(comment_prefix.trim()) {
                        // Remove comment
                        if let Some(idx) = line_text.find(comment_prefix.trim()) {
                            let mut del_start = buffer.iter_at_line_offset(line, idx as i32).unwrap_or(line_start.clone());
                            let mut del_end = del_start.clone();
                            del_end.forward_chars(comment_prefix.len() as i32);
                            buffer.delete(&mut del_start, &mut del_end);
                        }
                    } else if !trimmed.is_empty() {
                        // Add comment
                        let mut insert_iter = line_start.clone();
                        buffer.insert(&mut insert_iter, comment_prefix);
                    }
                }
            }
            buffer.end_user_action();
        }
    }

    /// What starts a line comment in the document's language, such as "//".
    pub fn line_comment(&self) -> String {
        let buffer = self.text_buffer().and_then(|b| b.downcast::<sourceview5::Buffer>().ok());
        buffer
            .and_then(|b| b.language())
            .and_then(|l| l.metadata("line-comment-start"))
            .map(|c| c.to_string())
            .unwrap_or_else(|| Self::get_comment_prefix(&self.imp().language_name.borrow().to_lowercase()).trim().to_string())
    }

    fn get_comment_prefix(language: &str) -> &'static str {
        match language {
            // Hash-style comments
            "python" | "python 3" | "ruby" | "perl" | "r" | "shell" | "bash" | "sh" |
            "makefile" | "cmake" | "yaml" | "toml" | "dockerfile" | "powershell" |
            "tcl" | "awk" | "sed" | "conf" | "desktop entry" | "ini" => "# ",

            // Double-dash comments
            "lua" | "sql" | "haskell" | "ada" | "vhdl" | "applescript" => "-- ",

            // Semicolon comments
            "lisp" | "scheme" | "clojure" | "assembly" | "nasm" | "asm" => "; ",

            // Percent comments
            "latex" | "tex" | "matlab" | "octave" | "erlang" | "prolog" => "% ",

            // Single quote comments
            "vb" | "vb.net" | "vba" | "visual basic" => "' ",

            // Double slash comments (default for most C-like languages)
            "c" | "c++" | "cpp" | "c#" | "java" | "javascript" | "typescript" |
            "rust" | "go" | "swift" | "kotlin" | "scala" | "dart" | "php" |
            "objective-c" | "d" | "zig" | "v" | "carbon" | "json with comments" |
            "jsonc" | "groovy" | "actionscript" | "processing" | "arduino" |
            "glsl" | "hlsl" | "cuda" | "opencl" | "solidity" | "move" => "// ",

            // Default to // for unknown languages
            _ => "// ",
        }
    }

    /// Indent the selected lines, or the cursor's line, by one level.
    pub fn indent(&self) {
        let indent_str = self.indent_unit();
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();

            let selection = buffer.selection_bounds();
            let (start_line, end_line) = if let Some((start, end)) = selection {
                (start.line(), end.line())
            } else {
                let line = buffer.iter_at_offset(buffer.cursor_position()).line();
                (line, line)
            };

            buffer.begin_user_action();
            for line in start_line..=end_line {
                if let Some(mut line_start) = buffer.iter_at_line(line) {
                    buffer.insert(&mut line_start, &indent_str);
                }
            }
            buffer.end_user_action();
        }
    }

    /// Remove one level of indentation from the selected lines, or the
    /// cursor's line.
    pub fn unindent(&self) {
        let tab_width = self.indentation().1 as usize;
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();

            let selection = buffer.selection_bounds();
            let (start_line, end_line) = if let Some((start, end)) = selection {
                (start.line(), end.line())
            } else {
                let line = buffer.iter_at_offset(buffer.cursor_position()).line();
                (line, line)
            };

            buffer.begin_user_action();
            for line in start_line..=end_line {
                if let Some(line_start) = buffer.iter_at_line(line) {
                    let mut line_end = line_start.clone();
                    line_end.forward_to_line_end();
                    let line_text = buffer.text(&line_start, &line_end, true).to_string();

                    let mut chars_to_remove = 0;
                    for (i, c) in line_text.chars().enumerate() {
                        if c == '\t' {
                            chars_to_remove = i + 1;
                            break;
                        } else if c == ' ' {
                            if i + 1 >= tab_width {
                                chars_to_remove = tab_width;
                                break;
                            }
                        } else {
                            chars_to_remove = i;
                            break;
                        }
                        chars_to_remove = i + 1;
                    }

                    if chars_to_remove > 0 {
                        let mut del_start = line_start.clone();
                        let mut del_end = buffer.iter_at_line_offset(line, chars_to_remove as i32).unwrap_or(line_start.clone());
                        buffer.delete(&mut del_start, &mut del_end);
                    }
                }
            }
            buffer.end_user_action();
        }
    }

    /// The editor's configured tab width, used by column-aware transforms.
    pub fn tab_width(&self) -> usize {
        self.imp()
            .source_view
            .borrow()
            .as_ref()
            .map(|v| v.tab_width() as usize)
            .unwrap_or(4)
    }

    /// How the document is indented now: whether with tabs, and how many
    /// columns make one level.
    pub fn indentation(&self) -> (bool, u32) {
        let borrow = self.imp().source_view.borrow();
        let Some(view) = borrow.as_ref() else { return (false, 4) };
        let width = view.indent_width();
        let columns = if width > 0 { width as u32 } else { view.tab_width() };
        (!view.is_insert_spaces_instead_of_tabs(), columns)
    }

    /// What one level of indentation inserts.
    fn indent_unit(&self) -> String {
        match self.indentation() {
            (true, _) => "\t".to_string(),
            (false, columns) => " ".repeat(columns as usize),
        }
    }

    /// Indent this document with tabs or spaces, overriding what was
    /// detected or configured, until it is reopened.
    pub fn choose_indent_style(&self, use_tabs: bool) {
        let (_, columns) = self.indentation();
        self.imp().chosen_indent.set(Some(Indentation { use_tabs, width: Some(columns) }));
        self.apply_style();
    }

    /// Indent this document by `columns` per level (with tabs, the width a
    /// tab is shown at), overriding what was detected or configured.
    pub fn choose_indent_columns(&self, columns: u32) {
        let (use_tabs, _) = self.indentation();
        self.imp().chosen_indent.set(Some(Indentation { use_tabs, width: Some(columns) }));
        self.apply_style();
    }

    /// Set indentation and the right margin from, in increasing precedence:
    /// the preferences, the indentation the file already uses, its
    /// `.editorconfig` settings, and a choice made in the Document menu.
    fn apply_style(&self) {
        let prefs = self.imp().style_prefs.get();
        let mut use_tabs = !prefs.use_spaces;
        let mut tab_width = prefs.tab_width;
        // Columns per level; `None` means one tab width.
        let mut indent: Option<u32> = None;
        let mut margin = prefs.right_margin;

        if prefs.detect {
            if let Some(found) = self.imp().detected_indent.get() {
                use_tabs = found.use_tabs;
                if found.width.is_some() {
                    indent = found.width;
                }
            }
        }
        if prefs.editorconfig {
            let project = self.imp().project.get();
            use_tabs = project.use_tabs.unwrap_or(use_tabs);
            tab_width = project.tab_width.unwrap_or(tab_width);
            indent = project.indent_width.unwrap_or(indent);
            margin = project.max_line_length.or(margin);
        }
        if let Some(chosen) = self.imp().chosen_indent.get() {
            use_tabs = chosen.use_tabs;
            if use_tabs {
                // For tabs, the chosen width is how wide a tab shows.
                tab_width = chosen.width.unwrap_or(tab_width);
                indent = None;
            } else {
                indent = chosen.width;
            }
        }

        if let Some(view) = self.imp().source_view.borrow().as_ref() {
            view.set_insert_spaces_instead_of_tabs(!use_tabs);
            view.set_tab_width(tab_width);
            view.set_indent_width(indent.map(|w| w as i32).unwrap_or(-1));
            view.set_show_right_margin(margin.is_some() && !self.imp().focus_mode.get());
            if let Some(column) = margin {
                view.set_right_margin_position(column);
            }
        }
        self.notify_format_changed();
    }

    /// For a new file: take the line ending and encoding its location's
    /// `.editorconfig` asks for. Existing files keep their own.
    fn adopt_project_format(&self) {
        if !self.imp().style_prefs.get().editorconfig {
            return;
        }
        let project = self.imp().project.get();
        let mut format = self.format();
        if let Some(ending) = project.line_ending {
            format.line_ending = ending;
        }
        if let Some(charset) = project.charset {
            format.encoding = charset.encoding;
            format.bom = charset.bom;
        }
        self.imp().format.set(format);
    }

    /// Changes `.editorconfig` asks to make on saving: trimming trailing
    /// whitespace and ending the file with a line break. Made as one undoable
    /// step, touching only the characters concerned.
    fn apply_save_rules(&self) {
        if !self.imp().style_prefs.get().editorconfig {
            return;
        }
        let project = self.imp().project.get();
        let trim = project.trim_trailing_whitespace == Some(true);
        let final_newline = project.final_newline == Some(true);
        if !trim && !final_newline {
            return;
        }
        let borrow = self.imp().source_view.borrow();
        let Some(view) = borrow.as_ref() else { return };
        let buffer = view.buffer();
        buffer.begin_user_action();
        if trim {
            // Bottom up, so earlier deletions do not shift later lines.
            for line in (0..buffer.line_count()).rev() {
                let Some(start) = buffer.iter_at_line(line) else { continue };
                let mut end = start;
                if !end.ends_line() {
                    end.forward_to_line_end();
                }
                let text = buffer.text(&start, &end, true);
                let kept = text.trim_end().chars().count() as i32;
                if (kept as usize) < text.chars().count() {
                    let mut from = start;
                    from.forward_chars(kept);
                    buffer.delete(&mut from, &mut end);
                }
            }
        }
        if final_newline {
            let mut end = buffer.end_iter();
            let mut last = end;
            if last.backward_char() && last.char() != '\n' {
                buffer.insert(&mut end, "\n");
            }
        }
        buffer.end_user_action();
    }

    /// Apply a pure text transformation to the current selection, or to the
    /// whole document when nothing is selected. Convenience wrapper over
    /// [`Self::try_apply_transform`] for infallible transforms.
    pub fn apply_transform<F>(&self, line_based: bool, f: F)
    where
        F: Fn(&str) -> String,
    {
        let _ = self.try_apply_transform(line_based, |t| Ok::<String, String>(f(t)));
    }

    /// Apply a fallible transformation (e.g. one driven by a regular
    /// expression) to the current selection, or the whole document when nothing
    /// is selected. When `line_based` is true the selection is first expanded to
    /// cover whole lines. The edit is wrapped in a single undo group and the
    /// result re-selected. On error the buffer is left untouched and the error
    /// is returned so the caller can surface it.
    pub fn try_apply_transform<F>(&self, line_based: bool, f: F) -> Result<(), String>
    where
        F: Fn(&str) -> Result<String, String>,
    {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();

            let (mut start, mut end, had_selection) = match buffer.selection_bounds() {
                Some((s, e)) => (s, e, true),
                None => (buffer.start_iter(), buffer.end_iter(), false),
            };

            if line_based && had_selection {
                start.set_line_offset(0);
                // If the selection ends exactly at the start of a line, don't
                // pull in that following line.
                if end.line_offset() == 0 && end.offset() > start.offset() {
                    end.backward_char();
                }
                if !end.ends_line() {
                    end.forward_to_line_end();
                }
            }

            let original = buffer.text(&start, &end, true).to_string();
            let transformed = f(&original)?;
            if transformed == original {
                return Ok(());
            }

            let start_offset = start.offset();

            let mut replace = || {
                buffer.begin_user_action();
                buffer.delete(&mut start, &mut end);
                let mut insert_iter = buffer.iter_at_offset(start_offset);
                buffer.insert(&mut insert_iter, &transformed);
                buffer.end_user_action();
            };
            if had_selection {
                // Bookmarks outside the selection move with the text as usual.
                replace();
            } else {
                // The whole document is rewritten: keep bookmarks on their lines.
                self.keeping_bookmarks(replace);
            }

            let new_start = buffer.iter_at_offset(start_offset);
            let new_end = buffer.iter_at_offset(start_offset + transformed.chars().count() as i32);
            if had_selection {
                buffer.select_range(&new_start, &new_end);
            } else {
                buffer.place_cursor(&new_start);
            }
        }
        Ok(())
    }

    /// The current selection's text, or the whole document when nothing is
    /// selected. Used by operations that read without modifying, such as copying
    /// a column or extracting matching lines into a new document.
    pub fn target_text(&self) -> String {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            if let Some((start, end)) = buffer.selection_bounds() {
                return buffer.text(&start, &end, true).to_string();
            }
            return buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), true)
                .to_string();
        }
        String::new()
    }

    /// Fold (hide) the body of the brace-delimited block that opens on the
    /// cursor's line. GtkSourceView 5 has no native folding, so this hides the
    /// interior lines with an invisible text tag; the text itself is untouched.
    pub fn fold_current(&self) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            let text = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), true)
                .to_string();
            let cursor_line = buffer.iter_at_offset(buffer.cursor_position()).line() as usize;

            if let Some((start_line, end_line)) = crate::editor::folding::fold_region(&text, cursor_line) {
                let tag = self.fold_tag(&buffer);
                if let (Some(start), Some(end)) = (
                    buffer.iter_at_line((start_line + 1) as i32),
                    buffer.iter_at_line(end_line as i32),
                ) {
                    buffer.apply_tag(&tag, &start, &end);
                }
            }
        }
    }

    /// Remove every fold, making all lines visible again.
    pub fn unfold_all(&self) {
        if let Some(source_view) = self.imp().source_view.borrow().as_ref() {
            let buffer = source_view.buffer();
            if let Some(tag) = buffer.tag_table().lookup("fold-hidden") {
                buffer.remove_tag(&tag, &buffer.start_iter(), &buffer.end_iter());
            }
        }
    }

    fn fold_tag(&self, buffer: &gtk4::TextBuffer) -> gtk4::TextTag {
        let table = buffer.tag_table();
        table.lookup("fold-hidden").unwrap_or_else(|| {
            let tag = gtk4::TextTag::builder()
                .name("fold-hidden")
                .invisible(true)
                .build();
            table.add(&tag);
            tag
        })
    }
}

/// Give the completion popup a minimum width, once per display.
///
/// GtkSourceView fills the popup's rows on the popup's own next frame. When
/// results arrive asynchronously (as from a language server), it can show the
/// popup before then, while it measures 0 pixels wide; the popup then fails to
/// appear and never retries, yet still takes the Enter key, inserting an
/// unseen proposal. With a minimum width it always appears.
fn install_completion_css() {
    thread_local! {
        static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if INSTALLED.with(|i| i.replace(true)) {
        return;
    }
    let Some(display) = gtk4::gdk::Display::default() else { return };
    let provider = gtk4::CssProvider::new();
    provider.load_from_string("GtkSourceAssistant.completion list { min-width: 180px; }");
    gtk4::style_context_add_provider_for_display(&display, &provider, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

/// The completion provider that indexes the words of every open document.
fn shared_words() -> sourceview5::CompletionWords {
    thread_local! {
        static WORDS: sourceview5::CompletionWords = sourceview5::CompletionWords::builder()
            .title("Words")
            // Two-letter words are not worth a popup.
            .minimum_word_size(3)
            .build();
    }
    WORDS.with(|words| words.clone())
}

/// A banner button that just closes the banner.
fn dismiss_action() -> BannerAction {
    ("OK".to_string(), Box::new(|editor: &EditorView| editor.hide_banner()))
}

/// A red dot for breakpoints in the gutter (a symbolic icon would be
/// drawn in the text's colour).
fn breakpoint_dot() -> gtk4::gdk_pixbuf::Pixbuf {
    const SIZE: usize = 32;
    let mut pixels = vec![0u8; SIZE * SIZE * 4];
    let centre = (SIZE as f64 - 1.0) / 2.0;
    let radius = SIZE as f64 * 0.38;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let distance = ((x as f64 - centre).powi(2) + (y as f64 - centre).powi(2)).sqrt();
            // Smooth edged.
            let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0);
            let at = (y * SIZE + x) * 4;
            pixels[at..at + 4].copy_from_slice(&[0xd9, 0x30, 0x30, (coverage * 255.0) as u8]);
        }
    }
    gtk4::gdk_pixbuf::Pixbuf::from_bytes(
        &glib::Bytes::from_owned(pixels),
        gtk4::gdk_pixbuf::Colorspace::Rgb,
        true,
        8,
        SIZE as i32,
        SIZE as i32,
        (SIZE * 4) as i32,
    )
}

/// Give the editor banner its tint, once per display.
fn install_banner_style() {
    thread_local! {
        static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if INSTALLED.get() {
        return;
    }
    if let Some(display) = gtk4::gdk::Display::default() {
        let provider = gtk4::CssProvider::new();
        provider.load_from_string(
            ".indiedit-banner { padding: 6px 12px; background-color: alpha(#f6d32d, 0.25); \
             border-bottom: 1px solid alpha(#000000, 0.15); }",
        );
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        INSTALLED.set(true);
    }
}

/// Scroll so the cursor is visible, including in a view that was only just
/// created, such as the tab a search result opens.
///
/// GTK can only scroll to lines it has already measured, and it measures a new
/// view's text over its first few frames. A request made before then is
/// dropped, and how many frames that takes depends on the file. So scroll
/// now, then re-check on each frame and ask again until the cursor really is
/// on screen, giving up after about two seconds.
fn scroll_to_cursor_when_ready(view: &sourceview5::View) {
    const MAX_FRAMES: u32 = 120;

    fn cursor_on_screen(view: &sourceview5::View) -> bool {
        if !view.is_mapped() || view.height() == 0 {
            return false;
        }
        let buffer = view.buffer();
        let cursor = buffer.iter_at_mark(&buffer.get_insert());
        let (y, height) = view.line_yrange(&cursor);
        let visible = view.visible_rect();
        y >= visible.y() && y + height <= visible.y() + visible.height()
    }

    fn request_scroll(view: &sourceview5::View) {
        if view.is_mapped() && view.height() > 0 {
            let insert = view.buffer().get_insert();
            view.scroll_to_mark(&insert, 0.1, false, 0.0, 0.5);
        }
    }

    request_scroll(view);
    if cursor_on_screen(view) {
        return;
    }

    let frames = std::cell::Cell::new(0u32);
    view.add_tick_callback(move |view, _clock| {
        if cursor_on_screen(view) || frames.get() >= MAX_FRAMES {
            return glib::ControlFlow::Break;
        }
        frames.set(frames.get() + 1);
        request_scroll(view);
        glib::ControlFlow::Continue
    });
}

/// The least room either side of focus mode's column, in pixels.
const FOCUS_LEAST_MARGIN: i32 = 24;

/// How a document showed before focus mode, to show it so again.
#[derive(Clone, Copy, Debug)]
pub struct FocusSaved {
    wrap: gtk4::WrapMode,
    highlight_line: bool,
    gutter: bool,
    minimap: bool,
    /// Left, right, top and bottom margins; room above and below lines,
    /// and between a line's wrapped rows.
    margins: [i32; 4],
    spacing: [i32; 3],
}

impl FocusSaved {
    fn of(editor: &EditorView, view: &sourceview5::View) -> Self {
        FocusSaved {
            wrap: view.wrap_mode(),
            highlight_line: view.is_highlight_current_line(),
            gutter: sourceview5::prelude::ViewExt::gutter(view, gtk4::TextWindowType::Left).is_visible(),
            minimap: editor.imp().minimap.borrow().as_ref().is_some_and(|m| m.is_visible()),
            margins: [view.left_margin(), view.right_margin(), view.top_margin(), view.bottom_margin()],
            spacing: [view.pixels_above_lines(), view.pixels_below_lines(), view.pixels_inside_wrap()],
        }
    }

    fn restore(&self, editor: &EditorView, view: &sourceview5::View) {
        view.set_wrap_mode(self.wrap);
        view.set_highlight_current_line(self.highlight_line);
        sourceview5::prelude::ViewExt::gutter(view, gtk4::TextWindowType::Left).set_visible(self.gutter);
        if let Some(minimap) = editor.imp().minimap.borrow().as_ref() {
            minimap.set_visible(self.minimap);
        }
        let [left, right, top, bottom] = self.margins;
        view.set_left_margin(left);
        view.set_right_margin(right);
        view.set_top_margin(top);
        view.set_bottom_margin(bottom);
        let [above, below, inside] = self.spacing;
        view.set_pixels_above_lines(above);
        view.set_pixels_below_lines(below);
        view.set_pixels_inside_wrap(inside);
    }
}

mod imp {
    use super::*;
    use glib::subclass::prelude::*;
    use gtk4::subclass::prelude::*;
    use std::cell::Cell;
    use std::path::PathBuf;

    /// GtkSourceView's Vim emulation attached to the view.
    pub struct Vim {
        pub im: sourceview5::VimIMContext,
        pub keys: gtk4::EventControllerKey,
        pub bindings: Vec<glib::Binding>,
    }

    pub type VimHandler = Box<dyn Fn(&super::EditorView, crate::editor::vim::VimCommand) -> bool>;

    /// The notice area above the text.
    pub struct Banner {
        pub revealer: gtk4::Revealer,
        pub label: gtk4::Label,
        pub buttons: gtk4::Box,
    }

    pub struct EditorView {
        pub source_view: RefCell<Option<sourceview5::View>>,
        pub scrolled_window: RefCell<Option<gtk4::ScrolledWindow>>,
        pub file_path: RefCell<Option<PathBuf>>,
        /// How the document is written when saved.
        pub format: Cell<FileFormat>,
        /// Set when the file as read cannot be written back byte for byte.
        pub inexact: Cell<Option<Inexact>>,
        pub banner: RefCell<Option<Banner>>,
        pub format_callback: RefCell<Option<Box<dyn Fn()>>>,
        /// An encoding the user picked with Reopen with Encoding, kept when
        /// the file is reloaded.
        pub forced_encoding: Cell<Option<&'static encoding_rs::Encoding>>,
        /// The file as last read or written, to recognise outside changes.
        pub disk_state: Cell<Option<DiskState>>,
        /// Set while the file is missing from disk: whether the document had
        /// unsaved changes then, and the edit count at the time.
        pub deleted_at: Cell<Option<(bool, u64)>>,
        /// Number of edits ever made to the buffer.
        pub edits: Cell<u64>,
        pub monitor: RefCell<Option<(PathBuf, gio::FileMonitor)>>,
        pub disk_check: RefCell<Option<glib::SourceId>>,
        pub language_name: RefCell<String>,
        /// Set once the user picks the document's language, which saving it
        /// under a new name then leaves alone.
        pub language_chosen: Cell<bool>,
        pub css_provider: RefCell<Option<gtk4::CssProvider>>,
        pub search_context: RefCell<Option<sourceview5::SearchContext>>,
        pub modified_callback: RefCell<Option<Box<dyn Fn(bool)>>>,
        pub cursor_callback: RefCell<Option<Box<dyn Fn(i32, i32)>>>,
        pub text_changed_callback: RefCell<Option<Box<dyn Fn()>>>,
        pub notice_callback: RefCell<Option<Box<dyn Fn(&str)>>>,
        /// A paste is under way: the text it puts in is cleaned.
        pub pasting: Cell<bool>,
        /// The draft kept of the unsaved changes, once there are some.
        pub draft_id: RefCell<Option<String>>,
        pub draft_timer: RefCell<Option<glib::SourceId>>,
        pub breakpoints_callback: RefCell<Option<Box<dyn Fn(&super::EditorView)>>>,
        /// Whether completion is held back for several carets.
        pub cursors_block_completion: Cell<bool>,
        pub minimap: RefCell<Option<sourceview5::Map>>,
        /// The text, and room beside it for the preview.
        pub side_paned: RefCell<Option<gtk4::Paned>>,
        /// Which brackets and quotes close themselves.
        pub closing: RefCell<crate::editor::brackets::Closing>,
        /// Whether the shared word-completion provider is attached.
        pub word_completion: Cell<bool>,
        pub bookmarks: RefCell<Vec<sourceview5::Mark>>,
        /// Marks for the latest build's problems, with their messages.
        pub build_marks: RefCell<Vec<(sourceview5::Mark, String)>>,
        pub build_generation: Cell<u64>,
        /// Language server problems: gutter mark (at the start), end mark, and
        /// the problem.
        pub lsp_marks: RefCell<Vec<(sourceview5::Mark, gtk4::TextMark, crate::lsp::protocol::Diagnostic)>>,
        /// The URI under which a language server follows this document.
        pub lsp_uri: RefCell<Option<String>>,
        /// Why no language server follows it, for the status bar.
        pub lsp_note: RefCell<Option<String>>,
        pub style_prefs: Cell<StylePrefs>,
        /// How the file was indented when read.
        pub detected_indent: Cell<Option<Indentation>>,
        /// The file's `.editorconfig` settings.
        pub project: Cell<ProjectStyle>,
        /// Indentation chosen in the Document menu.
        pub chosen_indent: Cell<Option<Indentation>>,
        /// Vim emulation, while it is on.
        pub vim: RefCell<Option<Vim>>,
        /// The bar under the text, with its mode and pending-keys labels.
        pub vim_bar: RefCell<Option<(gtk4::Box, gtk4::Label, gtk4::Label)>>,
        pub vim_handler: RefCell<Option<VimHandler>>,
        pub definition_handler: RefCell<Option<Box<dyn Fn(&super::EditorView)>>>,
        /// Whether snippets expand with Tab and show in completion.
        pub snippets_on: std::rc::Rc<Cell<bool>>,
        /// Snippets inserted, until they are finished.
        pub active_snippets: RefCell<Vec<sourceview5::Snippet>>,
        /// While a macro is recorded: whether the key last pressed types, so
        /// what it puts in the text is recorded as typing.
        pub macro_typing: Cell<bool>,
        /// Whether completion is held back for a macro being recorded.
        pub macro_blocks_completion: Cell<bool>,
        /// Spell checking.
        pub spelling: RefCell<Option<std::rc::Rc<super::super::spell_view::SpellView>>>,
        /// Changes since the last commit, and blame.
        pub git: RefCell<Option<std::rc::Rc<super::super::git_view::GitGutter>>>,
        /// Parameter hints while a call is typed.
        pub signature_hints: RefCell<Option<std::rc::Rc<crate::lsp::signature::SignatureHints>>>,
        /// The editor's font size (points).
        pub font_size: Cell<u32>,
        /// The text's right-click menu.
        pub text_menu: RefCell<Option<std::rc::Rc<crate::editor::text_menu::TextMenu>>>,
        /// Focus mode: whether it is on, its font, how the view was before it,
        /// and whether its column follows the view's width yet.
        pub focus_mode: Cell<bool>,
        pub focus_css: RefCell<Option<gtk4::CssProvider>>,
        pub focus_saved: Cell<Option<super::FocusSaved>>,
        pub focus_follows_width: Cell<bool>,
    }

    impl Default for EditorView {
        fn default() -> Self {
            Self {
                source_view: RefCell::new(None),
                scrolled_window: RefCell::new(None),
                file_path: RefCell::new(None),
                format: Cell::new(FileFormat::default()),
                inexact: Cell::new(None),
                banner: RefCell::new(None),
                format_callback: RefCell::new(None),
                forced_encoding: Cell::new(None),
                disk_state: Cell::new(None),
                deleted_at: Cell::new(None),
                edits: Cell::new(0),
                monitor: RefCell::new(None),
                disk_check: RefCell::new(None),
                language_name: RefCell::new("Plain Text".to_string()),
                language_chosen: Cell::new(false),
                css_provider: RefCell::new(None),
                search_context: RefCell::new(None),
                modified_callback: RefCell::new(None),
                cursor_callback: RefCell::new(None),
                text_changed_callback: RefCell::new(None),
                notice_callback: RefCell::new(None),
                pasting: Cell::new(false),
                draft_id: RefCell::new(None),
                draft_timer: RefCell::new(None),
                breakpoints_callback: RefCell::new(None),
                cursors_block_completion: Cell::new(false),
                minimap: RefCell::new(None),
                side_paned: RefCell::new(None),
                closing: RefCell::new(crate::editor::brackets::Closing::default()),
                word_completion: Cell::new(false),
                bookmarks: RefCell::new(Vec::new()),
                build_marks: RefCell::new(Vec::new()),
                build_generation: Cell::new(0),
                lsp_marks: RefCell::new(Vec::new()),
                lsp_uri: RefCell::new(None),
                lsp_note: RefCell::new(None),
                style_prefs: Cell::new(StylePrefs::default()),
                detected_indent: Cell::new(None),
                project: Cell::new(ProjectStyle::default()),
                chosen_indent: Cell::new(None),
                vim: RefCell::new(None),
                vim_bar: RefCell::new(None),
                vim_handler: RefCell::new(None),
                definition_handler: RefCell::new(None),
                signature_hints: RefCell::new(None),
                git: RefCell::new(None),
                spelling: RefCell::new(None),
                snippets_on: std::rc::Rc::new(Cell::new(true)),
                active_snippets: RefCell::new(Vec::new()),
                macro_typing: Cell::new(false),
                macro_blocks_completion: Cell::new(false),
                font_size: Cell::new(12),
                text_menu: RefCell::new(None),
                focus_mode: Cell::new(false),
                focus_css: RefCell::new(None),
                focus_saved: Cell::new(None),
                focus_follows_width: Cell::new(false),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for EditorView {
        const NAME: &'static str = "IndiEditEditorView";
        type Type = super::EditorView;
        type ParentType = gtk4::Box;
    }

    impl ObjectImpl for EditorView {
        fn dispose(&self) {
            // Stop offering this document's words once its tab is gone.
            if let Some(view) = self.source_view.borrow().as_ref() {
                super::shared_words().unregister(&view.buffer());
            }
            if let Some(hints) = self.signature_hints.take() {
                hints.detach();
            }
            self.spelling.take();
            if let Some(menu) = self.text_menu.take() {
                menu.detach();
            }
            // Closed: whatever the user chose for its changes, done.
            self.obj().forget_draft();
            // And tell its language server it is closed.
            if let Some(uri) = self.lsp_uri.take() {
                crate::lsp::manager().close_uri(&uri);
            }
        }
    }
    impl WidgetImpl for EditorView {}
    impl BoxImpl for EditorView {}
}
