use super::window_boxes::Purpose;
use crate::execution::{boxes::Problem, Target};
use crate::app::IndiEditApp;
use crate::config::project::{self, RecentProjects};
use crate::config::{BuildCommands, Project, RecentFiles, Session, Settings};
use crate::editor::build::{self, Commands};
use crate::editor::codec::{self, LineEnding};
use crate::editor::vim::VimCommand;
use crate::editor::EditorView;
use crate::lsp;
use crate::ui::build_panel::BuildOutput;
use crate::ui::tabs::CloseChoice;
use crate::ui::{PreferencesDialog, SearchBar, SearchDialog, Sidebar, StatusBar, TabView, TerminalPanel};
use crate::utils::WidgetMarginExt;
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

/// Indent widths offered in Document > Indentation.
const INDENT_WIDTHS: [u32; 4] = [2, 3, 4, 8];

glib::wrapper! {
    pub struct MainWindow(ObjectSubclass<imp::MainWindow>)
        @extends gtk4::ApplicationWindow, gtk4::Window, gtk4::Widget,
        @implements gio::ActionGroup, gio::ActionMap;
}

#[cfg(test)]
thread_local! {
    /// The messages shown in dialogs, for tests.
    pub(crate) static SHOWN_MESSAGES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

impl MainWindow {
    pub fn new(app: &IndiEditApp, settings: &Settings) -> Self {
        let window: Self = glib::Object::builder()
            .property("application", app)
            .build();

        window.setup_ui(settings);
        let notices = window.downgrade();
        crate::editor::remote::set_notifier(move |text| {
            if let Some(window) = notices.upgrade() {
                window.notice(text);
            }
        });
        window.setup_actions();
        window.follow_sidebar_visibility();
        window.place_sidebar(settings.sidebar_on_right);
        // Once every action exists.
        window.record_commands_in_macros();
        window.load_scripts();
        window.watch_scripts();
        let saved = window.downgrade();
        if let Some(tabs) = window.imp().tab_view.borrow().as_ref() {
            tabs.connect_saved(move |editor, path| {
                if let Some(window) = saved.upgrade() {
                    // Saved under a new name, it may be in another language,
                    // with a language server of its own.
                    crate::lsp::manager().attach(editor);
                    if window.is_following(editor) {
                        window.show_document_state(editor);
                    }
                    window.run_save_scripts(editor, path);
                    // A document written here and saved is as recent as
                    // one opened.
                    window.add_to_recent_files(path);
                }
            });
        }
        window.wire_search_bar();
        window.setup_drag_and_drop();
        window.setup_function_keys();
        window.setup_focus_mode_exits();
        window.setup_completion_dismissal();
        window.restore_state(settings);
        window.restore_session(settings);
        // Unsaved work indiEdit's last run ended without asking about (a
        // crash, say), into its first window.
        if app.windows().len() <= 1 {
            window.restore_drafts();
        }
        window.setup_auto_save();

        window
    }

    fn setup_ui(&self, settings: &Settings) {
        self.set_title(Some("indiEdit"));
        self.set_default_size(settings.window_width, settings.window_height);

        if settings.window_maximized {
            self.maximize();
        }
        // The first window goes where the last was; others the desktop places.
        // (Window managers place a window as it appears, whatever it asked
        // for before, so it is moved as it does.)
        let first = self.application().is_some_and(|app| app.windows().len() <= 1) && !settings.window_maximized;
        if let (Some(x), Some(y), true) = (settings.window_x, settings.window_y, first) {
            let placed = std::cell::Cell::new(false);
            self.connect_map(move |window| {
                if !placed.replace(true) {
                    crate::ui::window_place::move_to(window.upcast_ref(), x, y);
                }
            });
        }

        let main_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        self.set_child(Some(&main_box));

        let header = self.create_header_bar();
        if settings.show_header_bar {
            self.set_titlebar(Some(&header));
        }
        self.imp().header_bar.replace(Some(header));

        let menubar = self.create_menu_bar();
        main_box.append(&menubar);
        self.imp().menu_bar.replace(Some(menubar));

        // A newer version, when there is one (Help ▸ Check for Updates).
        let update_banner = self.create_update_banner();
        main_box.append(&update_banner.bar);
        self.imp().update_banner.replace(Some(update_banner));

        let content_paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
        content_paned.set_vexpand(true);
        main_box.append(&content_paned);

        let sidebar = Sidebar::new();
        sidebar.set_width_request(settings.sidebar_width);
        sidebar.set_visible(settings.sidebar_visible);

        let right_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        Self::arrange_sidebar(&content_paned, sidebar.upcast_ref(), right_box.upcast_ref(), settings.sidebar_on_right);

        let editor_terminal_paned = gtk4::Paned::new(gtk4::Orientation::Vertical);
        editor_terminal_paned.set_vexpand(true);
        right_box.append(&editor_terminal_paned);

        let editor_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        editor_box.set_vexpand(true);

        let search_bar = SearchBar::new();
        editor_box.append(&search_bar);


        let tab_view = TabView::new(settings);
        tab_view.set_vexpand(true);

        let preview_scrolled = gtk4::ScrolledWindow::new();
        preview_scrolled.set_policy(gtk4::PolicyType::Automatic, gtk4::PolicyType::Automatic);
        // Coloured as the editor's colour scheme colours text (see style_preview).
        preview_scrolled.add_css_class("indiedit-preview");
        preview_scrolled.set_visible(false);
        // Beside the document in front, under its tab (see place_preview).
        preview_scrolled.set_width_request(160);
        let preview_label = gtk4::Label::new(None);
        preview_label.set_wrap(true);
        preview_label.set_xalign(0.0);
        preview_label.set_yalign(0.0);
        preview_label.set_selectable(true);
        preview_label.set_margin_all(12);
        // Links are followed here, never by the label's own handler, which
        // would open any scheme (see markup::link_target).
        let window = self.downgrade();
        preview_label.connect_activate_link(move |_, href| {
            if let Some(window) = window.upgrade() {
                window.open_preview_link(href);
            }
            glib::Propagation::Stop
        });
        preview_scrolled.set_child(Some(&preview_label));

        editor_box.append(&tab_view);

        editor_terminal_paned.set_start_child(Some(&editor_box));
        // The editor keeps its least height. Allowed to shrink, it would be
        // left out of the window's, and measured at less than it needs.
        editor_terminal_paned.set_shrink_start_child(false);

        let terminal = TerminalPanel::new();
        terminal.set_height_request(settings.terminal_height);
        editor_terminal_paned.set_end_child(Some(&terminal));
        editor_terminal_paned.set_resize_end_child(false);
        terminal.set_visible(settings.terminal_visible);

        let status_bar = StatusBar::new();
        right_box.append(&status_bar);

        self.imp().sidebar.replace(Some(sidebar));
        self.imp().tab_view.replace(Some(tab_view));
        self.imp().terminal.replace(Some(terminal));
        self.imp().search_bar.replace(Some(search_bar));
        self.imp().preview_scrolled.replace(Some(preview_scrolled));
        // As wide as it was last left.
        self.imp().preview_width.set(settings.preview_width.max(0));
        self.style_preview(settings);
        self.imp().preview_label.replace(Some(preview_label));
        self.imp().status_bar.replace(Some(status_bar));

        let window = self.downgrade();
        if let Some(terminal) = self.imp().terminal.borrow().as_ref() {
            terminal.connect_new_terminal(move || {
                if let Some(window) = window.upgrade() {
                    window.new_terminal();
                }
            });
        }
        let build_output = BuildOutput::new();
        let window = self.downgrade();
        build_output.connect_open(move |path, line, column| {
            if let Some(window) = window.upgrade() {
                window.open_build_location(path, line, column);
            }
        });
        let window = self.downgrade();
        build_output.connect_finished(move || {
            if let Some(window) = window.upgrade() {
                window.mark_build_problems();
                window.build_finished_for_debug();
            }
        });
        self.imp().build_output.replace(Some(build_output));
        let references = crate::ui::references::ReferencesPanel::new();
        let window = self.downgrade();
        references.connect_open(move |path, line, column| {
            if let Some(window) = window.upgrade() {
                window.jump_to(path, line, column);
            }
        });
        self.imp().references.replace(Some(references));
        let problems = crate::ui::problems::ProblemsPanel::new();
        let window = self.downgrade();
        problems.connect_open(move |problem| {
            if let Some(window) = window.upgrade() {
                window.open_problem(problem);
            }
        });
        self.imp().problems.replace(Some(problems));

        // Edits servers send are made in the window in use.
        self.register_edit_applier();
        self.connect_is_active_notify(|window| {
            if window.is_active() {
                window.register_edit_applier();
                window.update_tools_button();
                // A commit or a change of branch may have happened meanwhile.
                if let Some(editor) = window.current_editor() {
                    editor.git_refresh();
                }
                window.schedule_git_status();
            }
        });
        let window = self.downgrade();
        crate::editor::git_view::connect_refreshed(move || {
            if let Some(window) = window.upgrade() {
                window.schedule_git_status();
            }
        });
        self.imp().content_paned.replace(Some(content_paned));
        self.imp().editor_terminal_paned.replace(Some(editor_terminal_paned));

        self.connect_sidebar_signals();

        // Keep the status bar's language server note current.
        let window = self.downgrade();
        crate::lsp::manager().connect_changed(move || {
            let Some(window) = window.upgrade() else { return };
            let status_bar = window.imp().status_bar.borrow().clone();
            if let (Some(editor), Some(status_bar)) = (window.imp().followed_editor.upgrade(), status_bar) {
                status_bar.update_server(crate::lsp::manager().status(&editor).as_deref());
            }
            window.schedule_problems_refresh();
        });

        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            // Untitled documents are saved, by default, into the project folder.
            let window = self.downgrade();
            tab_view.set_default_folder(move || window.upgrade().and_then(|w| w.start_folder()));

            let window = self.downgrade();
            tab_view.connect_current_changed(move |editor| {
                if let Some(window) = window.upgrade() {
                    window.follow_editor(editor);
                }
            });
        }
    }

    /// Point the status bar and the Document menu at `editor`, the document
    /// now in front, and keep them up to date as it changes.
    fn follow_editor(&self, editor: &EditorView) {
        self.imp().followed_editor.set(Some(editor));
        // The preview goes with it.
        self.place_preview(editor);
        // Its language server starts following it, if it has one.
        crate::lsp::manager().attach(editor);
        self.update_tools_button();

        // A document opened since the last build gets that build's marks.
        if editor.build_generation() != self.imp().build_generation.get() {
            self.mark_build_problems_in(editor);
        }

        let window = self.downgrade();
        let followed = editor.downgrade();
        editor.connect_cursor_moved(move |line, column| {
            let (Some(window), Some(editor)) = (window.upgrade(), followed.upgrade()) else { return };
            if !window.is_following(&editor) {
                return;
            }
            let status_bar = window.imp().status_bar.borrow().clone();
            if let Some(status_bar) = status_bar {
                status_bar.update_position(line, column);
                let (lines, chars) = editor.selection_info();
                status_bar.update_selection(lines, chars);
                status_bar.update_cursors(editor.cursor_count());
                status_bar.count_soon(&editor);
            }
        });

        // The words and characters follow the text, wherever it changes.
        let window = self.downgrade();
        let followed = editor.downgrade();
        editor.connect_text_changed(move || {
            let (Some(window), Some(editor)) = (window.upgrade(), followed.upgrade()) else { return };
            if !window.is_following(&editor) {
                return;
            }
            let status_bar = window.imp().status_bar.borrow().clone();
            if let Some(status_bar) = status_bar {
                status_bar.count_soon(&editor);
            }
        });

        let window = self.downgrade();
        editor.connect_breakpoints_changed(move |editor| {
            if let Some(window) = window.upgrade() {
                window.breakpoints_changed(editor);
            }
        });

        let window = self.downgrade();
        editor.connect_notice(move |text| {
            if let Some(window) = window.upgrade() {
                window.notice(text);
            }
        });

        let window = self.downgrade();
        editor.connect_show_commit(move |root, commit| {
            if let Some(window) = window.upgrade() {
                window.show_commit(root, commit);
            }
        });
        if let Some(action) = self.lookup_action("git-blame").and_downcast::<gio::SimpleAction>() {
            action.set_state(&editor.git_blame_visible().to_variant());
        }
        if let Some(action) = self.lookup_action("spell-check").and_downcast::<gio::SimpleAction>() {
            action.set_state(&editor.spell_check().to_variant());
        }
        self.schedule_git_status();

        let window = self.downgrade();
        editor.connect_definition_click(move |_| {
            if let Some(window) = window.upgrade() {
                window.go_to_definition();
            }
        });

        let window = self.downgrade();
        editor.connect_vim_command(move |editor, command| {
            window.upgrade().map(|w| w.run_vim_command(editor, command)).unwrap_or(false)
        });

        let window = self.downgrade();
        let followed = editor.downgrade();
        editor.connect_format_changed(move || {
            let (Some(window), Some(editor)) = (window.upgrade(), followed.upgrade()) else { return };
            if window.is_following(&editor) {
                window.show_document_state(&editor);
            }
        });

        self.show_document_state(editor);
    }

    /// Carry out a Vim command that concerns files or windows, typed in
    /// `editor`. Returns false for commands it does not handle.
    fn run_vim_command(&self, editor: &EditorView, command: VimCommand) -> bool {
        let Some(tab_view) = self.imp().tab_view.borrow().clone() else { return false };
        match command {
            VimCommand::Write { path: None, .. } => tab_view.save_interactive(editor, |_| {}),
            VimCommand::Write { path: Some(name), force } => {
                let path = self.resolve_vim_path(&name);
                let elsewhere = tab_view.path_of(editor).as_deref() != Some(path.as_path());
                if elsewhere && path.exists() && !force {
                    self.show_message(
                        "File Already Exists",
                        &format!("{} already exists. Use :w! to overwrite it.", path.display()),
                    );
                } else {
                    tab_view.save_to(editor, &path);
                }
            }
            VimCommand::Edit { path: None, force: true } => {
                if let Err(e) = editor.reload() {
                    self.show_message("Could Not Reopen", &e.to_string());
                }
            }
            VimCommand::Edit { path: None, force: false } => self.reload_current(None),
            VimCommand::Edit { path: Some(name), .. } => self.open_file(&self.resolve_vim_path(&name)),
            VimCommand::Quit { force } => tab_view.close_editor(editor, force),
            VimCommand::WriteQuit => {
                let tabs = tab_view.clone();
                let target = editor.clone();
                tab_view.save_interactive(editor, move |saved| {
                    if saved {
                        tabs.close_editor(&target, true);
                    }
                });
            }
            VimCommand::WriteAll => {
                tab_view.resolve_close(tab_view.unsaved_editors(), CloseChoice::Save, |_| {})
            }
            VimCommand::QuitAll { force } => {
                if force {
                    self.imp().close_confirmed.set(true);
                }
                self.close();
            }
            VimCommand::WriteQuitAll => {
                let window = self.clone();
                tab_view.resolve_close(tab_view.unsaved_editors(), CloseChoice::Save, move |saved| {
                    if saved {
                        window.close();
                    }
                });
            }
        }
        true
    }

    /// A path typed in a Vim command: `~` is the home folder, and a relative
    /// path starts from the project folder, as Find in Files does.
    fn resolve_vim_path(&self, name: &str) -> PathBuf {
        let path = match name.strip_prefix("~/") {
            Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
            None => PathBuf::from(name),
        };
        if path.is_absolute() {
            path
        } else {
            self.search_root().join(path)
        }
    }

    /// Turn Vim key bindings on or off, remembering the choice.
    fn set_vim_mode(&self, enabled: bool) {
        let mut settings = Settings::load();
        settings.vim_mode = enabled;
        if let Err(e) = settings.save() {
            log::warn!("Failed to save settings: {}", e);
        }
        self.apply_settings(&settings);
        if let Some(action) = self.lookup_action("vim-mode").and_downcast::<gio::SimpleAction>() {
            action.set_state(&enabled.to_variant());
        }
    }

    /// The project the current document belongs to (see
    /// [`build::project_root`]), the document, and the project's commands:
    /// the user's own if set, otherwise indiEdit's suggestions.
    pub(crate) fn build_context(&self) -> (PathBuf, Option<PathBuf>, Commands) {
        let document = self.current_file_path();
        // The open project's commands, run in its folder, for its documents.
        if let Some(project) = self.project_for(document.as_deref()) {
            // Only commands the user approved (see Project::approved).
            if let Some(commands) = project.approved_commands() {
                return (project.root(), document, commands);
            }
        }
        let root = build::project_root(document.as_deref(), &self.search_root());
        let commands = BuildCommands::load()
            .get(&root)
            .unwrap_or_else(|| build::default_commands(&root, document.as_deref()));
        (root, document, commands)
    }

    /// Fill in `command`'s placeholders, or explain why it cannot run.
    fn prepare_command(&self, what: &str, command: &str, root: &Path, document: Option<&Path>) -> Option<String> {
        if command.trim().is_empty() {
            self.show_message(
                &format!("No {} Command", what),
                &format!(
                    "indiEdit does not know how to {} {}. Set a command in Build \u{25b8} Configure Build Commands.",
                    what.to_lowercase(),
                    root.display()
                ),
            );
            return None;
        }
        match build::expand(command, document, root) {
            Ok(command) => Some(command),
            Err(e) => {
                self.show_message(&format!("Cannot {}", what), &e);
                None
            }
        }
    }

    /// Save the open documents, then build in the Build tab.
    fn build_project(&self) {
        let (root, document, commands) = self.build_context();
        let Some(command) = self.prepare_command("Build", &commands.build, &root, document.as_deref()) else {
            return;
        };
        // Build what is on screen, not what was last saved.
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.auto_save();
        }

        let generation = self.imp().build_generation.get() + 1;
        self.imp().build_generation.set(generation);
        let editors = self.imp().tab_view.borrow().as_ref().map(|t| t.open_files()).unwrap_or_default();
        for (_, editor) in editors {
            editor.show_build_problems(&[]);
            editor.set_build_generation(generation);
        }

        let output = self.imp().build_output.borrow().clone();
        let terminal = self.imp().terminal.borrow().clone();
        if let (Some(output), Some(terminal)) = (output, terminal) {
            let target = self.tools_target();
            let title = |target: &Target| if target.is_box() { format!("Build ({})", target.label()) } else { "Build".to_string() };
            terminal.show_page(&output.widget, &title(&target));
            // Waits in the Build tab for a box to be ready.
            let cancel = if target.is_box() { output.wait_for(&target, &command) } else { Default::default() };
            let (waiting, gone) = (output.clone(), cancel.clone());
            self.when_ready(
                &target,
                Some(&root.clone()),
                Purpose::Build,
                cancel,
                move |window, target| {
                    terminal.show_page(&output.widget, &title(target));
                    if let Err(e) = output.start(target, &command, &root) {
                        window.show_message("Could Not Start the Build", &e.to_string());
                    }
                },
                move |_, problem| {
                    if !waiting.is_waiting_with(&gone) {
                        return;
                    }
                    waiting.give_up(&match problem {
                        Problem::Cancelled => "Build stopped.".to_string(),
                        problem => format!("The build did not start. {}", problem.explain(waiting.place().label())),
                    });
                },
            );
        }
    }

    /// Save the open documents, then run the project in the Run tab.
    fn run_project(&self) {
        let (root, document, commands) = self.build_context();
        let Some(command) = self.prepare_command("Run", &commands.run, &root, document.as_deref()) else {
            return;
        };
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.auto_save();
        }
        let target = self.tools_target();
        let dir = root.clone();
        let run = move |window: &MainWindow, target: &Target| {
            if let Some(terminal) = window.imp().terminal.borrow().as_ref() {
                terminal.run_program(target, &command, &root);
            }
        };
        self.when_ready(&target, Some(&dir), Purpose::Run, Default::default(), run, |_, _| {});
    }

    fn stop_build_and_run(&self) {
        self.stop_waiting_for_boxes();
        if let Some(output) = self.imp().build_output.borrow().as_ref() {
            output.stop();
        }
        if let Some(terminal) = self.imp().terminal.borrow().as_ref() {
            terminal.stop_program();
        }
    }

    fn step_build_problem(&self, forward: bool) {
        let output = self.imp().build_output.borrow().clone();
        if let Some(output) = output {
            output.step(forward);
        }
    }

    /// Open a file a build reported a problem in, at the problem.
    fn open_build_location(&self, path: &Path, line: u32, column: Option<u32>) {
        self.open_file(path);
        let Some(current) = self.current_file_path() else { return };
        if !same_file(&current, path) {
            return;
        }
        if let Some(editor) = self.current_editor() {
            editor.goto_position(line as i32, column);
            editor.focus_text();
        }
    }

    /// When a build finishes, mark its problems in every open document.
    fn mark_build_problems(&self) {
        let editors = self.imp().tab_view.borrow().as_ref().map(|t| t.open_files()).unwrap_or_default();
        for (_, editor) in editors {
            self.mark_build_problems_in(&editor);
        }
    }

    fn mark_build_problems_in(&self, editor: &EditorView) {
        let generation = self.imp().build_generation.get();
        let path = self.imp().tab_view.borrow().as_ref().and_then(|t| t.path_of(editor));
        let found = self.imp().build_output.borrow().as_ref().map(|o| o.found()).unwrap_or_default();
        let problems: Vec<_> = match path {
            Some(path) => found
                .iter()
                .filter(|f| same_file(&f.file, &path))
                .map(|f| (f.diagnostic.line, f.diagnostic.severity, f.diagnostic.message.clone()))
                .collect(),
            None => Vec::new(),
        };
        editor.show_build_problems(&problems);
        editor.set_build_generation(generation);
    }

    /// Edit the project's build and run commands.
    fn show_build_commands_dialog(&self) {
        let (root, document, current) = self.build_context();
        // With a project open (and the document in it), the commands are
        // the project's, kept in its file.
        let in_project = self.project_for(document.as_deref());
        let root = in_project.as_ref().map(|p| p.root()).unwrap_or(root);
        let defaults = build::default_commands(&root, document.as_deref());

        let dialog = gtk4::Window::builder()
            .title("Build Commands")
            .modal(true)
            .transient_for(self)
            .default_width(560)
            .build();
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        content.set_margin_all(16);

        let heading = gtk4::Label::new(Some(&match &in_project {
            Some(project) => format!("Commands for the project \u{201c}{}\u{201d}", project.name),
            None => format!("Commands for {}", root.display()),
        }));
        heading.set_xalign(0.0);
        heading.set_wrap(true);
        heading.add_css_class("heading");
        content.append(&heading);

        let grid = gtk4::Grid::new();
        grid.set_row_spacing(8);
        grid.set_column_spacing(12);
        let build_entry = gtk4::Entry::new();
        build_entry.set_hexpand(true);
        build_entry.set_text(&current.build);
        let run_entry = gtk4::Entry::new();
        run_entry.set_text(&current.run);
        for (row, (label, entry)) in [("Build:", &build_entry), ("Run:", &run_entry)].into_iter().enumerate() {
            let label = gtk4::Label::new(Some(label));
            label.set_xalign(1.0);
            grid.attach(&label, 0, row as i32, 1, 1);
            grid.attach(entry, 1, row as i32, 1, 1);
        }
        content.append(&grid);

        let help = gtk4::Label::new(Some(
            "Commands run with the shell in the project folder. In them, %f is the current file, \
             %d its folder, %e the file without its extension, %n its name, and %p the project folder.",
        ));
        help.set_wrap(true);
        help.set_xalign(0.0);
        help.add_css_class("dim-label");
        content.append(&help);

        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        buttons.set_halign(gtk4::Align::End);
        let defaults_button = gtk4::Button::with_label("Use Suggested");
        let cancel = gtk4::Button::with_label("Cancel");
        let save = gtk4::Button::with_label("Save");
        save.add_css_class("suggested-action");
        buttons.append(&defaults_button);
        buttons.append(&cancel);
        buttons.append(&save);
        content.append(&buttons);
        dialog.set_child(Some(&content));

        let (b, r, d) = (build_entry.clone(), run_entry.clone(), defaults.clone());
        defaults_button.connect_clicked(move |_| {
            b.set_text(&d.build);
            r.set_text(&d.run);
        });
        let dlg = dialog.clone();
        cancel.connect_clicked(move |_| dlg.close());
        let dlg = dialog.clone();
        let window = self.downgrade();
        save.connect_clicked(move |_| {
            let chosen = Commands {
                build: build_entry.text().trim().to_string(),
                run: run_entry.text().trim().to_string(),
            };
            // Matching the suggestions means "follow the suggestions", so a
            // later change to the project (a new build file) is picked up.
            let chosen = (chosen != defaults).then_some(chosen);
            match (&in_project, window.upgrade()) {
                (Some(project), Some(window)) => {
                    let mut project = project.clone();
                    let chosen = chosen.unwrap_or_default();
                    project.build = chosen.build;
                    project.run = chosen.run;
                    match project.save() {
                        Ok(()) => window.adopt_project(project),
                        Err(e) => window.show_message("Build Commands", &format!("The project file could not be saved: {}", e)),
                    }
                }
                _ => {
                    let mut store = BuildCommands::load();
                    store.set(&root, chosen);
                    if let Err(e) = store.save() {
                        log::warn!("Failed to save build commands: {}", e);
                    }
                }
            }
            dlg.close();
        });
        dialog.present();
    }

    fn is_following(&self, editor: &EditorView) -> bool {
        self.imp().followed_editor.upgrade().as_ref() == Some(editor)
    }

    /// Show `editor`'s position, language, encoding, and line ending, and tick
    /// its encoding and line ending in the Document menu.
    fn show_document_state(&self, editor: &EditorView) {
        if let Some(status_bar) = self.imp().status_bar.borrow().as_ref() {
            status_bar.update_from_editor(editor);
        }
        let format = editor.format();
        let set_state = |name: &str, state: &str| {
            if let Some(action) = self.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                action.set_state(&state.to_variant());
            }
        };
        set_state("line-ending", format.line_ending.id());
        set_state("encoding", &format.encoding_id());
        let (use_tabs, columns) = editor.indentation();
        set_state("indent-style", if use_tabs { "tabs" } else { "spaces" });
        set_state("indent-width", &columns.to_string());
    }

    /// Read the current document again as `id` (an encoding from the Document
    /// menu), after confirming if that would discard unsaved changes.
    fn reopen_with_encoding(&self, id: &str) {
        if let Some(choice) = codec::encoding_choice(id) {
            self.reload_current(Some(choice.encoding));
        }
    }

    /// Read the current document from disk again, as `encoding` if given,
    /// after confirming if that would discard unsaved changes.
    fn reload_current(&self, encoding: Option<&'static encoding_rs::Encoding>) {
        let Some(editor) = self.current_editor() else { return };
        let tab_view = self.imp().tab_view.borrow().clone();
        if tab_view.as_ref().and_then(|t| t.path_of(&editor)).is_none() {
            self.show_message(
                "Nothing to Reopen",
                "This document has not been saved to a file yet, so there is nothing to read again.",
            );
            return;
        }

        let window = self.clone();
        let target = editor.clone();
        let reopen = move || {
            let result = match encoding {
                Some(encoding) => target.reload_with_encoding(encoding),
                None => target.reload(),
            };
            match result {
                Ok(()) => window.show_document_state(&target),
                Err(e) => window.show_message("Could Not Reopen", &e.to_string()),
            }
        };
        if !editor.is_modified() {
            reopen();
            return;
        }
        let name = tab_view.map(|t| t.title_of(&editor)).unwrap_or_default();
        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(format!("Discard changes to \u{201c}{}\u{201d} and reopen it?", name))
            .detail("Reopening reads the file from disk again, so your unsaved changes will be lost.")
            .buttons(["Cancel", "Discard and Reopen"])
            .cancel_button(0)
            .default_button(0)
            .build();
        dialog.choose(Some(self), gio::Cancellable::NONE, move |result| {
            if matches!(result, Ok(1)) {
                reopen();
            }
        });
    }

    fn create_header_bar(&self) -> gtk4::HeaderBar {
        let header = gtk4::HeaderBar::new();

        // A button to show or hide the sidebar, at the end of the bar on the
        // sidebar's side (only one of the two shows).
        let sidebar_toggle = |icon: &str| {
            let button = gtk4::ToggleButton::new();
            button.set_icon_name(icon);
            crate::app::shortcut_tooltip(&button, "Show Sidebar", "win.toggle-sidebar");
            button.set_action_name(Some("win.toggle-sidebar"));
            button
        };
        let left_toggle = sidebar_toggle("sidebar-show-symbolic");
        let right_toggle = sidebar_toggle("sidebar-show-right-symbolic");
        header.pack_start(&left_toggle);

        let new_btn = gtk4::Button::from_icon_name("document-new-symbolic");
        crate::app::shortcut_tooltip(&new_btn, "New File", "win.new-file");
        new_btn.set_action_name(Some("win.new-file"));
        header.pack_start(&new_btn);

        let open_btn = gtk4::Button::from_icon_name("document-open-symbolic");
        crate::app::shortcut_tooltip(&open_btn, "Open File", "win.open-file");
        open_btn.set_action_name(Some("win.open-file"));
        header.pack_start(&open_btn);

        let save_btn = gtk4::Button::from_icon_name("document-save-symbolic");
        crate::app::shortcut_tooltip(&save_btn, "Save", "win.save-file");
        save_btn.set_action_name(Some("win.save-file"));
        header.pack_start(&save_btn);

        let menu_btn = gtk4::MenuButton::new();
        menu_btn.set_icon_name("open-menu-symbolic");
        menu_btn.set_tooltip_text(Some("Main Menu"));

        let menu = gio::Menu::new();

        let file_section = gio::Menu::new();
        file_section.append(Some("New Window"), Some("app.new-window"));
        file_section.append(Some("Save As..."), Some("win.save-file-as"));
        menu.append_section(None, &file_section);

        let edit_section = gio::Menu::new();
        edit_section.append(Some("Find..."), Some("win.find"));
        edit_section.append(Some("Find and Replace..."), Some("win.find-replace"));
        edit_section.append(Some("Find in Files..."), Some("win.find-in-files"));
        edit_section.append(Some("Replace in Files..."), Some("win.replace-in-files"));
        edit_section.append(Some("Go to Line..."), Some("win.goto-line"));
        menu.append_section(None, &edit_section);

        let view_section = gio::Menu::new();
        view_section.append(Some("Show Sidebar"), Some("win.toggle-sidebar"));
        view_section.append(Some("Toggle Terminal"), Some("win.toggle-terminal"));
        view_section.append(Some("Focus Mode"), Some("win.focus-mode"));
        view_section.append(Some("Split Horizontally"), Some("win.split-horizontal"));
        view_section.append(Some("Split Vertically"), Some("win.split-vertical"));
        menu.append_section(None, &view_section);

        let app_section = gio::Menu::new();
        app_section.append(Some("Preferences"), Some("app.preferences"));
        app_section.append(Some("Keyboard Shortcuts"), Some("win.show-shortcuts"));
        app_section.append(Some("About indiEdit"), Some("app.about"));
        menu.append_section(None, &app_section);

        menu_btn.set_menu_model(Some(&menu));
        header.pack_end(&menu_btn);
        header.pack_end(&right_toggle);
        self.imp().sidebar_toggles.replace(Some((left_toggle, right_toggle)));

        header
    }

    fn create_menu_bar(&self) -> gtk4::PopoverMenuBar {
        let menu = gio::Menu::new();

        // File menu
        let file_menu = gio::Menu::new();
        file_menu.append(Some("New"), Some("win.new-file"));
        file_menu.append(Some("New Window"), Some("app.new-window"));
        file_menu.append(Some("Open..."), Some("win.open-file"));
        file_menu.append(Some("Open Location..."), Some("win.open-location"));

        // Recent Files submenu
        let recent_files_menu = gio::Menu::new();
        self.imp().recent_files_menu.replace(Some(recent_files_menu.clone()));
        file_menu.append_submenu(Some("Open Recent"), &recent_files_menu);
        self.populate_recent_files_menu();

        let file_save_section = gio::Menu::new();
        file_save_section.append(Some("Save"), Some("win.save-file"));
        file_save_section.append(Some("Save As..."), Some("win.save-file-as"));
        file_menu.append_section(None, &file_save_section);

        let file_print_section = gio::Menu::new();
        file_print_section.append(Some("Print..."), Some("win.print"));
        file_menu.append_section(None, &file_print_section);

        let file_close_section = gio::Menu::new();
        file_close_section.append(Some("Close Tab"), Some("win.close-tab"));
        file_close_section.append(Some("Quit"), Some("app.quit"));
        file_menu.append_section(None, &file_close_section);

        menu.append_submenu(Some("File"), &file_menu);

        // Edit menu
        let edit_menu = gio::Menu::new();
        edit_menu.append(Some("Undo"), Some("win.undo"));
        edit_menu.append(Some("Redo"), Some("win.redo"));

        let edit_clipboard = gio::Menu::new();
        edit_clipboard.append(Some("Cut"), Some("win.cut"));
        edit_clipboard.append(Some("Copy"), Some("win.copy"));
        edit_clipboard.append(Some("Copy as Rich Text"), Some("win.copy-rich-text"));
        edit_clipboard.append(Some("Paste"), Some("win.paste"));
        edit_menu.append_section(None, &edit_clipboard);

        let edit_selection = gio::Menu::new();
        edit_selection.append(Some("Select All"), Some("win.select-all"));
        let cursors_menu = gio::Menu::new();
        let cursors_add = gio::Menu::new();
        cursors_add.append(Some("Add Cursor Above"), Some("win.add-cursor-above"));
        cursors_add.append(Some("Add Cursor Below"), Some("win.add-cursor-below"));
        cursors_menu.append_section(None, &cursors_add);
        let cursors_select = gio::Menu::new();
        cursors_select.append(Some("Add Next Occurrence"), Some("win.add-next-occurrence"));
        cursors_select.append(Some("Select All Occurrences"), Some("win.select-all-occurrences"));
        cursors_select.append(Some("Split Selection into Lines"), Some("win.split-selection-into-lines"));
        cursors_menu.append_section(None, &cursors_select);
        let cursors_one = gio::Menu::new();
        cursors_one.append(Some("Single Cursor"), Some("win.single-cursor"));
        cursors_menu.append_section(None, &cursors_one);
        edit_selection.append_submenu(Some("Multiple Cursors"), &cursors_menu);
        edit_menu.append_section(None, &edit_selection);

        let edit_lines = gio::Menu::new();
        edit_lines.append(Some("Duplicate Line"), Some("win.duplicate-line"));
        edit_lines.append(Some("Delete Line"), Some("win.delete-line"));
        edit_lines.append(Some("Move Line Up"), Some("win.move-line-up"));
        edit_lines.append(Some("Move Line Down"), Some("win.move-line-down"));
        edit_menu.append_section(None, &edit_lines);

        let edit_code = gio::Menu::new();
        edit_code.append(Some("Toggle Comment"), Some("win.toggle-comment"));
        edit_code.append(Some("Indent"), Some("win.indent"));
        edit_code.append(Some("Unindent"), Some("win.unindent"));
        edit_menu.append_section(None, &edit_code);

        let macros_menu = gio::Menu::new();
        let macros_record = gio::Menu::new();
        macros_record.append(Some("Record Macro"), Some("win.record-macro"));
        macros_record.append(Some("Play Macro"), Some("win.play-macro"));
        macros_record.append(Some("Play Macro Repeatedly\u{2026}"), Some("win.play-macro-repeatedly"));
        macros_menu.append_section(None, &macros_record);
        let macros_saved = gio::Menu::new();
        macros_saved.append(Some("Save Macro\u{2026}"), Some("win.save-macro"));
        let saved_macros_menu = gio::Menu::new();
        self.imp().saved_macros_menu.replace(Some(saved_macros_menu.clone()));
        macros_saved.append_submenu(Some("Saved Macros"), &saved_macros_menu);
        macros_saved.append(Some("Edit Macros"), Some("win.edit-macros"));
        macros_menu.append_section(None, &macros_saved);
        self.populate_saved_macros_menu();

        let edit_snippets = gio::Menu::new();
        let snippets_menu = gio::Menu::new();
        snippets_menu.append(Some("Insert Snippet\u{2026}"), Some("win.insert-snippet"));
        snippets_menu.append(Some("New Snippet from Selection\u{2026}"), Some("win.new-snippet"));
        snippets_menu.append(Some("Edit Snippets"), Some("win.edit-snippets"));
        edit_snippets.append_submenu(Some("Snippets"), &snippets_menu);
        edit_snippets.append_submenu(Some("Macros"), &macros_menu);
        edit_menu.append_section(None, &edit_snippets);

        let edit_prefs = gio::Menu::new();
        edit_prefs.append(Some("Preferences"), Some("app.preferences"));
        edit_menu.append_section(None, &edit_prefs);

        menu.append_submenu(Some("Edit"), &edit_menu);

        // Text menu (BBEdit-style text transformations)
        let text_menu = gio::Menu::new();

        let case_menu = gio::Menu::new();
        case_menu.append(Some("UPPERCASE"), Some("win.text-uppercase"));
        case_menu.append(Some("lowercase"), Some("win.text-lowercase"));
        case_menu.append(Some("Title Case"), Some("win.text-title-case"));
        case_menu.append(Some("Toggle Case"), Some("win.text-toggle-case"));
        text_menu.append_submenu(Some("Change Case"), &case_menu);

        let lines_menu = gio::Menu::new();
        lines_menu.append(Some("Sort Lines"), Some("win.text-sort"));
        lines_menu.append(Some("Sort Lines (Descending)"), Some("win.text-sort-desc"));
        lines_menu.append(Some("Sort Lines..."), Some("win.text-sort-dialog"));
        lines_menu.append(Some("Process Lines..."), Some("win.text-process-lines"));
        lines_menu.append(Some("Remove Duplicate Lines"), Some("win.text-dedup"));
        lines_menu.append(Some("Reverse Lines"), Some("win.text-reverse"));
        lines_menu.append(Some("Add Line Numbers"), Some("win.text-add-line-numbers"));
        lines_menu.append(Some("Remove Line Numbers"), Some("win.text-remove-line-numbers"));
        lines_menu.append(Some("Prefix/Suffix Lines..."), Some("win.text-prefix-suffix"));
        text_menu.append_submenu(Some("Lines"), &lines_menu);

        let whitespace_menu = gio::Menu::new();
        whitespace_menu.append(Some("Hard Wrap"), Some("win.text-hard-wrap"));
        whitespace_menu.append(Some("Remove Line Breaks"), Some("win.text-remove-line-breaks"));
        whitespace_menu.append(Some("Trim Trailing Whitespace"), Some("win.text-trim-trailing"));
        whitespace_menu.append(Some("Entab (Spaces to Tabs)"), Some("win.text-entab"));
        whitespace_menu.append(Some("Detab (Tabs to Spaces)"), Some("win.text-detab"));
        whitespace_menu.append(Some("Zap Gremlins (Invisible Characters)"), Some("win.text-zap-gremlins"));
        text_menu.append_submenu(Some("Whitespace"), &whitespace_menu);

        let quotes_menu = gio::Menu::new();
        quotes_menu.append(Some("Straighten Quotes"), Some("win.text-straighten-quotes"));
        quotes_menu.append(Some("Educate Quotes"), Some("win.text-educate-quotes"));
        text_menu.append_submenu(Some("Quotes"), &quotes_menu);

        let text_tools_section = gio::Menu::new();
        text_tools_section.append(Some("Columns..."), Some("win.text-columns"));
        text_tools_section.append(Some("Text Factory..."), Some("win.text-factory"));
        text_menu.append_section(None, &text_tools_section);

        menu.append_submenu(Some("Text"), &text_menu);

        // Markup menu (HTML/web authoring)
        let markup_menu = gio::Menu::new();

        let markup_inline = gio::Menu::new();
        markup_inline.append(Some("Bold"), Some("win.markup-bold"));
        markup_inline.append(Some("Italic"), Some("win.markup-italic"));
        markup_inline.append(Some("Code"), Some("win.markup-code"));
        markup_inline.append(Some("Link"), Some("win.markup-anchor"));
        markup_menu.append_section(None, &markup_inline);

        let markup_block = gio::Menu::new();
        markup_block.append(Some("Paragraph"), Some("win.markup-p"));
        markup_block.append(Some("Heading 1"), Some("win.markup-h1"));
        markup_block.append(Some("Heading 2"), Some("win.markup-h2"));
        markup_block.append(Some("Heading 3"), Some("win.markup-h3"));
        markup_block.append(Some("Unordered List"), Some("win.markup-ul"));
        markup_block.append(Some("List Item"), Some("win.markup-li"));
        markup_block.append(Some("Blockquote"), Some("win.markup-blockquote"));
        markup_block.append(Some("Preformatted"), Some("win.markup-pre"));
        markup_menu.append_section(None, &markup_block);

        let markup_insert = gio::Menu::new();
        markup_insert.append(Some("Line Break"), Some("win.markup-br"));
        markup_insert.append(Some("Horizontal Rule"), Some("win.markup-hr"));
        markup_insert.append(Some("Close Current Tag"), Some("win.markup-close-tag"));
        markup_insert.append(Some("HTML Entities..."), Some("win.markup-entities"));
        markup_menu.append_section(None, &markup_insert);

        menu.append_submenu(Some("Markup"), &markup_menu);

        // Search menu
        let search_menu = gio::Menu::new();
        search_menu.append(Some("Find..."), Some("win.find"));
        search_menu.append(Some("Find and Replace..."), Some("win.find-replace"));
        search_menu.append(Some("Find Next"), Some("win.find-next"));
        search_menu.append(Some("Find Previous"), Some("win.find-previous"));
        search_menu.append(Some("Find in Files..."), Some("win.find-in-files"));
        search_menu.append(Some("Replace in Files..."), Some("win.replace-in-files"));
        search_menu.append(Some("Find Differences..."), Some("win.find-differences"));

        let search_nav = gio::Menu::new();
        search_nav.append(Some("Go to Line..."), Some("win.goto-line"));
        search_nav.append(Some("Go to Symbol..."), Some("win.goto-symbol"));
        search_menu.append_section(None, &search_nav);

        let bookmarks = gio::Menu::new();
        bookmarks.append(Some("Toggle Bookmark"), Some("win.toggle-bookmark"));
        bookmarks.append(Some("Next Bookmark"), Some("win.next-bookmark"));
        bookmarks.append(Some("Previous Bookmark"), Some("win.previous-bookmark"));
        bookmarks.append(Some("Clear Bookmarks"), Some("win.clear-bookmarks"));
        search_menu.append_section(None, &bookmarks);

        menu.append_submenu(Some("Search"), &search_menu);

        // View menu
        let view_menu = gio::Menu::new();
        view_menu.append(Some("Show Sidebar"), Some("win.toggle-sidebar"));
        view_menu.append(Some("Toggle Terminal"), Some("win.toggle-terminal"));
        view_menu.append(Some("Toggle Preview"), Some("win.toggle-preview"));
        view_menu.append(Some("Focus Mode"), Some("win.focus-mode"));
        view_menu.append(Some("Vi Mode"), Some("win.vim-mode"));

        let view_split = gio::Menu::new();
        view_split.append(Some("Split Horizontally"), Some("win.split-horizontal"));
        view_split.append(Some("Split Vertically"), Some("win.split-vertical"));
        view_split.append(Some("Unsplit"), Some("win.unsplit"));
        view_split.append(Some("Focus Other Pane"), Some("win.focus-other-pane"));
        view_split.append(Some("Move Tab to Other Pane"), Some("win.move-to-other-pane"));
        view_menu.append_section(None, &view_split);

        let view_zoom = gio::Menu::new();
        view_zoom.append(Some("Zoom In"), Some("win.zoom-in"));
        view_zoom.append(Some("Zoom Out"), Some("win.zoom-out"));
        view_zoom.append(Some("Reset Zoom"), Some("win.zoom-reset"));
        view_menu.append_section(None, &view_zoom);

        let view_fold = gio::Menu::new();
        view_fold.append(Some("Fold Current Block"), Some("win.fold-current"));
        view_fold.append(Some("Unfold All"), Some("win.unfold-all"));
        view_menu.append_section(None, &view_fold);

        menu.append_submenu(Some("View"), &view_menu);

        // Document menu: how the current file is highlighted and stored on disk.
        let document_menu = gio::Menu::new();
        document_menu.append(Some("Language..."), Some("win.choose-language"));

        let endings_menu = gio::Menu::new();
        for ending in LineEnding::ALL {
            endings_menu.append(
                Some(ending.menu_label()),
                Some(&format!("win.line-ending::{}", ending.id())),
            );
        }
        document_menu.append_submenu(Some("Line Endings"), &endings_menu);

        let indent_menu = gio::Menu::new();
        let indent_style = gio::Menu::new();
        indent_style.append(Some("Indent with Spaces"), Some("win.indent-style::spaces"));
        indent_style.append(Some("Indent with Tabs"), Some("win.indent-style::tabs"));
        indent_menu.append_section(None, &indent_style);
        let indent_widths = gio::Menu::new();
        for width in INDENT_WIDTHS {
            indent_widths.append(
                Some(&format!("Width: {}", width)),
                Some(&format!("win.indent-width::{}", width)),
            );
        }
        indent_menu.append_section(None, &indent_widths);
        document_menu.append_submenu(Some("Indentation"), &indent_menu);

        let encoding_menu = gio::Menu::new();
        let reopen_menu = gio::Menu::new();
        for choice in codec::ENCODINGS {
            encoding_menu.append(Some(choice.menu_label), Some(&format!("win.encoding::{}", choice.id)));
            // A byte order mark makes no difference to how a file is read.
            if !(choice.bom && choice.encoding == encoding_rs::UTF_8) {
                reopen_menu.append(
                    Some(choice.menu_label),
                    Some(&format!("win.reopen-with-encoding::{}", choice.id)),
                );
            }
        }
        document_menu.append_submenu(Some("Encoding"), &encoding_menu);
        document_menu.append_submenu(Some("Reopen with Encoding"), &reopen_menu);

        let spelling = gio::Menu::new();
        spelling.append(Some("Check Spelling"), Some("win.spell-check"));
        let languages = gio::Menu::new();
        let installed = crate::editor::spell_view::installed();
        if installed.is_empty() {
            languages.append(Some("No dictionaries installed (install hunspell-en-us, say)"), Some("win.no-dictionaries"));
        }
        languages.append(Some("Your Language"), Some("win.spell-language::"));
        for dictionary in &installed {
            let item = gio::MenuItem::new(Some(&dictionary.language), None);
            item.set_action_and_target_value(Some("win.spell-language"), Some(&dictionary.language.to_variant()));
            languages.append_item(&item);
        }
        spelling.append_submenu(Some("Spelling Language"), &languages);
        document_menu.append_section(None, &spelling);

        let reload_section = gio::Menu::new();
        reload_section.append(Some("Reload from Disk"), Some("win.reload-file"));
        document_menu.append_section(None, &reload_section);

        menu.append_submenu(Some("Document"), &document_menu);

        // Code menu: what language servers know about the code.
        let code_menu = gio::Menu::new();
        let code_nav = gio::Menu::new();
        code_nav.append(Some("Go to Symbol in Project..."), Some("win.workspace-symbols"));
        code_nav.append(Some("Go to Definition"), Some("win.go-to-definition"));
        code_nav.append(Some("Find References"), Some("win.find-references"));
        code_nav.append(Some("Go Back"), Some("win.go-back"));
        code_nav.append(Some("Problems"), Some("win.show-problems"));
        code_menu.append_section(None, &code_nav);
        let code_edit = gio::Menu::new();
        code_edit.append(Some("Quick Fix..."), Some("win.quick-fix"));
        code_edit.append(Some("Show Completions"), Some("win.show-completions"));
        code_edit.append(Some("Show Signature Hints"), Some("win.signature-help"));
        code_edit.append(Some("Rename Symbol..."), Some("win.rename-symbol"));
        code_edit.append(Some("Format Document"), Some("win.format-document"));
        code_menu.append_section(None, &code_edit);
        let code_server = gio::Menu::new();
        code_server.append(Some("Restart Language Server"), Some("win.restart-language-server"));
        code_server.append(Some("Configure Language Servers..."), Some("win.configure-language-servers"));
        code_menu.append_section(None, &code_server);
        menu.append_submenu(Some("Code"), &code_menu);

        // Project menu
        let project_menu = gio::Menu::new();
        let project_open = gio::Menu::new();
        project_open.append(Some("New Project..."), Some("win.new-project"));
        project_open.append(Some("Open Project..."), Some("win.open-project"));
        let recent_projects_menu = gio::Menu::new();
        self.imp().recent_projects_menu.replace(Some(recent_projects_menu.clone()));
        project_open.append_submenu(Some("Open Recent Project"), &recent_projects_menu);
        project_menu.append_section(None, &project_open);
        let project_files = gio::Menu::new();
        project_files.append(Some("Go to File..."), Some("win.go-to-file"));
        project_menu.append_section(None, &project_files);
        let project_manage = gio::Menu::new();
        project_manage.append(Some("Project Settings..."), Some("win.project-settings"));
        project_manage.append(Some("Close Project"), Some("win.close-project"));
        project_menu.append_section(None, &project_manage);
        menu.append_submenu(Some("Project"), &project_menu);
        self.populate_recent_projects_menu();

        // Build menu
        let build_menu = gio::Menu::new();
        let build_run = gio::Menu::new();
        build_run.append(Some("Build"), Some("win.build"));
        build_run.append(Some("Run"), Some("win.run"));
        build_run.append(Some("Stop"), Some("win.stop"));
        build_menu.append_section(None, &build_run);
        let build_nav = gio::Menu::new();
        build_nav.append(Some("Next Problem"), Some("win.next-error"));
        build_nav.append(Some("Previous Problem"), Some("win.previous-error"));
        build_menu.append_section(None, &build_nav);
        let build_config = gio::Menu::new();
        build_config.append(Some("Configure Build Commands..."), Some("win.configure-build"));
        build_menu.append_section(None, &build_config);
        menu.append_submenu(Some("Build"), &build_menu);

        // Debug menu
        let debug_menu = gio::Menu::new();
        let debug_run = gio::Menu::new();
        debug_run.append(Some("Start or Continue Debugging"), Some("win.debug-start"));
        debug_run.append(Some("Pause"), Some("win.debug-pause"));
        debug_run.append(Some("Step Over"), Some("win.debug-step-over"));
        debug_run.append(Some("Step Into"), Some("win.debug-step-in"));
        debug_run.append(Some("Step Out"), Some("win.debug-step-out"));
        debug_run.append(Some("Stop Debugging"), Some("win.debug-stop"));
        debug_menu.append_section(None, &debug_run);
        let debug_marks = gio::Menu::new();
        debug_marks.append(Some("Toggle Breakpoint"), Some("win.toggle-breakpoint"));
        debug_marks.append(Some("Remove All Breakpoints"), Some("win.clear-breakpoints"));
        debug_menu.append_section(None, &debug_marks);
        let debug_config = gio::Menu::new();
        debug_config.append(Some("Debug Settings..."), Some("win.debug-settings"));
        debug_menu.append_section(None, &debug_config);
        menu.append_submenu(Some("Debug"), &debug_menu);

        // Git menu
        let git_menu = gio::Menu::new();
        let git_view = gio::Menu::new();
        git_view.append(Some("Compare with Last Commit"), Some("win.git-compare"));
        git_view.append(Some("Show Blame"), Some("win.git-blame"));
        git_menu.append_section(None, &git_view);
        let git_changes = gio::Menu::new();
        git_changes.append(Some("Next Change"), Some("win.git-next-change"));
        git_changes.append(Some("Previous Change"), Some("win.git-previous-change"));
        git_changes.append(Some("Revert Change"), Some("win.git-revert"));
        git_menu.append_section(None, &git_changes);
        menu.append_submenu(Some("Git"), &git_menu);

        // Help menu
        // Tools menu: the command palette, filters, scripts and plugins.
        let tools_menu = gio::Menu::new();
        let tools_main = gio::Menu::new();
        tools_main.append(Some("Command Palette..."), Some("win.command-palette"));
        tools_main.append(Some("Apply Filter..."), Some("win.apply-filter"));
        tools_menu.append_section(None, &tools_main);
        let scripts_section = gio::Menu::new();
        self.imp().scripts_menu.replace(Some(scripts_section.clone()));
        tools_menu.append_section(Some("Scripts"), &scripts_section);
        let tools_folders = gio::Menu::new();
        tools_folders.append(Some("Open Scripts Folder"), Some("win.open-scripts-folder"));
        tools_folders.append(Some("Open Plugins Folder"), Some("win.open-plugins-folder"));
        tools_menu.append_section(None, &tools_folders);
        menu.append_submenu(Some("Tools"), &tools_menu);

        let help_menu = gio::Menu::new();
        help_menu.append(Some("Keyboard Shortcuts"), Some("win.show-shortcuts"));
        help_menu.append(Some("Check for Updates"), Some("win.check-for-updates"));
        let help_about = gio::Menu::new();
        help_about.append(Some("Support indiEdit"), Some("win.support"));
        help_about.append(Some("About indiEdit"), Some("app.about"));
        help_menu.append_section(None, &help_about);
        menu.append_submenu(Some("Help"), &help_menu);

        self.imp().menu_model.replace(Some(menu.clone()));
        gtk4::PopoverMenuBar::from_model(Some(&menu))
    }

    fn setup_actions(&self) {
        let action_new = gio::ActionEntry::builder("new-file")
            .activate(|win: &Self, _, _| {
                win.new_file();
            })
            .build();

        let action_open = gio::ActionEntry::builder("open-file")
            .activate(|win: &Self, _, _| {
                win.show_open_dialog();
            })
            .build();

        let action_open_location = gio::ActionEntry::builder("open-location")
            .activate(|win: &Self, _, _| {
                win.show_open_location();
            })
            .build();

        let action_save = gio::ActionEntry::builder("save-file")
            .activate(|win: &Self, _, _| {
                win.save_current_file();
            })
            .build();

        let action_save_as = gio::ActionEntry::builder("save-file-as")
            .activate(|win: &Self, _, _| {
                win.show_save_as_dialog();
            })
            .build();

        let action_close_tab = gio::ActionEntry::builder("close-tab")
            .activate(|win: &Self, _, _| {
                win.close_current_tab();
            })
            .build();

        let action_find = gio::ActionEntry::builder("find")
            .activate(|win: &Self, _, _| {
                win.show_search(false);
            })
            .build();

        let action_find_next = gio::ActionEntry::builder("find-next")
            .activate(|win: &Self, _, _| win.find_again(true))
            .build();
        let action_find_previous = gio::ActionEntry::builder("find-previous")
            .activate(|win: &Self, _, _| win.find_again(false))
            .build();

        let action_find_replace = gio::ActionEntry::builder("find-replace")
            .activate(|win: &Self, _, _| {
                win.show_search(true);
            })
            .build();

        let action_find_in_files = gio::ActionEntry::builder("find-in-files")
            .activate(|win: &Self, _, _| {
                win.show_find_in_files();
            })
            .build();

        let action_replace_in_files = gio::ActionEntry::builder("replace-in-files")
            .activate(|win: &Self, _, _| win.show_replace_in_files())
            .build();
        self.add_action_entries([action_replace_in_files]);

        let action_goto_line = gio::ActionEntry::builder("goto-line")
            .activate(|win: &Self, _, _| {
                win.show_goto_line();
            })
            .build();

        let action_choose_language = gio::ActionEntry::builder("choose-language")
            .activate(|win: &Self, _, _| {
                win.show_language_picker();
            })
            .build();

        // On while the sidebar shows, so its menu item and header bar button
        // show that.
        let action_toggle_sidebar = gio::ActionEntry::builder("toggle-sidebar")
            .state(true.to_variant())
            .activate(|win: &Self, _, _| {
                win.toggle_sidebar();
            })
            .build();

        let action_toggle_terminal = gio::ActionEntry::builder("toggle-terminal")
            .activate(|win: &Self, _, _| {
                win.toggle_terminal();
            })
            .build();

        let action_split_h = gio::ActionEntry::builder("split-horizontal")
            .activate(|win: &Self, _, _| {
                win.split_view(gtk4::Orientation::Horizontal);
            })
            .build();

        let action_split_v = gio::ActionEntry::builder("split-vertical")
            .activate(|win: &Self, _, _| {
                win.split_view(gtk4::Orientation::Vertical);
            })
            .build();

        let action_unsplit = gio::ActionEntry::builder("unsplit")
            .activate(|win: &Self, _, _| {
                win.unsplit_view();
            })
            .build();

        let action_focus_other = gio::ActionEntry::builder("focus-other-pane")
            .activate(|win: &Self, _, _| {
                win.focus_other_pane();
            })
            .build();

        let action_move_to_other = gio::ActionEntry::builder("move-to-other-pane")
            .activate(|win: &Self, _, _| {
                win.move_to_other_pane();
            })
            .build();

        let action_next_tab = gio::ActionEntry::builder("next-tab")
            .activate(|win: &Self, _, _| {
                win.next_tab();
            })
            .build();

        let action_prev_tab = gio::ActionEntry::builder("prev-tab")
            .activate(|win: &Self, _, _| {
                win.prev_tab();
            })
            .build();

        let action_show_shortcuts = gio::ActionEntry::builder("show-shortcuts")
            .activate(|win: &Self, _, _| {
                win.show_shortcuts_dialog();
            })
            .build();

        let action_support = gio::ActionEntry::builder("support")
            .activate(|win: &Self, _, _| {
                win.open_web_page(SUPPORT_PAGE);
            })
            .build();

        let action_check_for_updates = gio::ActionEntry::builder("check-for-updates")
            .activate(|win: &Self, _, _| {
                win.check_for_updates(true);
            })
            .build();

        let action_zoom_in = gio::ActionEntry::builder("zoom-in")
            .activate(|win: &Self, _, _| {
                win.zoom(1);
            })
            .build();

        let action_zoom_out = gio::ActionEntry::builder("zoom-out")
            .activate(|win: &Self, _, _| {
                win.zoom(-1);
            })
            .build();

        let action_zoom_reset = gio::ActionEntry::builder("zoom-reset")
            .activate(|win: &Self, _, _| {
                win.zoom_reset();
            })
            .build();

        // Edit actions
        let action_undo = gio::ActionEntry::builder("undo")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.undo());
            })
            .build();

        let action_redo = gio::ActionEntry::builder("redo")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.redo());
            })
            .build();

        let action_cut = gio::ActionEntry::builder("cut")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.cut());
            })
            .build();

        let action_copy = gio::ActionEntry::builder("copy")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.copy());
            })
            .build();
        let action_copy_rich_text = gio::ActionEntry::builder("copy-rich-text")
            .activate(|win: &Self, _, _| win.copy_rich_text())
            .build();

        let action_paste = gio::ActionEntry::builder("paste")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.paste());
            })
            .build();

        let action_select_all = gio::ActionEntry::builder("select-all")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.select_all());
            })
            .build();

        let action_duplicate_line = gio::ActionEntry::builder("duplicate-line")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.duplicate_line());
            })
            .build();

        let action_delete_line = gio::ActionEntry::builder("delete-line")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.delete_line());
            })
            .build();

        let action_move_line_up = gio::ActionEntry::builder("move-line-up")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.move_line_up());
            })
            .build();

        let action_move_line_down = gio::ActionEntry::builder("move-line-down")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.move_line_down());
            })
            .build();

        let action_toggle_comment = gio::ActionEntry::builder("toggle-comment")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.toggle_comment());
            })
            .build();

        let action_indent = gio::ActionEntry::builder("indent")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.indent());
            })
            .build();

        let action_unindent = gio::ActionEntry::builder("unindent")
            .activate(|win: &Self, _, _| {
                win.editor_action(|editor| editor.unindent());
            })
            .build();

        let action_insert_snippet = gio::ActionEntry::builder("insert-snippet")
            .activate(|win: &Self, _, _| {
                win.show_insert_snippet();
            })
            .build();

        let action_new_snippet = gio::ActionEntry::builder("new-snippet")
            .activate(|win: &Self, _, _| {
                win.show_new_snippet();
            })
            .build();

        let action_edit_snippets = gio::ActionEntry::builder("edit-snippets")
            .activate(|win: &Self, _, _| {
                win.edit_snippets();
            })
            .build();

        let action_clear_recent = gio::ActionEntry::builder("clear-recent-files")
            .activate(|win: &Self, _, _| {
                win.clear_recent_files();
            })
            .build();

        let action_print = gio::ActionEntry::builder("print")
            .activate(|win: &Self, _, _| {
                win.print_current_file();
            })
            .build();

        // Text transformation actions (BBEdit-style Text menu)
        use crate::editor::transforms as tx;

        let action_text_uppercase = gio::ActionEntry::builder("text-uppercase")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(false, tx::to_uppercase)))
            .build();
        let action_text_lowercase = gio::ActionEntry::builder("text-lowercase")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(false, tx::to_lowercase)))
            .build();
        let action_text_title_case = gio::ActionEntry::builder("text-title-case")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(false, tx::to_title_case)))
            .build();
        let action_text_toggle_case = gio::ActionEntry::builder("text-toggle-case")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(false, tx::toggle_case)))
            .build();

        let action_text_sort = gio::ActionEntry::builder("text-sort")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(true, |t| tx::sort_lines(t, false, false, false))))
            .build();
        let action_text_sort_desc = gio::ActionEntry::builder("text-sort-desc")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(true, |t| tx::sort_lines(t, true, false, false))))
            .build();
        let action_text_dedup = gio::ActionEntry::builder("text-dedup")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(true, |t| tx::remove_duplicate_lines(t, false))))
            .build();
        let action_text_reverse = gio::ActionEntry::builder("text-reverse")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(true, tx::reverse_lines)))
            .build();
        let action_text_add_line_numbers = gio::ActionEntry::builder("text-add-line-numbers")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(true, tx::add_line_numbers)))
            .build();
        let action_text_remove_line_numbers = gio::ActionEntry::builder("text-remove-line-numbers")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(true, tx::remove_line_numbers)))
            .build();
        let action_text_prefix_suffix = gio::ActionEntry::builder("text-prefix-suffix")
            .activate(|win: &Self, _, _| win.show_prefix_suffix_dialog())
            .build();

        let action_text_hard_wrap = gio::ActionEntry::builder("text-hard-wrap")
            .activate(|win: &Self, _, _| win.editor_action(|e| {
                let width = Settings::load().right_margin_position as usize;
                e.apply_transform(true, move |t| tx::hard_wrap(t, width));
            }))
            .build();
        let action_text_remove_line_breaks = gio::ActionEntry::builder("text-remove-line-breaks")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(true, tx::remove_line_breaks)))
            .build();
        let action_text_trim_trailing = gio::ActionEntry::builder("text-trim-trailing")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(true, tx::trim_trailing_whitespace)))
            .build();
        let action_text_entab = gio::ActionEntry::builder("text-entab")
            .activate(|win: &Self, _, _| win.editor_action(|e| {
                let tw = e.tab_width();
                e.apply_transform(true, move |t| tx::entab(t, tw));
            }))
            .build();
        let action_text_detab = gio::ActionEntry::builder("text-detab")
            .activate(|win: &Self, _, _| win.editor_action(|e| {
                let tw = e.tab_width();
                e.apply_transform(true, move |t| tx::detab(t, tw));
            }))
            .build();
        let action_text_zap_gremlins = gio::ActionEntry::builder("text-zap-gremlins")
            .activate(|win: &Self, _, _| win.editor_action(zap_gremlins))
            .build();

        let action_text_straighten_quotes = gio::ActionEntry::builder("text-straighten-quotes")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(false, tx::straighten_quotes)))
            .build();
        let action_text_educate_quotes = gio::ActionEntry::builder("text-educate-quotes")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.apply_transform(false, tx::educate_quotes)))
            .build();

        let action_text_sort_dialog = gio::ActionEntry::builder("text-sort-dialog")
            .activate(|win: &Self, _, _| win.show_sort_dialog())
            .build();
        let action_text_process_lines = gio::ActionEntry::builder("text-process-lines")
            .activate(|win: &Self, _, _| win.show_process_lines_dialog())
            .build();
        let action_text_columns = gio::ActionEntry::builder("text-columns")
            .activate(|win: &Self, _, _| win.show_columns_dialog())
            .build();
        let action_text_factory = gio::ActionEntry::builder("text-factory")
            .activate(|win: &Self, _, _| win.show_text_factory_dialog())
            .build();

        let action_goto_symbol = gio::ActionEntry::builder("goto-symbol")
            .activate(|win: &Self, _, _| win.show_symbols_dialog())
            .build();
        let action_find_differences = gio::ActionEntry::builder("find-differences")
            .activate(|win: &Self, _, _| win.show_diff_dialog())
            .build();
        let action_fold_current = gio::ActionEntry::builder("fold-current")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.fold_current()))
            .build();
        let action_unfold_all = gio::ActionEntry::builder("unfold-all")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.unfold_all()))
            .build();

        let action_toggle_preview = gio::ActionEntry::builder("toggle-preview")
            .activate(|win: &Self, _, _| win.toggle_preview())
            .build();

        let action_focus_mode = gio::ActionEntry::builder("focus-mode")
            .state(false.to_variant())
            .activate(|win: &Self, _, _| win.set_focus_mode(!win.focus_mode()))
            .build();

        // Markup (web authoring) actions.
        // Bold and italic: Markdown's (over any number of paragraphs) in a
        // Markdown document, HTML's elsewhere.
        use crate::editor::emphasis::Emphasis;
        let action_markup_bold = gio::ActionEntry::builder("markup-bold")
            .activate(|win: &Self, _, _| {
                win.editor_action(|e| {
                    if e.is_markdown() {
                        e.toggle_emphasis(Emphasis::Bold)
                    } else {
                        e.wrap_selection("<strong>", "</strong>")
                    }
                })
            })
            .build();
        let action_markup_italic = gio::ActionEntry::builder("markup-italic")
            .activate(|win: &Self, _, _| {
                win.editor_action(|e| {
                    if e.is_markdown() {
                        e.toggle_emphasis(Emphasis::Italic)
                    } else {
                        e.wrap_selection("<em>", "</em>")
                    }
                })
            })
            .build();
        let action_markup_code = gio::ActionEntry::builder("markup-code")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.wrap_selection("<code>", "</code>")))
            .build();
        // A link: Markdown's in a Markdown document, HTML's elsewhere.
        let action_markup_anchor = gio::ActionEntry::builder("markup-anchor")
            .activate(|win: &Self, _, _| {
                if let Some(editor) = win.current_editor() {
                    if let Err(why) = editor.toggle_link() {
                        win.notice(&why);
                    }
                }
            })
            .build();
        let action_markup_p = gio::ActionEntry::builder("markup-p")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.wrap_selection("<p>", "</p>")))
            .build();
        let action_markup_h1 = gio::ActionEntry::builder("markup-h1")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.wrap_selection("<h1>", "</h1>")))
            .build();
        let action_markup_h2 = gio::ActionEntry::builder("markup-h2")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.wrap_selection("<h2>", "</h2>")))
            .build();
        let action_markup_h3 = gio::ActionEntry::builder("markup-h3")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.wrap_selection("<h3>", "</h3>")))
            .build();
        let action_markup_ul = gio::ActionEntry::builder("markup-ul")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.wrap_selection("<ul>\n", "\n</ul>")))
            .build();
        let action_markup_li = gio::ActionEntry::builder("markup-li")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.wrap_selection("<li>", "</li>")))
            .build();
        let action_markup_blockquote = gio::ActionEntry::builder("markup-blockquote")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.wrap_selection("<blockquote>", "</blockquote>")))
            .build();
        let action_markup_pre = gio::ActionEntry::builder("markup-pre")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.wrap_selection("<pre>", "</pre>")))
            .build();
        let action_markup_br = gio::ActionEntry::builder("markup-br")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.insert_text("<br>\n")))
            .build();
        let action_markup_hr = gio::ActionEntry::builder("markup-hr")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.insert_text("<hr>\n")))
            .build();
        let action_markup_close_tag = gio::ActionEntry::builder("markup-close-tag")
            .activate(|win: &Self, _, _| win.editor_action(|e| e.close_current_tag()))
            .build();
        let action_markup_entities = gio::ActionEntry::builder("markup-entities")
            .activate(|win: &Self, _, _| win.show_entities_dialog())
            .build();

        self.add_action_entries([
            action_new,
            action_open,
            action_open_location,
            action_save,
            action_save_as,
            action_close_tab,
            action_find,
            action_find_replace,
            action_find_in_files,
            action_goto_line,
            action_toggle_sidebar,
            action_choose_language,
            action_find_next,
            action_find_previous,
            action_toggle_terminal,
            action_split_h,
            action_split_v,
            action_unsplit,
            action_focus_other,
            action_move_to_other,
            action_next_tab,
            action_prev_tab,
            action_show_shortcuts,
            action_support,
            action_check_for_updates,
            action_zoom_in,
            action_zoom_out,
            action_zoom_reset,
            action_undo,
            action_redo,
            action_cut,
            action_copy,
            action_copy_rich_text,
            action_paste,
            action_select_all,
            action_duplicate_line,
            action_delete_line,
            action_move_line_up,
            action_move_line_down,
            action_toggle_comment,
            action_indent,
            action_unindent,
            action_insert_snippet,
            action_new_snippet,
            action_edit_snippets,
            action_clear_recent,
            action_print,
            action_text_uppercase,
            action_text_lowercase,
            action_text_title_case,
            action_text_toggle_case,
            action_text_sort,
            action_text_sort_desc,
            action_text_dedup,
            action_text_reverse,
            action_text_add_line_numbers,
            action_text_remove_line_numbers,
            action_text_prefix_suffix,
            action_text_hard_wrap,
            action_text_remove_line_breaks,
            action_text_trim_trailing,
            action_text_entab,
            action_text_detab,
            action_text_zap_gremlins,
            action_text_straighten_quotes,
            action_text_educate_quotes,
            action_text_sort_dialog,
            action_text_process_lines,
            action_text_columns,
            action_text_factory,
            action_goto_symbol,
            action_find_differences,
            action_fold_current,
            action_unfold_all,
            action_toggle_preview,
            action_focus_mode,
            action_markup_bold,
            action_markup_italic,
            action_markup_code,
            action_markup_anchor,
            action_markup_p,
            action_markup_h1,
            action_markup_h2,
            action_markup_h3,
            action_markup_ul,
            action_markup_li,
            action_markup_blockquote,
            action_markup_pre,
            action_markup_br,
            action_markup_hr,
            action_markup_close_tag,
            action_markup_entities,
        ]);

        self.setup_document_actions();
    }

    /// The Document menu's choices. Line ending and encoding are radio
    /// choices whose state tracks the document in front.
    fn setup_document_actions(&self) {
        let string = glib::VariantTy::STRING;

        let line_ending = gio::ActionEntry::builder("line-ending")
            .parameter_type(Some(string))
            .state(LineEnding::Lf.id().to_variant())
            .change_state(|win: &Self, _, value| {
                let id = value.and_then(|v| v.get::<String>()).unwrap_or_default();
                if let (Some(ending), Some(editor)) = (LineEnding::from_id(&id), win.current_editor()) {
                    editor.set_line_ending(ending);
                    win.show_document_state(&editor);
                }
            })
            .build();

        let encoding = gio::ActionEntry::builder("encoding")
            .parameter_type(Some(string))
            .state("utf-8".to_variant())
            .change_state(|win: &Self, _, value| {
                let id = value.and_then(|v| v.get::<String>()).unwrap_or_default();
                if let (Some(choice), Some(editor)) = (codec::encoding_choice(&id), win.current_editor()) {
                    if let Err(e) = editor.set_encoding(choice) {
                        win.show_message("Cannot Use This Encoding", &e.to_string());
                    }
                    win.show_document_state(&editor);
                }
            })
            .build();

        let reopen = gio::ActionEntry::builder("reopen-with-encoding")
            .parameter_type(Some(string))
            .activate(|win: &Self, _, value| {
                if let Some(id) = value.and_then(|v| v.get::<String>()) {
                    win.reopen_with_encoding(&id);
                }
            })
            .build();

        let reload = gio::ActionEntry::builder("reload-file")
            .activate(|win: &Self, _, _| win.reload_current(None))
            .build();

        // Indentation for the document in front, overriding what was
        // detected or configured for it.
        let indent_style = gio::ActionEntry::builder("indent-style")
            .parameter_type(Some(string))
            .state("spaces".to_variant())
            .change_state(|win: &Self, _, value| {
                let style = value.and_then(|v| v.get::<String>()).unwrap_or_default();
                if let Some(editor) = win.current_editor() {
                    editor.choose_indent_style(style == "tabs");
                    win.show_document_state(&editor);
                }
            })
            .build();
        let indent_width = gio::ActionEntry::builder("indent-width")
            .parameter_type(Some(string))
            .state("4".to_variant())
            .change_state(|win: &Self, _, value| {
                let width = value.and_then(|v| v.get::<String>()).and_then(|w| w.parse::<u32>().ok());
                if let (Some(width), Some(editor)) = (width, win.current_editor()) {
                    editor.choose_indent_columns(width);
                    win.show_document_state(&editor);
                }
            })
            .build();

        self.add_action_entries([line_ending, encoding, reopen, reload, indent_style, indent_width]);

        let vim_mode = gio::ActionEntry::builder("vim-mode")
            .state(Settings::load().vim_mode.to_variant())
            .change_state(|win: &Self, _, value| {
                if let Some(enabled) = value.and_then(|v| v.get::<bool>()) {
                    win.set_vim_mode(enabled);
                }
            })
            .build();
        self.add_action_entries([vim_mode]);

        let build_actions = [
            gio::ActionEntry::builder("build").activate(|win: &Self, _, _| win.build_project()).build(),
            gio::ActionEntry::builder("run").activate(|win: &Self, _, _| win.run_project()).build(),
            gio::ActionEntry::builder("language-server-status").activate(|win: &Self, _, _| win.show_server_status()).build(),
            gio::ActionEntry::builder("choose-tools-place").activate(|win: &Self, _, _| win.show_box_picker()).build(),
            gio::ActionEntry::builder("stop").activate(|win: &Self, _, _| win.stop_build_and_run()).build(),
            gio::ActionEntry::builder("next-error").activate(|win: &Self, _, _| win.step_problem(true)).build(),
            gio::ActionEntry::builder("previous-error").activate(|win: &Self, _, _| win.step_problem(false)).build(),
            gio::ActionEntry::builder("configure-build")
                .activate(|win: &Self, _, _| win.show_build_commands_dialog())
                .build(),
        ];
        self.add_action_entries(build_actions);

        let code_actions = [
            gio::ActionEntry::builder("go-to-definition").activate(|win: &Self, _, _| win.go_to_definition()).build(),
            gio::ActionEntry::builder("find-references").activate(|win: &Self, _, _| win.find_references()).build(),
            gio::ActionEntry::builder("go-back").activate(|win: &Self, _, _| win.go_back()).build(),
            gio::ActionEntry::builder("show-completions")
                .activate(|win: &Self, _, _| {
                    if let Some(view) = win.current_editor().and_then(|e| e.source_view()) {
                        sourceview5::prelude::ViewExt::completion(&view).show();
                    }
                })
                .build(),
            gio::ActionEntry::builder("quick-fix").activate(|win: &Self, _, _| win.show_quick_fixes()).build(),
            gio::ActionEntry::builder("show-problems").activate(|win: &Self, _, _| win.show_problems()).build(),
            gio::ActionEntry::builder("workspace-symbols")
                .activate(|win: &Self, _, _| win.show_workspace_symbols())
                .build(),
            gio::ActionEntry::builder("signature-help").activate(|win: &Self, _, _| win.show_signature_hints()).build(),
            gio::ActionEntry::builder("rename-symbol").activate(|win: &Self, _, _| win.show_rename_dialog()).build(),
            gio::ActionEntry::builder("format-document").activate(|win: &Self, _, _| win.format_document()).build(),
            gio::ActionEntry::builder("restart-language-server")
                .activate(|win: &Self, _, _| win.restart_language_server())
                .build(),
            gio::ActionEntry::builder("configure-language-servers")
                .activate(|win: &Self, _, _| win.edit_language_servers())
                .build(),
        ];
        self.add_action_entries(code_actions);

        let git_actions = [
            gio::ActionEntry::builder("git-compare").activate(|win: &Self, _, _| win.git_compare()).build(),
            gio::ActionEntry::builder("git-next-change").activate(|win: &Self, _, _| win.git_step(true)).build(),
            gio::ActionEntry::builder("git-previous-change").activate(|win: &Self, _, _| win.git_step(false)).build(),
            gio::ActionEntry::builder("git-revert").activate(|win: &Self, _, _| win.git_revert()).build(),
            gio::ActionEntry::builder("git-blame")
                .state(false.to_variant())
                .activate(|win: &Self, action, _| {
                    let Some(editor) = win.current_editor() else { return };
                    let on = !editor.git_blame_visible();
                    if on && editor.file_path().is_none() {
                        win.notice("Save the document first: blame needs it in a Git checkout");
                        return;
                    }
                    editor.set_git_blame(on);
                    action.set_state(&on.to_variant());
                })
                .build(),
        ];
        self.add_action_entries(git_actions);

        let spell_actions = [
            gio::ActionEntry::builder("spell-check")
                .state(true.to_variant())
                .activate(|win: &Self, action, _| {
                    let Some(editor) = win.current_editor() else { return };
                    let on = !editor.spell_check();
                    editor.set_spell_check(on);
                    action.set_state(&on.to_variant());
                    if on && crate::editor::spell_view::installed().is_empty() {
                        win.notice("No spelling dictionaries are installed (install hunspell-en-us, say)");
                    }
                })
                .build(),
            gio::ActionEntry::builder("spell-language")
                .parameter_type(Some(glib::VariantTy::STRING))
                .state(String::new().to_variant())
                .activate(|win: &Self, action, value| {
                    let Some(language) = value.and_then(|v| v.get::<String>()) else { return };
                    action.set_state(&language.to_variant());
                    // For every document, and from now on, as Preferences do.
                    let mut settings = Settings::load();
                    settings.spell_language = language;
                    if let Err(e) = settings.save() {
                        log::warn!("Failed to save settings: {}", e);
                    }
                    win.apply_settings(&settings);
                })
                .build(),
        ];
        self.add_action_entries(spell_actions);

        let tool_actions = [
            gio::ActionEntry::builder("command-palette").activate(|win: &Self, _, _| win.show_command_palette()).build(),
            gio::ActionEntry::builder("apply-filter").activate(|win: &Self, _, _| win.show_apply_filter()).build(),
            gio::ActionEntry::builder("run-script")
                .parameter_type(Some(glib::VariantTy::STRING))
                .activate(|win: &Self, _, value| {
                    if let Some(id) = value.and_then(|v| v.get::<String>()) {
                        win.run_script(&id);
                    }
                })
                .build(),
            gio::ActionEntry::builder("open-scripts-folder").activate(|win: &Self, _, _| win.open_scripts_folder(false)).build(),
            gio::ActionEntry::builder("open-plugins-folder").activate(|win: &Self, _, _| win.open_scripts_folder(true)).build(),
        ];
        self.add_action_entries(tool_actions);

        let debug_actions = [
            gio::ActionEntry::builder("debug-start").activate(|win: &Self, _, _| win.debug_start()).build(),
            gio::ActionEntry::builder("debug-pause").activate(|win: &Self, _, _| win.debug_command("pause")).build(),
            gio::ActionEntry::builder("debug-step-over").activate(|win: &Self, _, _| win.debug_command("next")).build(),
            gio::ActionEntry::builder("debug-step-in").activate(|win: &Self, _, _| win.debug_command("in")).build(),
            gio::ActionEntry::builder("debug-step-out").activate(|win: &Self, _, _| win.debug_command("out")).build(),
            gio::ActionEntry::builder("debug-stop").activate(|win: &Self, _, _| win.debug_command("stop")).build(),
            gio::ActionEntry::builder("toggle-breakpoint")
                .activate(|win: &Self, _, _| win.editor_action(|e| e.toggle_breakpoint()))
                .build(),
            gio::ActionEntry::builder("clear-breakpoints").activate(|win: &Self, _, _| win.clear_breakpoints()).build(),
            gio::ActionEntry::builder("debug-settings")
                .activate(|win: &Self, _, _| {
                    win.show_debug_settings(None);
                })
                .build(),
        ];
        self.add_action_entries(debug_actions);
        self.update_debug_actions();

        use crate::editor::cursors;
        let cursor_actions = [
            gio::ActionEntry::builder("add-cursor-above")
                .activate(|win: &Self, _, _| win.editor_action(|e| cursors::add_vertical(e, false)))
                .build(),
            gio::ActionEntry::builder("add-cursor-below")
                .activate(|win: &Self, _, _| win.editor_action(|e| cursors::add_vertical(e, true)))
                .build(),
            gio::ActionEntry::builder("add-next-occurrence")
                .activate(|win: &Self, _, _| win.editor_action(cursors::add_next_occurrence))
                .build(),
            gio::ActionEntry::builder("select-all-occurrences")
                .activate(|win: &Self, _, _| win.editor_action(cursors::select_all_occurrences))
                .build(),
            gio::ActionEntry::builder("split-selection-into-lines")
                .activate(|win: &Self, _, _| win.editor_action(cursors::split_into_lines))
                .build(),
            gio::ActionEntry::builder("single-cursor").activate(|win: &Self, _, _| win.editor_action(cursors::clear)).build(),
        ];
        self.add_action_entries(cursor_actions);

        let macro_actions = [
            gio::ActionEntry::builder("record-macro")
                .state(false.to_variant())
                .activate(|win: &Self, action, _| {
                    let recording = !crate::editor::macros::is_recording();
                    win.set_macro_recording(recording);
                    action.set_state(&recording.to_variant());
                })
                .build(),
            gio::ActionEntry::builder("play-macro")
                .activate(|win: &Self, _, _| {
                    win.play_macro(crate::editor::macros::last(), crate::editor::macros::Repeat::Times(1));
                })
                .build(),
            gio::ActionEntry::builder("play-macro-repeatedly")
                .activate(|win: &Self, _, _| win.show_play_repeatedly())
                .build(),
            gio::ActionEntry::builder("save-macro").activate(|win: &Self, _, _| win.show_save_macro()).build(),
            gio::ActionEntry::builder("play-saved-macro")
                .parameter_type(Some(glib::VariantTy::STRING))
                .activate(|win: &Self, _, value| {
                    let Some(name) = value.and_then(|v| v.get::<String>()) else { return };
                    match crate::editor::macros::library().get(&name) {
                        Some(saved) => win.play_macro(saved.steps.clone(), crate::editor::macros::Repeat::Times(1)),
                        None => win.notice(&format!("There is no macro \u{201c}{}\u{201d} now", name)),
                    }
                })
                .build(),
            gio::ActionEntry::builder("edit-macros").activate(|win: &Self, _, _| win.edit_macros()).build(),
        ];
        self.add_action_entries(macro_actions);
        self.watch_macros_file();

        let project_actions = [
            gio::ActionEntry::builder("new-project").activate(|win: &Self, _, _| {
                win.show_new_project();
            }).build(),
            gio::ActionEntry::builder("open-project").activate(|win: &Self, _, _| win.show_open_project()).build(),
            gio::ActionEntry::builder("open-recent-project")
                .parameter_type(Some(glib::VariantTy::STRING))
                .activate(|win: &Self, _, value| {
                    if let Some(file) = value.and_then(|v| v.get::<String>()) {
                        win.open_project_file(Path::new(&file));
                    }
                })
                .build(),
            gio::ActionEntry::builder("go-to-file").activate(|win: &Self, _, _| win.show_go_to_file()).build(),
            gio::ActionEntry::builder("project-settings").activate(|win: &Self, _, _| {
                win.show_project_settings();
            }).build(),
            gio::ActionEntry::builder("close-project").activate(|win: &Self, _, _| win.close_project()).build(),
        ];
        self.add_action_entries(project_actions);
        self.update_project_state();

        let bookmark_actions = [
            gio::ActionEntry::builder("toggle-bookmark")
                .activate(|win: &Self, _, _| win.editor_action(|e| e.toggle_bookmark()))
                .build(),
            gio::ActionEntry::builder("next-bookmark")
                .activate(|win: &Self, _, _| win.editor_action(|e| { e.goto_bookmark(true); }))
                .build(),
            gio::ActionEntry::builder("previous-bookmark")
                .activate(|win: &Self, _, _| win.editor_action(|e| { e.goto_bookmark(false); }))
                .build(),
            gio::ActionEntry::builder("clear-bookmarks")
                .activate(|win: &Self, _, _| win.editor_action(|e| e.clear_bookmarks()))
                .build(),
        ];
        self.add_action_entries(bookmark_actions);

        // Changes made while the user was in another program are picked up as
        // soon as they come back, even where file monitoring is unavailable
        // (some network file systems).
        self.connect_is_active_notify(|win| {
            if win.is_active() {
                if let Some(tab_view) = win.imp().tab_view.borrow().as_ref() {
                    tab_view.check_disk_changes();
                }
            }
        });
    }

    fn editor_action<F: Fn(&EditorView)>(&self, f: F) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            if let Some(editor) = tab_view.current_editor() {
                f(&editor);
            }
        }
    }

    pub(crate) fn current_editor(&self) -> Option<EditorView> {
        self.imp()
            .tab_view
            .borrow()
            .as_ref()
            .and_then(|t| t.current_editor())
    }

    /// Connect the find/replace bar to the current editor. Without this the bar
    /// is inert; wiring it here gives live match highlighting (GtkSourceView
    /// highlights every occurrence when a search is set), match counts, and
    /// working replace.
    fn wire_search_bar(&self) {
        let search_bar = match self.imp().search_bar.borrow().as_ref() {
            Some(s) => s.clone(),
            None => return,
        };

        // Refresh the match count shortly after a search changes, once
        // GtkSourceView has finished counting occurrences asynchronously.
        let schedule_count = {
            let window = self.clone();
            let bar = search_bar.clone();
            move || {
                let window = window.clone();
                let bar = bar.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
                    if let Some(e) = window.current_editor() {
                        let (pos, total) = e.search_match_info();
                        bar.update_match_count(pos.max(0) as usize, total.max(0) as usize);
                    }
                });
            }
        };

        let window = self.clone();
        let sched = schedule_count.clone();
        search_bar.set_search_callback(move |query, case, regex, word| {
            if let Some(e) = window.current_editor() {
                e.find_text(&query, case, regex, word);
            }
            sched();
        });

        let window = self.clone();
        search_bar.set_find_next_callback(move || window.find_again(true));

        let window = self.clone();
        search_bar.set_find_prev_callback(move || window.find_again(false));

        let window = self.clone();
        search_bar.set_replace_callback(move |text| {
            if let Some(e) = window.current_editor() {
                e.replace_current(&text);
            }
        });

        let window = self.clone();
        let bar = search_bar.clone();
        search_bar.set_replace_all_callback(move |text| {
            if let Some(e) = window.current_editor() {
                e.replace_all(&text);
            }
            bar.update_match_count(0, 0);
        });

        let window = self.clone();
        search_bar.set_clear_callback(move || {
            if let Some(e) = window.current_editor() {
                e.clear_search();
            }
        });
    }

    /// Go to the next match of the search bar's search (or the previous),
    /// in the document in front, whichever that is now; with nothing to
    /// search for, open the search bar.
    pub(crate) fn find_again(&self, forward: bool) {
        let Some(bar) = self.imp().search_bar.borrow().clone() else { return };
        let Some(editor) = self.current_editor() else { return };
        let Some((query, case, regex, word)) = bar.current_search() else {
            self.show_search(false);
            return;
        };
        if editor.searching_for().as_deref() != Some(query.as_str()) {
            editor.set_search(&query, case, regex, word);
        }
        if forward {
            editor.find_next();
        } else {
            editor.find_prev();
        }
        let window = self.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
            let Some(window) = window.upgrade() else { return };
            let (Some(bar), Some(editor)) = (window.imp().search_bar.borrow().clone(), window.current_editor()) else { return };
            let (at, total) = editor.search_match_info();
            bar.update_match_count(at.max(0) as usize, total.max(0) as usize);
        });
    }

    fn connect_sidebar_signals(&self) {
        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            let window = self.clone();
            sidebar.connect_file_activated(move |path| {
                window.open_file(&path);
            });
        }
        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            let window = self.downgrade();
            sidebar.connect_root_changed(move |_| {
                if let Some(window) = window.upgrade() {
                    window.schedule_git_status();
                }
            });
        }
    }

    /// Function-key shortcuts (F6, F8, F10...) ahead of the widgets that
    /// would take those keys first: panes take F6 and F8 to move between
    /// their sides, the menu bar F10. A key goes to its command only while
    /// the command is available (so F10 still opens the menus when not
    /// debugging).
    fn setup_function_keys(&self) {
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let window = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            use glib::translate::IntoGlib;
            let value = key.into_glib();
            let (f1, f12) = (gtk4::gdk::Key::F1.into_glib(), gtk4::gdk::Key::F12.into_glib());
            if !(f1..=f12).contains(&value) {
                return glib::Propagation::Proceed;
            }
            let Some(window) = window.upgrade() else { return glib::Propagation::Proceed };
            let Some(app) = window.application() else { return glib::Propagation::Proceed };
            let accel = gtk4::accelerator_name(key, state & gtk4::accelerator_get_default_mod_mask());
            for detailed in app.actions_for_accel(&accel) {
                let Some(name) = detailed.strip_prefix("win.") else { continue };
                if name.contains("::") || name.contains('(') {
                    continue;
                }
                if window.lookup_action(name).is_some_and(|a| a.is_enabled()) {
                    gio::prelude::ActionGroupExt::activate_action(&window, name, None);
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        self.add_controller(keys);
    }

    fn setup_drag_and_drop(&self) {
        let drop_target = gtk4::DropTarget::new(gio::File::static_type(), gtk4::gdk::DragAction::COPY);

        let window = self.clone();
        drop_target.connect_drop(move |_, value, _, _| {
            // Handle single file drop
            if let Ok(file) = value.get::<gio::File>() {
                if let Some(path) = file.path() {
                    if path.is_file() {
                        window.open_file(&path);
                        return true;
                    }
                }
            }
            false
        });

        self.add_controller(drop_target);

        // Also add a drop target for multiple files using FileList
        let drop_target_list = gtk4::DropTarget::new(
            gtk4::gdk::FileList::static_type(),
            gtk4::gdk::DragAction::COPY,
        );

        let window = self.clone();
        drop_target_list.connect_drop(move |_, value, _, _| {
            if let Ok(file_list) = value.get::<gtk4::gdk::FileList>() {
                let files = file_list.files();
                let has_files = !files.is_empty();
                for file in files {
                    if let Some(path) = file.path() {
                        if path.is_file() {
                            window.open_file(&path);
                        }
                    }
                }
                return has_files;
            }
            false
        });

        self.add_controller(drop_target_list);
    }

    fn restore_state(&self, _settings: &Settings) {
        // Closing the window (its close button, Ctrl+Q, or the desktop asking)
        // first offers to save any document with unsaved changes, and stays
        // open if the user cancels or a save fails.
        self.connect_close_request(move |win| {
            // With the preference on, unsaved documents are kept for the next
            // start instead of being asked about.
            let keep = !win.imp().close_confirmed.get() && win.keep_unsaved();
            if !keep && !win.imp().close_confirmed.get() {
                let tab_view = win.imp().tab_view.borrow().clone();
                let unsaved = tab_view.as_ref().map(|t| t.unsaved_editors()).unwrap_or_default();
                if let (Some(tab_view), false) = (tab_view, unsaved.is_empty()) {
                    let window = win.clone();
                    tab_view.confirm_close(unsaved, move |close| {
                        if close {
                            window.imp().close_confirmed.set(true);
                            window.close();
                        }
                    });
                    return glib::Propagation::Stop;
                }
            }
            win.save_state();
            // What runs for the window ends with it, in boxes too.
            win.stop_waiting_for_boxes();
            if let Some(output) = win.imp().build_output.borrow().as_ref() {
                output.abandon();
            }
            if let Some(terminal) = win.imp().terminal.borrow().as_ref() {
                terminal.close_terminals();
            }
            if let Some(session) = win.imp().debug_session.take() {
                session.abandon();
            }
            // Every document's changes saved, or let go: no drafts to keep.
            if let Some(tab_view) = win.imp().tab_view.borrow().as_ref().filter(|_| !keep) {
                for editor in tab_view.editors() {
                    editor.forget_draft();
                }
            }
            glib::Propagation::Proceed
        });
    }

    /// Keep the unsaved documents for the next start, if Preferences say to
    /// and this window's closing ends indiEdit (another window left open
    /// would not show them again until then). False when the user is to be
    /// asked: also if any of them could not be written.
    fn keep_unsaved(&self) -> bool {
        if !Settings::load().keep_unsaved_on_exit {
            return false;
        }
        let Some(app) = self.application() else { return false };
        let quitting = app.downcast_ref::<crate::app::IndiEditApp>().is_some_and(|a| a.is_quitting());
        let last = app.windows().iter().filter(|w| w.is::<Self>()).count() <= 1;
        if !quitting && !last {
            return false;
        }
        let Some(tab_view) = self.imp().tab_view.borrow().clone() else { return false };
        tab_view.unsaved_editors().iter().all(|editor| editor.write_draft())
    }

    fn restore_session(&self, settings: &Settings) {
        if !settings.session_restore {
            self.new_file();
            return;
        }

        let session = Session::load();
        // The project open at the end, if there was one.
        if let Some(project) = session.project.as_deref().and_then(|f| Project::load(f).ok()) {
            let project_session = Session::load_from(&project.session_file());
            self.adopt_project(project);
            self.open_session(&project_session);
            return;
        }
        if let Some(folder) = session.current_directory.as_ref().filter(|d| d.is_dir()) {
            self.set_sidebar_path(folder);
        }
        self.open_session(&session);
    }

    /// Open the documents in `session`, with their cursors where they were,
    /// or an empty document if none is left.
    fn open_session(&self, session: &Session) {
        for file in session.files.iter().filter(|f| f.path.is_file()) {
            self.open_file(&file.path);
            if file.cursor_line > 0 {
                if let Some(editor) = self.open_editor_for(&file.path) {
                    editor.goto_position(file.cursor_line, Some(file.cursor_column.max(1) as u32));
                }
            }
        }
        if let Some(active) = session.files.iter().find(|f| f.active && f.path.is_file()) {
            self.focus_file(&active.path);
        }
        let empty = self.imp().tab_view.borrow().as_ref().is_none_or(|t| t.editors().is_empty());
        if empty {
            self.new_file();
        }
    }

    /// Copy the selection, or the whole document, as rich text: Markdown
    /// rendered as HTML (an HTML document as it is, other text as its
    /// paragraphs), for word processors, mail and web editors; and as the
    /// text itself, for what takes plain text.
    fn copy_rich_text(&self) {
        use crate::editor::markup;
        let Some(editor) = self.current_editor() else { return };
        let Some(buffer) = editor.text_buffer() else { return };
        let (start, end) = buffer.selection_bounds().unwrap_or((buffer.start_iter(), buffer.end_iter()));
        let text = buffer.text(&start, &end, true).to_string();
        let language = editor.language_id().unwrap_or_default();
        let html = if editor.is_markdown() {
            markup::markdown_to_html(&text)
        } else if language == "html" || language == "xml" {
            text.clone()
        } else {
            markup::plain_to_html(&text)
        };
        let html = format!("<meta charset=\"utf-8\">{html}");
        let content = gtk4::gdk::ContentProvider::new_union(&[
            gtk4::gdk::ContentProvider::for_bytes("text/html", &glib::Bytes::from_owned(html.into_bytes())),
            gtk4::gdk::ContentProvider::for_value(&text.to_value()),
        ]);
        if WidgetExt::clipboard(self).set_content(Some(&content)).is_ok() {
            self.notice("Copied as rich text");
        }
    }

    /// Give back the drafts indiEdit's last run left (see
    /// [`crate::editor::drafts`]): each in its file's tab, or, for one never
    /// saved (or whose file has gone), a new one; saying so.
    pub(crate) fn restore_drafts(&self) {
        let drafts = crate::editor::drafts::load_all();
        if drafts.is_empty() {
            return;
        }
        let Some(tab_view) = self.imp().tab_view.borrow().clone() else { return };
        let mut restored = 0;
        for draft in drafts {
            // A remote document's copy: it opens once fetched from its
            // server (see `open_fetched`), and the changes go in then, or into
            // a new document if the server can't be reached.
            if let Some(path) = draft.path.as_deref().filter(|p| {
                crate::editor::remote::is_cache_path(p) && crate::editor::remote::lookup(p).is_none()
            }) {
                let path = path.to_path_buf();
                self.imp().pending_drafts.borrow_mut().insert(path.clone(), draft);
                self.open_file(&path);
                continue;
            }
            let editor = match draft.path.as_deref().filter(|p| p.is_file()) {
                Some(path) => {
                    self.open_file(path);
                    self.open_editor_for(path)
                }
                None => match tab_view.blank_tab() {
                    Some(blank) => Some(blank),
                    None => {
                        tab_view.add_new_file();
                        tab_view.current_editor()
                    }
                },
            };
            let Some(editor) = editor else { continue };
            editor.restore_draft(&draft);
            self.focus_editor_tab(&editor);
            restored += 1;
        }
        if restored > 0 {
            self.notice(&if restored == 1 {
                "Restored a document's unsaved changes from last time".to_string()
            } else {
                format!("Restored {restored} documents' unsaved changes from last time")
            });
        }
    }

    /// Bring `editor`'s tab forward.
    fn focus_editor_tab(&self, editor: &EditorView) {
        if let Some(path) = editor.file_path() {
            self.focus_file(&path);
        } else if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.focus_editor(editor);
        }
    }

    /// The document open for `path`, without opening it.
    /// The tabs, for tests.
    #[cfg(test)]
    pub(crate) fn tab_view_for_test(&self) -> super::tabs::TabView {
        self.imp().tab_view.borrow().clone().expect("tabs")
    }

    pub(crate) fn open_editor_for(&self, path: &Path) -> Option<EditorView> {
        let tabs = self.imp().tab_view.borrow().clone()?;
        tabs.open_files().into_iter().find(|(p, _)| same_file(p, path)).map(|(_, e)| e)
    }

    /// Whether the window is tiled to an edge of the screen (to one half,
    /// say), rather than where and as large as the user made it.
    fn is_tiled(&self) -> bool {
        use gtk4::gdk::ToplevelState as State;
        let tiled = State::TILED | State::TOP_TILED | State::BOTTOM_TILED | State::LEFT_TILED | State::RIGHT_TILED;
        self.upcast_ref::<gtk4::Window>()
            .surface()
            .and_downcast::<gtk4::gdk::Toplevel>()
            .is_some_and(|toplevel| toplevel.state().intersects(tiled))
    }

    fn save_state(&self) {
        let mut settings = Settings::load();

        // Tiled to half the screen, GTK keeps the size from before as the
        // default; the window is to open as it was, so it is the size now.
        // In focus mode, the window is remembered as it was before.
        let focus = self.imp().focus.borrow().clone();
        let geometry = focus.as_ref().map(|f| f.geometry).unwrap_or_else(|| self.geometry());
        settings.window_width = geometry.width;
        settings.window_height = geometry.height;
        settings.window_maximized = geometry.maximized;
        self.remember_preview_width();
        if self.imp().preview_width.get() > 0 {
            settings.preview_width = self.imp().preview_width.get();
        }
        if let Some((x, y)) = geometry.position {
            settings.window_x = Some(x);
            settings.window_y = Some(y);
        }

        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            settings.sidebar_visible = focus.as_ref().map_or(sidebar.get_visible(), |f| f.sidebar);
        }

        if let Some(terminal) = self.imp().terminal.borrow().as_ref() {
            settings.terminal_visible = focus.as_ref().map_or(terminal.is_visible(), |f| f.terminal);
        }

        if let Err(e) = settings.save() {
            log::error!("Failed to save settings: {}", e);
        }

        self.save_session();
    }

    /// Remember what is open: in the project's session while a project is
    /// open (noting the project, to open it next time), otherwise in the
    /// session of documents outside projects.
    pub(crate) fn save_session(&self) {
        let mut session = Session::default();

        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            for (path, editor) in tab_view.open_files() {
                session.add_file(path.clone());
                let (line, column) = editor.cursor_position();
                session.update_file(&path, line, column, 0.0);
            }
            if let Some(path) = tab_view.current_file_path() {
                session.set_active(&path);
            }
        }

        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            session.current_directory = sidebar.current_directory();
        }

        let saved = match self.project() {
            Some(project) => session.save_to(&project.session_file()).and_then(|_| {
                let mut outside = Session::load();
                outside.project = Some(project.file.clone());
                outside.save()
            }),
            None => session.save(),
        };
        if let Err(e) = saved {
            log::error!("Failed to save session: {}", e);
        }
    }

    pub fn new_file(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.add_new_file();
        }
        // Ready to type in: the focus goes to the new document's text, and
        // again once what asked for it (a menu, a button) has let go, as a
        // closing menu gives the focus back to where it was.
        if let Some(editor) = self.current_editor() {
            editor.focus_text();
            let editor = editor.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(editor) = editor.upgrade() {
                    editor.focus_text();
                }
            });
        }
    }

    pub fn open_file(&self, path: &Path) {
        // In a Flatpak, /etc and /usr are its own: this computer's are meant.
        let path = &crate::execution::host::here(path).unwrap_or_else(|| path.to_path_buf());
        // A project file opens the project (its text is opened only while
        // the project is open, to edit it by hand); a folder shows in the
        // sidebar.
        if project::is_project_file(path) && !self.project().is_some_and(|p| same_file(&p.file, path)) {
            self.open_project_file(path);
            return;
        }
        if path.is_dir() {
            self.set_sidebar_path(path);
            return;
        }
        // A remote document: a copy not open now (from Open Recent, or the
        // last session) is fetched afresh; a file in GVfs's folder of mounts
        // is copied rather than edited through it.
        use crate::editor::remote;
        let remote_uri = if remote::is_cache_path(path) && remote::lookup(path).is_none() {
            remote::uri_for_cache(path)
        } else {
            remote::uri_for_mount_path(path)
        };
        if let Some(uri) = remote_uri {
            self.open_location(&uri);
            return;
        }
        let was_open = self.open_editor_for(path).is_some();
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.open_file(path);
        }
        if !was_open {
            self.restore_debug_marks(path);
        }
        self.add_to_recent_files(path);
        self.update_status_bar();
    }

    fn focus_file(&self, path: &Path) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.focus_file(path);
        }
    }

    fn add_to_recent_files(&self, path: &Path) {
        let settings = Settings::load();
        let mut recent = RecentFiles::load();
        recent.add(path.to_path_buf(), settings.recent_files_limit);
        if let Err(e) = recent.save() {
            log::warn!("Failed to save recent files: {}", e);
        }
        // Every window's Open Recent, not only this one's.
        let windows = self.application().map(|app| app.windows()).unwrap_or_default();
        let mut others: Vec<MainWindow> = windows.into_iter().filter_map(|w| w.downcast::<MainWindow>().ok()).collect();
        if !others.contains(self) {
            others.push(self.clone());
        }
        for window in others {
            window.populate_recent_files_menu();
        }
    }

    fn populate_recent_files_menu(&self) {
        let recent_menu = match self.imp().recent_files_menu.borrow().as_ref() {
            Some(menu) => menu.clone(),
            None => return,
        };

        // Clear existing items
        recent_menu.remove_all();

        // Load recent files
        let recent = RecentFiles::load();
        let files = recent.get_files();

        if files.is_empty() {
            recent_menu.append(Some("No Recent Files"), None);
            return;
        }

        // Remove old actions
        for i in 0..20 {
            let action_name = format!("recent-file-{}", i);
            self.remove_action(&action_name);
        }

        // Add menu items and actions for each recent file
        for (i, path) in files.iter().enumerate() {
            let action_name = format!("recent-file-{}", i);

            // Display just the filename, with full path as tooltip would be nice but menus don't support that
            let label = path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_else(|| path.to_str().unwrap_or("Unknown"));

            // Create action for this recent file
            let path_clone = path.clone();
            let window = self.clone();
            let action = gio::SimpleAction::new(&action_name, None);
            action.connect_activate(move |_, _| {
                if path_clone.exists() {
                    window.open_file(&path_clone);
                } else {
                    // File no longer exists, could show notification
                    log::warn!("Recent file no longer exists: {:?}", path_clone);
                }
            });
            self.add_action(&action);

            recent_menu.append(Some(label), Some(&format!("win.{}", action_name)));
        }

        // Add separator and clear option
        let clear_section = gio::Menu::new();
        clear_section.append(Some("Clear Recent Files"), Some("win.clear-recent-files"));
        recent_menu.append_section(None, &clear_section);
    }

    fn clear_recent_files(&self) {
        let mut recent = RecentFiles::load();
        recent.clear();
        if let Err(e) = recent.save() {
            log::warn!("Failed to clear recent files: {}", e);
        }
        self.populate_recent_files_menu();
    }

    fn print_current_file(&self) {
        let Some(editor) = self.current_editor() else { return };
        let title = self
            .imp()
            .tab_view
            .borrow()
            .as_ref()
            .map(|t| t.title_of(&editor))
            .unwrap_or_else(|| "Untitled".to_string());
        let operation = editor.print_operation(&title, &Settings::load());
        if let Err(e) = operation.run(gtk4::PrintOperationAction::PrintDialog, Some(self)) {
            self.show_message("Could Not Print", &e.to_string());
        }
    }

    fn show_open_dialog(&self) {
        // GTK4's FileDialog is the supported chooser API since 4.10. The older
        // FileChooserWidget this replaced is deprecated and its embedded form
        // no longer reliably allows selecting files on newer GTK versions.
        let dialog = gtk4::FileDialog::builder()
            .title("Open File")
            .modal(true)
            .build();

        let start = self.start_folder();
        if let Some(dir) = &start {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        crate::ui::file_dialogs::before();

        let window = self.clone();
        dialog.open_multiple(Some(self), gio::Cancellable::NONE, move |result| {
            crate::ui::file_dialogs::after(start.as_deref());
            match result {
                Ok(files) => {
                    for i in 0..files.n_items() {
                        if let Some(file) = files.item(i).and_downcast::<gio::File>() {
                            match file.path() {
                                Some(path) if path.is_file() => {
                                    // The next Open dialog starts here.
                                    if i == 0 {
                                        crate::ui::file_dialogs::remember_open_folder(&path);
                                    }
                                    window.open_file(&path)
                                }
                                Some(_) => {}
                                // On a server the file chooser reached.
                                None => window.open_location(&file.uri()),
                            }
                        }
                    }
                }
                // An error here is normally just the user dismissing the dialog.
                Err(e) => log::debug!("Open dialog dismissed: {}", e),
            }
        });
    }

    /// The folder a file dialog starts in: the one a file was last opened
    /// from with the Open dialog; before there is one, the current
    /// document's folder, the sidebar's, or the home folder, passing over
    /// hidden ones (see file_dialogs).
    pub(crate) fn start_folder(&self) -> Option<PathBuf> {
        use crate::ui::file_dialogs::{is_hidden, last_open_folder};
        if let Some(folder) = last_open_folder() {
            return Some(folder);
        }
        let document = self.current_editor().and_then(|e| e.file_path()).and_then(|p| p.parent().map(Path::to_path_buf));
        let sidebar = self.imp().sidebar.borrow().as_ref().and_then(|s| s.current_directory());
        document
            .into_iter()
            .chain(sidebar)
            .find(|folder| folder.is_dir() && !is_hidden(folder))
            .or_else(dirs::home_dir)
    }

    fn save_current_file(&self) {
        let tab_view = self.imp().tab_view.borrow().clone();
        if let (Some(tab_view), Some(editor)) = (tab_view, self.current_editor()) {
            tab_view.save_interactive(&editor, |_| {});
        }
    }

    fn show_save_as_dialog(&self) {
        let tab_view = self.imp().tab_view.borrow().clone();
        if let (Some(tab_view), Some(editor)) = (tab_view, self.current_editor()) {
            tab_view.save_as_interactive(&editor, |_| {});
        }
    }

    fn close_current_tab(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.close_current_tab();
        }
    }

    fn show_search(&self, with_replace: bool) {
        if let Some(search_bar) = self.imp().search_bar.borrow().as_ref() {
            search_bar.show_search(with_replace);
        }
    }

    fn show_find_in_files(&self) {
        self.open_find_in_files().present();
    }

    /// Find in Files, with the keyboard in the replacement field.
    fn show_replace_in_files(&self) {
        let dialog = self.open_find_in_files();
        dialog.present();
        dialog.focus_replace();
    }

    fn open_find_in_files(&self) -> SearchDialog {
        let root_window = self.clone();
        let open_window = self.clone();
        let tabs_window = self.downgrade();
        SearchDialog::new(
            self,
            move || root_window.search_root(),
            move |path, line| open_window.open_at_line(&path, line),
            move |path| {
                let window = tabs_window.upgrade()?;
                let tab_view = window.imp().tab_view.borrow().clone()?;
                tab_view
                    .open_files()
                    .into_iter()
                    .find(|(open, _)| same_file(open, path))
                    .map(|(_, editor)| editor)
            },
        )
    }

    /// The folder Find in Files searches: the sidebar's folder, else the
    /// current document's folder, else the directory the app started in.
    fn search_root(&self) -> PathBuf {
        let sidebar_folder = self
            .imp()
            .sidebar
            .borrow()
            .as_ref()
            .and_then(|s| s.current_directory());
        crate::ui::search::pick_search_root(
            sidebar_folder,
            self.current_file_path(),
            std::env::current_dir().ok(),
        )
    }

    pub(crate) fn current_file_path(&self) -> Option<PathBuf> {
        self.imp()
            .tab_view
            .borrow()
            .as_ref()
            .and_then(|t| t.current_file_path())
    }

    /// Open `path` (or switch to it if it is already open) and put the cursor
    /// on `line`, 1-based.
    fn open_at_line(&self, path: &Path, line: u32) {
        self.open_file(path);
        // Only jump if the file is now the active tab. If it failed to open
        // (deleted since the search, say), moving the cursor in whichever
        // document happens to be current would be wrong.
        if !self.current_file_path().is_some_and(|current| same_file(&current, path)) {
            return;
        }
        if let Some(editor) = self.current_editor() {
            editor.goto_line(line as i32);
        }
    }

    fn show_goto_line(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.show_goto_line_dialog(self);
        }
    }

    fn show_prefix_suffix_dialog(&self) {
        let dialog = gtk4::Window::builder()
            .title("Prefix/Suffix Lines")
            .modal(true)
            .transient_for(self)
            .default_width(380)
            .build();

        let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        vbox.set_margin_all(12);
        dialog.set_child(Some(&vbox));

        let prefix_label = gtk4::Label::new(Some("Prefix (added to the start of each line):"));
        prefix_label.set_halign(gtk4::Align::Start);
        let prefix_entry = gtk4::Entry::new();
        prefix_entry.set_hexpand(true);

        let suffix_label = gtk4::Label::new(Some("Suffix (added to the end of each line):"));
        suffix_label.set_halign(gtk4::Align::Start);
        suffix_label.set_margin_top(6);
        let suffix_entry = gtk4::Entry::new();
        suffix_entry.set_hexpand(true);

        vbox.append(&prefix_label);
        vbox.append(&prefix_entry);
        vbox.append(&suffix_label);
        vbox.append(&suffix_entry);

        let button_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        button_box.set_halign(gtk4::Align::End);
        button_box.set_margin_top(12);
        let cancel_btn = gtk4::Button::with_label("Cancel");
        let apply_btn = gtk4::Button::with_label("Apply");
        apply_btn.add_css_class("suggested-action");
        button_box.append(&cancel_btn);
        button_box.append(&apply_btn);
        vbox.append(&button_box);

        let dialog_weak = dialog.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(d) = dialog_weak.upgrade() {
                d.close();
            }
        });

        let window = self.clone();
        let dialog_weak = dialog.downgrade();
        let prefix_entry_c = prefix_entry.clone();
        let suffix_entry_c = suffix_entry.clone();
        apply_btn.connect_clicked(move |_| {
            let prefix = prefix_entry_c.text().to_string();
            let suffix = suffix_entry_c.text().to_string();
            if prefix.is_empty() && suffix.is_empty() {
                if let Some(d) = dialog_weak.upgrade() {
                    d.close();
                }
                return;
            }
            if let Some(tab_view) = window.imp().tab_view.borrow().as_ref() {
                if let Some(editor) = tab_view.current_editor() {
                    editor.apply_transform(true, move |t| {
                        crate::editor::transforms::prefix_suffix_lines(t, &prefix, &suffix)
                    });
                }
            }
            if let Some(d) = dialog_weak.upgrade() {
                d.close();
            }
        });

        // Apply when Enter is pressed in either field.
        let apply_btn_c = apply_btn.clone();
        prefix_entry.connect_activate(move |_| apply_btn_c.emit_clicked());
        let apply_btn_c = apply_btn.clone();
        suffix_entry.connect_activate(move |_| apply_btn_c.emit_clicked());

        dialog.present();
    }

    /// Show a simple informational / error message.
    pub(super) fn show_message(&self, title: &str, message: &str) {
        #[cfg(test)]
        SHOWN_MESSAGES.with(|m| m.borrow_mut().push(format!("{title}: {message}")));
        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(title)
            .detail(message)
            .build();
        dialog.show(Some(self));
    }

    fn factories_dir() -> PathBuf {
        Settings::config_dir().join("factories")
    }

    fn list_factory_names() -> Vec<String> {
        let mut names = Vec::new();
        if let Ok(entries) = std::fs::read_dir(Self::factories_dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("json") {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        names.push(stem.to_string());
                    }
                }
            }
        }
        names.sort();
        names
    }

    fn show_sort_dialog(&self) {
        use crate::editor::transforms as tx;
        let dialog = gtk4::Window::builder()
            .title("Sort Lines")
            .modal(true)
            .transient_for(self)
            .default_width(320)
            .build();
        let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        vbox.set_margin_all(12);
        dialog.set_child(Some(&vbox));

        let descending = gtk4::CheckButton::with_label("Descending");
        let case_insensitive = gtk4::CheckButton::with_label("Case-insensitive");
        let remove_dupes = gtk4::CheckButton::with_label("Remove duplicate lines");
        vbox.append(&descending);
        vbox.append(&case_insensitive);
        vbox.append(&remove_dupes);

        let button_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        button_box.set_halign(gtk4::Align::End);
        button_box.set_margin_top(12);
        let cancel_btn = gtk4::Button::with_label("Cancel");
        let sort_btn = gtk4::Button::with_label("Sort");
        sort_btn.add_css_class("suggested-action");
        button_box.append(&cancel_btn);
        button_box.append(&sort_btn);
        vbox.append(&button_box);

        let dialog_weak = dialog.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(d) = dialog_weak.upgrade() {
                d.close();
            }
        });

        let window = self.clone();
        let dialog_weak = dialog.downgrade();
        sort_btn.connect_clicked(move |_| {
            let desc = descending.is_active();
            let ci = case_insensitive.is_active();
            let dedup = remove_dupes.is_active();
            let editor = {
                let tv = window.imp().tab_view.borrow();
                tv.as_ref().and_then(|t| t.current_editor())
            };
            if let Some(e) = editor {
                e.apply_transform(true, move |t| tx::sort_lines(t, desc, ci, dedup));
            }
            if let Some(d) = dialog_weak.upgrade() {
                d.close();
            }
        });

        dialog.present();
    }

    fn show_process_lines_dialog(&self) {
        use crate::editor::transforms as tx;
        let dialog = gtk4::Window::builder()
            .title("Process Lines Containing")
            .modal(true)
            .transient_for(self)
            .default_width(430)
            .build();
        let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        vbox.set_margin_all(12);
        dialog.set_child(Some(&vbox));

        let pattern_label = gtk4::Label::new(Some("Pattern:"));
        pattern_label.set_halign(gtk4::Align::Start);
        let pattern_entry = gtk4::Entry::new();
        pattern_entry.set_hexpand(true);
        vbox.append(&pattern_label);
        vbox.append(&pattern_entry);

        let regex_check = gtk4::CheckButton::with_label("Regular expression");
        let case_check = gtk4::CheckButton::with_label("Case-insensitive");
        vbox.append(&regex_check);
        vbox.append(&case_check);

        let action_label = gtk4::Label::new(Some("Action:"));
        action_label.set_halign(gtk4::Align::Start);
        action_label.set_margin_top(6);
        let action_dropdown = gtk4::DropDown::from_strings(&[
            "Remove matching lines",
            "Keep only matching lines",
            "Copy matching lines to a new document",
        ]);
        vbox.append(&action_label);
        vbox.append(&action_dropdown);

        let button_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        button_box.set_halign(gtk4::Align::End);
        button_box.set_margin_top(12);
        let cancel_btn = gtk4::Button::with_label("Cancel");
        let apply_btn = gtk4::Button::with_label("Apply");
        apply_btn.add_css_class("suggested-action");
        button_box.append(&cancel_btn);
        button_box.append(&apply_btn);
        vbox.append(&button_box);

        let dialog_weak = dialog.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(d) = dialog_weak.upgrade() {
                d.close();
            }
        });

        let window = self.clone();
        let dialog_weak = dialog.downgrade();
        apply_btn.connect_clicked(move |_| {
            let pattern = pattern_entry.text().to_string();
            if pattern.is_empty() {
                return;
            }
            let is_regex = regex_check.is_active();
            let ci = case_check.is_active();
            let action = action_dropdown.selected();

            let editor = {
                let tv = window.imp().tab_view.borrow();
                tv.as_ref().and_then(|t| t.current_editor())
            };
            let editor = match editor {
                Some(e) => e,
                None => return,
            };

            match action {
                0 | 1 => {
                    let keep = action == 1;
                    let pat = pattern.clone();
                    let res = editor.try_apply_transform(true, move |t| {
                        tx::filter_lines(t, &pat, is_regex, ci, keep)
                    });
                    if let Err(e) = res {
                        window.show_message("Invalid pattern", &e);
                        return;
                    }
                }
                _ => match tx::extract_matching_lines(&editor.target_text(), &pattern, is_regex, ci) {
                    Ok(extracted) => {
                        if let Some(tv) = window.imp().tab_view.borrow().as_ref() {
                            tv.add_new_file();
                            if let Some(new_editor) = tv.current_editor() {
                                new_editor.set_text(&extracted);
                            }
                        }
                    }
                    Err(e) => {
                        window.show_message("Invalid pattern", &e);
                        return;
                    }
                },
            }
            if let Some(d) = dialog_weak.upgrade() {
                d.close();
            }
        });

        dialog.present();
    }

    fn show_columns_dialog(&self) {
        use crate::editor::transforms as tx;
        let dialog = gtk4::Window::builder()
            .title("Columns")
            .modal(true)
            .transient_for(self)
            .default_width(360)
            .build();
        let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        vbox.set_margin_all(12);
        dialog.set_child(Some(&vbox));

        let delim_label = gtk4::Label::new(Some("Delimiter:"));
        delim_label.set_halign(gtk4::Align::Start);
        let delim_dropdown = gtk4::DropDown::from_strings(&["Comma", "Tab", "Semicolon", "Pipe", "Space"]);
        vbox.append(&delim_label);
        vbox.append(&delim_dropdown);

        let col_label = gtk4::Label::new(Some("Column number (1-based):"));
        col_label.set_halign(gtk4::Align::Start);
        col_label.set_margin_top(6);
        let col_entry = gtk4::Entry::new();
        col_entry.set_text("1");
        vbox.append(&col_label);
        vbox.append(&col_entry);

        let action_label = gtk4::Label::new(Some("Action:"));
        action_label.set_halign(gtk4::Align::Start);
        action_label.set_margin_top(6);
        let action_dropdown = gtk4::DropDown::from_strings(&[
            "Copy column to clipboard",
            "Cut column (copy and remove)",
            "Delete column",
        ]);
        vbox.append(&action_label);
        vbox.append(&action_dropdown);

        let button_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        button_box.set_halign(gtk4::Align::End);
        button_box.set_margin_top(12);
        let cancel_btn = gtk4::Button::with_label("Cancel");
        let apply_btn = gtk4::Button::with_label("Apply");
        apply_btn.add_css_class("suggested-action");
        button_box.append(&cancel_btn);
        button_box.append(&apply_btn);
        vbox.append(&button_box);

        let dialog_weak = dialog.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(d) = dialog_weak.upgrade() {
                d.close();
            }
        });

        let window = self.clone();
        let dialog_weak = dialog.downgrade();
        apply_btn.connect_clicked(move |_| {
            let delim = match delim_dropdown.selected() {
                1 => '\t',
                2 => ';',
                3 => '|',
                4 => ' ',
                _ => ',',
            };
            let col_num: usize = col_entry.text().trim().parse().unwrap_or(1);
            let index = col_num.saturating_sub(1);
            let action = action_dropdown.selected();

            let editor = {
                let tv = window.imp().tab_view.borrow();
                tv.as_ref().and_then(|t| t.current_editor())
            };
            let editor = match editor {
                Some(e) => e,
                None => return,
            };

            if action == 0 || action == 1 {
                let col = tx::extract_column(&editor.target_text(), delim, index);
                window.clipboard().set_text(&col);
            }
            if action == 1 || action == 2 {
                editor.apply_transform(true, move |t| tx::remove_column(t, delim, index));
            }
            if let Some(d) = dialog_weak.upgrade() {
                d.close();
            }
        });

        dialog.present();
    }

    fn show_text_factory_dialog(&self) {
        use crate::editor::transforms as tx;
        use std::rc::Rc;

        let steps: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

        let dialog = gtk4::Window::builder()
            .title("Text Factory")
            .modal(true)
            .transient_for(self)
            .default_width(470)
            .default_height(430)
            .build();
        let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        vbox.set_margin_all(12);
        dialog.set_child(Some(&vbox));

        let intro = gtk4::Label::new(Some(
            "Build an ordered chain of transformations, then apply it to the selection or document.",
        ));
        intro.set_wrap(true);
        intro.set_halign(gtk4::Align::Start);
        vbox.append(&intro);

        // Add-step row.
        let add_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let step_labels: Vec<&str> = tx::factory_steps().iter().map(|(_, label)| *label).collect();
        let step_dropdown = gtk4::DropDown::from_strings(&step_labels);
        step_dropdown.set_hexpand(true);
        let add_btn = gtk4::Button::with_label("Add Step");
        add_row.append(&step_dropdown);
        add_row.append(&add_btn);
        vbox.append(&add_row);

        // The current chain.
        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_vexpand(true);
        scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        let listbox = gtk4::ListBox::new();
        scrolled.set_child(Some(&listbox));
        vbox.append(&scrolled);

        let manage_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let up_btn = gtk4::Button::with_label("Move Up");
        let down_btn = gtk4::Button::with_label("Move Down");
        let remove_btn = gtk4::Button::with_label("Remove");
        manage_row.append(&up_btn);
        manage_row.append(&down_btn);
        manage_row.append(&remove_btn);
        vbox.append(&manage_row);

        // Save / load row.
        let io_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let name_entry = gtk4::Entry::new();
        name_entry.set_placeholder_text(Some("Factory name"));
        name_entry.set_hexpand(true);
        let save_btn = gtk4::Button::with_label("Save");
        let names = Self::list_factory_names();
        let name_refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        let load_dropdown = gtk4::DropDown::from_strings(&name_refs);
        let load_btn = gtk4::Button::with_label("Load");
        io_row.append(&name_entry);
        io_row.append(&save_btn);
        io_row.append(&load_dropdown);
        io_row.append(&load_btn);
        vbox.append(&io_row);

        let button_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        button_box.set_halign(gtk4::Align::End);
        let close_btn = gtk4::Button::with_label("Close");
        let apply_btn = gtk4::Button::with_label("Apply");
        apply_btn.add_css_class("suggested-action");
        button_box.append(&close_btn);
        button_box.append(&apply_btn);
        vbox.append(&button_box);

        // Repaint the chain list from `steps`.
        let refresh = {
            let listbox = listbox.clone();
            let steps = steps.clone();
            move || {
                listbox.remove_all();
                for id in steps.borrow().iter() {
                    let row_label = gtk4::Label::new(Some(tx::factory_step_label(id)));
                    row_label.set_halign(gtk4::Align::Start);
                    row_label.set_margin_top(4);
                    row_label.set_margin_bottom(4);
                    row_label.set_margin_start(6);
                    listbox.append(&row_label);
                }
            }
        };

        // Rebuild the "load" dropdown from the factories directory.
        let reload_list = {
            let load_dropdown = load_dropdown.clone();
            move || {
                let names = Self::list_factory_names();
                let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
                load_dropdown.set_model(Some(&gtk4::StringList::new(&refs)));
            }
        };

        {
            let steps = steps.clone();
            let refresh = refresh.clone();
            add_btn.connect_clicked(move |_| {
                let idx = step_dropdown.selected() as usize;
                if let Some((id, _)) = tx::factory_steps().get(idx) {
                    steps.borrow_mut().push((*id).to_string());
                    refresh();
                }
            });
        }
        {
            let steps = steps.clone();
            let refresh = refresh.clone();
            let listbox = listbox.clone();
            remove_btn.connect_clicked(move |_| {
                if let Some(row) = listbox.selected_row() {
                    let i = row.index();
                    if i >= 0 && (i as usize) < steps.borrow().len() {
                        steps.borrow_mut().remove(i as usize);
                        refresh();
                    }
                }
            });
        }
        {
            let steps = steps.clone();
            let refresh = refresh.clone();
            let listbox = listbox.clone();
            up_btn.connect_clicked(move |_| {
                if let Some(row) = listbox.selected_row() {
                    let i = row.index();
                    if i > 0 {
                        steps.borrow_mut().swap(i as usize, (i - 1) as usize);
                        refresh();
                        if let Some(r) = listbox.row_at_index(i - 1) {
                            listbox.select_row(Some(&r));
                        }
                    }
                }
            });
        }
        {
            let steps = steps.clone();
            let refresh = refresh.clone();
            let listbox = listbox.clone();
            down_btn.connect_clicked(move |_| {
                if let Some(row) = listbox.selected_row() {
                    let i = row.index();
                    let len = steps.borrow().len() as i32;
                    if i >= 0 && i + 1 < len {
                        steps.borrow_mut().swap(i as usize, (i + 1) as usize);
                        refresh();
                        if let Some(r) = listbox.row_at_index(i + 1) {
                            listbox.select_row(Some(&r));
                        }
                    }
                }
            });
        }
        {
            let steps = steps.clone();
            let name_entry = name_entry.clone();
            let window = self.clone();
            let reload_list = reload_list.clone();
            save_btn.connect_clicked(move |_| {
                match tx::save_factory(&Self::factories_dir(), &name_entry.text(), &steps.borrow()) {
                    Ok(_) => reload_list(),
                    Err(e) => window.show_message("Save Text Factory", &e),
                }
            });
        }
        {
            let steps = steps.clone();
            let refresh = refresh.clone();
            let load_dropdown = load_dropdown.clone();
            let window = self.clone();
            load_btn.connect_clicked(move |_| {
                let idx = load_dropdown.selected();
                let name = load_dropdown
                    .model()
                    .and_then(|m| m.downcast::<gtk4::StringList>().ok())
                    .and_then(|sl| sl.string(idx))
                    .map(|g| g.to_string());
                if let Some(name) = name {
                    let path = Self::factories_dir().join(format!("{}.json", name));
                    match std::fs::read_to_string(&path) {
                        Ok(content) => match serde_json::from_str::<Vec<String>>(&content) {
                            Ok(loaded) => {
                                *steps.borrow_mut() = loaded;
                                refresh();
                            }
                            Err(e) => window.show_message("Load failed", &e.to_string()),
                        },
                        Err(e) => window.show_message("Load failed", &e.to_string()),
                    }
                }
            });
        }
        {
            let steps = steps.clone();
            let window = self.clone();
            let dialog_weak = dialog.downgrade();
            apply_btn.connect_clicked(move |_| {
                let chain = steps.borrow().clone();
                if !chain.is_empty() {
                    let editor = {
                        let tv = window.imp().tab_view.borrow();
                        tv.as_ref().and_then(|t| t.current_editor())
                    };
                    if let Some(e) = editor {
                        e.apply_transform(true, move |t| tx::apply_factory(&chain, t));
                    }
                }
                if let Some(d) = dialog_weak.upgrade() {
                    d.close();
                }
            });
        }
        {
            let dialog_weak = dialog.downgrade();
            close_btn.connect_clicked(move |_| {
                if let Some(d) = dialog_weak.upgrade() {
                    d.close();
                }
            });
        }

        dialog.present();
    }

    // ------------------------------------------------ scripts and plugins --

    /// Read the scripts and plugins again: their menu, and their shortcuts.
    pub(crate) fn load_scripts(&self) {
        use crate::config::shortcuts::{self, same_keys, Shortcuts};
        let (commands, problems) = crate::scripts::all();
        let Some(app) = self.application().and_downcast::<IndiEditApp>() else { return };
        // The shortcuts they ask for, unless another command has it (the
        // user can still give them it in Preferences ▸ Shortcuts).
        shortcuts::set_requested(Default::default());
        let user = Shortcuts::load();
        let mut requested: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        let mut clashes = Vec::new();
        for command in &commands {
            let Some(shortcut) = &command.shortcut else { continue };
            let detailed = gio::Action::print_detailed_name("win.run-script", Some(&command.id().to_variant())).to_string();
            let taken = gtk4::accelerator_parse(shortcut).is_none()
                || !user.users_of(shortcut, &detailed).is_empty()
                || requested.values().flatten().any(|a| same_keys(a, shortcut));
            if taken {
                clashes.push(format!("{} ({})", command.name, shortcut));
                continue;
            }
            requested.insert(detailed, vec![shortcut.clone()]);
        }
        shortcuts::set_requested(requested);
        app.apply_shortcuts();
        if let Some(menu) = self.imp().scripts_menu.borrow().clone() {
            menu.remove_all();
            let mut plugins: Vec<(String, gio::Menu)> = Vec::new();
            for command in &commands {
                let item = gio::MenuItem::new(Some(&command.name), None);
                item.set_action_and_target_value(Some("win.run-script"), Some(&command.id().to_variant()));
                match &command.plugin {
                    None => menu.append_item(&item),
                    Some(plugin) => {
                        if !plugins.iter().any(|(name, _)| name == plugin) {
                            let submenu = gio::Menu::new();
                            menu.append_submenu(Some(plugin), &submenu);
                            plugins.push((plugin.clone(), submenu));
                        }
                        if let Some((_, submenu)) = plugins.iter().find(|(name, _)| name == plugin) {
                            submenu.append_item(&item);
                        }
                    }
                }
            }
            if menu.n_items() == 0 {
                // An action that does not exist: shown greyed out.
                menu.append(Some("No Scripts Yet (Open Scripts Folder adds one)"), Some("win.no-scripts"));
            }
        }
        self.imp().commands.replace(commands);
        if !problems.is_empty() {
            let list: Vec<String> = problems.iter().map(|(plugin, why)| format!("{}: {}", plugin, why)).collect();
            self.notice(&format!("Plugins not loaded: {}", list.join("; ")));
        } else if !clashes.is_empty() {
            self.notice(&format!("Shortcuts taken already, so not given: {}", clashes.join(", ")));
        }
    }

    /// Read the scripts and plugins again whenever their folders change.
    fn watch_scripts(&self) {
        let mut monitors = Vec::new();
        for folder in [crate::scripts::scripts_folder(), crate::scripts::plugins_folder()] {
            let Ok(monitor) = gio::File::for_path(&folder).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) else { continue };
            let window = self.downgrade();
            let pending: std::rc::Rc<RefCell<Option<glib::SourceId>>> = Default::default();
            monitor.connect_changed(move |_, _, _, _| {
                // Once things settle (an editor saving writes more than once).
                if let Some(id) = pending.borrow_mut().take() {
                    id.remove();
                }
                let window = window.clone();
                let done = pending.clone();
                let id = glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    done.borrow_mut().take();
                    if let Some(window) = window.upgrade() {
                        window.load_scripts();
                    }
                });
                pending.replace(Some(id));
            });
            monitors.push(monitor);
        }
        self.imp().scripts_monitors.replace(monitors);
    }

    /// Open the scripts (or plugins) folder in the file manager, making it
    /// the first time, with an example script (or a README saying what a
    /// plugin is) in it.
    pub(crate) fn open_scripts_folder(&self, plugins: bool) {
        let folder = if plugins { crate::scripts::plugins_folder() } else { crate::scripts::scripts_folder() };
        if let Err(e) = std::fs::create_dir_all(&folder) {
            self.show_message("Scripts", &format!("{} could not be made: {}", folder.display(), e));
            return;
        }
        let empty = std::fs::read_dir(&folder).map(|mut d| d.next().is_none()).unwrap_or(false);
        if empty && plugins {
            let _ = std::fs::write(folder.join("README.md"), crate::scripts::PLUGINS_README);
        } else if empty {
            use std::os::unix::fs::PermissionsExt;
            let example = folder.join("sort-lines-example.sh");
            if std::fs::write(&example, crate::scripts::EXAMPLE).is_ok() {
                let _ = std::fs::set_permissions(&example, std::fs::Permissions::from_mode(0o755));
            }
        }
        self.watch_scripts();
        self.load_scripts();
        self.show_folder(&folder);
        self.notice(if plugins {
            "Plugins folder opened: each plugin is a folder in it with a plugin.toml (see its README.md)"
        } else {
            "Scripts folder opened: every executable file in it is a command in Tools \u{2192} Scripts"
        });
    }

    /// Show `folder` in the file manager.
    #[cfg(not(test))]
    fn show_folder(&self, folder: &Path) {
        let launcher = gtk4::FileLauncher::new(Some(&gio::File::for_path(folder)));
        let window = self.downgrade();
        let shown = folder.to_path_buf();
        launcher.launch(Some(self), gio::Cancellable::NONE, move |result| {
            if let (Err(e), Some(window)) = (result, window.upgrade()) {
                window.show_message("Could Not Open the Folder", &format!("{}: {}", shown.display(), e.message()));
            }
        });
    }

    /// The folders shown in the file manager, for tests (which open none).
    #[cfg(test)]
    fn show_folder(&self, folder: &Path) {
        SHOWN_FOLDERS.with(|shown| shown.borrow_mut().push(folder.to_path_buf()));
    }

    /// Open `uri` in the web browser. If that fails, say so and give the
    /// address, so it can be typed into a browser instead.
    #[cfg(not(test))]
    fn open_web_page(&self, uri: &str) {
        let window = self.downgrade();
        let shown = uri.to_string();
        gtk4::UriLauncher::new(uri).launch(Some(self), gio::Cancellable::NONE, move |result| {
            if let (Err(e), Some(window)) = (result, window.upgrade()) {
                window.show_message("Could Not Open the Web Page", &format!("{}\n\n{shown}", e.message()));
            }
        });
    }

    /// Follow a link clicked in the preview: a web or mail address in the
    /// browser, a file in a tab (as text, never run), anything else refused
    /// with a word in the status bar.
    pub(crate) fn open_preview_link(&self, href: &str) {
        use crate::editor::markup::{link_target, LinkTarget};
        match link_target(href, self.current_file_path().as_deref()) {
            LinkTarget::Web(address) => self.open_web_page(&address),
            LinkTarget::File(path) if path.is_file() => self.open_file(&path),
            LinkTarget::File(path) => self.notice(&format!("There's no file {}", path.display())),
            LinkTarget::Anchor => {}
            LinkTarget::Refused(what) => {
                self.notice(&format!("Links to {what} aren't opened from the preview: only web pages, mail addresses and files"))
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn preview_label_for_test(&self) -> gtk4::Label {
        self.imp().preview_label.borrow().clone().expect("the preview")
    }

    /// The pages opened in the browser, for tests (which open none).
    #[cfg(test)]
    fn open_web_page(&self, uri: &str) {
        OPENED_PAGES.with(|opened| opened.borrow_mut().push(uri.to_string()));
    }

    #[cfg(test)]
    pub(crate) fn opened_pages_for_test() -> Vec<String> {
        OPENED_PAGES.with(|opened| opened.borrow().clone())
    }

    /// The strip under the menus that offers a newer version: what it is and
    /// what's new, Download (its page, in the browser), Skip This Version,
    /// and a close button for "not now". Hidden until there is one.
    fn create_update_banner(&self) -> UpdateBanner {
        thread_local! {
            static CSS: std::cell::OnceCell<()> = const { std::cell::OnceCell::new() };
        }
        CSS.with(|css| {
            css.get_or_init(|| {
                let provider = gtk4::CssProvider::new();
                provider.load_from_string(
                    ".indiedit-update { padding: 8px 12px; \
                     background-color: alpha(@accent_bg_color, 0.15); \
                     border-bottom: 1px solid alpha(currentColor, 0.12); }",
                );
                if let Some(display) = gtk4::gdk::Display::default() {
                    gtk4::style_context_add_provider_for_display(&display, &provider, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
                }
            });
        });

        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        bar.add_css_class("indiedit-update");
        bar.set_visible(false);
        let icon = gtk4::Image::from_icon_name("software-update-available-symbolic");
        icon.set_valign(gtk4::Align::Center);
        bar.append(&icon);

        let text = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.set_valign(gtk4::Align::Center);
        let title = gtk4::Label::new(None);
        title.set_xalign(0.0);
        title.set_wrap(true);
        title.add_css_class("heading");
        let notes = gtk4::Label::new(None);
        notes.set_xalign(0.0);
        notes.set_wrap(true);
        // At most three lines; all of it in the tooltip.
        notes.set_lines(3);
        notes.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        text.append(&title);
        text.append(&notes);
        bar.append(&text);

        let download = gtk4::Button::with_label("Download");
        download.add_css_class("suggested-action");
        download.set_valign(gtk4::Align::Center);
        let skip = gtk4::Button::with_label("Skip This Version");
        skip.set_valign(gtk4::Align::Center);
        let close = gtk4::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.set_valign(gtk4::Align::Center);
        close.set_tooltip_text(Some("Not now"));
        bar.append(&download);
        bar.append(&skip);
        bar.append(&close);

        let window = self.downgrade();
        download.connect_clicked(move |_| {
            if let Some(window) = window.upgrade() {
                window.download_update();
            }
        });
        let window = self.downgrade();
        skip.connect_clicked(move |_| {
            if let Some(window) = window.upgrade() {
                window.skip_update();
            }
        });
        let window = self.downgrade();
        close.connect_clicked(move |_| {
            if let Some(window) = window.upgrade() {
                window.hide_update_banner();
            }
        });

        UpdateBanner { bar, title, notes, download, skip, close, offered: RefCell::new(None) }
    }

    /// Look for a newer version of indiEdit (see `updates`). Asked for (Help ▸
    /// Check for Updates), the answer is always given: the newer version,
    /// even one skipped before, or that this is the newest, or why it
    /// couldn't be found out. Otherwise (the day's check) only a newer
    /// version not skipped is offered, and nothing is said if the check
    /// fails; it's tried again next time indiEdit starts. A Flatpak isn't
    /// looked for: Flatpak updates it.
    pub(crate) fn check_for_updates(&self, asked: bool) {
        if crate::execution::host::is_outside() {
            if asked {
                let version = crate::updates::current_version();
                let how = "It is installed as a Flatpak, which your software center updates, or \u{201c}flatpak update\u{201d} in a terminal.";
                self.show_message("Updates Come from Flatpak", &format!("You have indiEdit {version}. {how}"));
            }
            return;
        }
        let imp = self.imp();
        if imp.update_checking.replace(true) {
            return;
        }
        let window = self.downgrade();
        let url = Self::update_url();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || crate::updates::fetch(&url))
                .await
                .unwrap_or_else(|_| Err("The check stopped unexpectedly.".to_string()));
            if let Some(window) = window.upgrade() {
                window.imp().update_checking.set(false);
                window.update_checked(result, asked);
            }
        });
    }

    #[cfg(not(test))]
    fn update_url() -> String {
        crate::updates::latest_url()
    }

    /// Where tests serve latest.json from (see `set_update_url_for_test`).
    #[cfg(test)]
    fn update_url() -> String {
        UPDATE_URL.with(|url| url.borrow().clone())
    }

    #[cfg(test)]
    pub(crate) fn set_update_url_for_test(url: &str) {
        UPDATE_URL.with(|u| *u.borrow_mut() = url.to_string());
    }

    fn update_checked(&self, result: Result<crate::updates::Latest, String>, asked: bool) {
        use crate::updates::{current_version, is_newer, now, State};
        let current = current_version();
        match result {
            Ok(latest) => {
                let mut state = State::load();
                state.last_check = Some(now());
                state.save();
                if asked && is_newer(&latest.version, current) || !asked && state.offers(&latest, current) {
                    self.offer_update(latest);
                } else if asked {
                    self.hide_update_banner();
                    self.show_message("indiEdit Is Up to Date", &format!("You have indiEdit {current}, the newest version."));
                }
            }
            Err(e) if asked => self.show_message("Could Not Check for Updates", &e),
            Err(e) => log::info!("Could not check for a newer indiEdit: {}", e),
        }
    }

    /// Show the banner offering `latest` (in focus mode, once it's left).
    fn offer_update(&self, latest: crate::updates::Latest) {
        let imp = self.imp();
        let banner = imp.update_banner.borrow();
        let Some(banner) = banner.as_ref() else { return };
        banner.title.set_text(&format!(
            "indiEdit {} is available (you have {})",
            latest.version,
            crate::updates::current_version()
        ));
        let notes = latest.notes.trim();
        banner.notes.set_text(notes);
        banner.notes.set_visible(!notes.is_empty());
        banner.notes.set_tooltip_text((!notes.is_empty()).then_some(notes));
        banner.offered.replace(Some(latest));
        match imp.focus.borrow_mut().as_mut() {
            Some(before) => before.update_banner = true,
            None => banner.bar.set_visible(true),
        }
    }

    fn hide_update_banner(&self) {
        let imp = self.imp();
        if let Some(banner) = imp.update_banner.borrow().as_ref() {
            banner.bar.set_visible(false);
        }
        if let Some(before) = imp.focus.borrow_mut().as_mut() {
            before.update_banner = false;
        }
    }

    /// Download: the new version's page, in the browser.
    fn download_update(&self) {
        let page = self.imp().update_banner.borrow().as_ref().and_then(|b| b.offered.borrow().as_ref().map(|l| l.page().to_string()));
        self.hide_update_banner();
        if let Some(page) = page {
            self.open_web_page(&page);
        }
    }

    /// Skip This Version: the day's check doesn't offer it again.
    fn skip_update(&self) {
        let version = self.imp().update_banner.borrow().as_ref().and_then(|b| b.offered.borrow().as_ref().map(|l| l.version.clone()));
        self.hide_update_banner();
        if let Some(version) = version {
            let mut state = crate::updates::State::load();
            state.skipped = Some(version);
            state.save();
        }
    }

    /// The banner's title and notes while it shows, and its buttons, for tests.
    #[cfg(test)]
    pub(crate) fn update_banner_for_test(&self) -> (Option<(String, String)>, [gtk4::Button; 3]) {
        let banner = self.imp().update_banner.borrow();
        let banner = banner.as_ref().expect("the banner");
        let shown = banner.bar.is_visible().then(|| (banner.title.text().to_string(), banner.notes.text().to_string()));
        (shown, [banner.download.clone(), banner.skip.clone(), banner.close.clone()])
    }

    #[cfg(test)]
    pub(crate) fn update_checking_for_test(&self) -> bool {
        self.imp().update_checking.get()
    }

    #[cfg(test)]
    pub(crate) fn set_sidebar_path_for_test(&self, path: &Path) {
        self.set_sidebar_path(path);
    }

    #[cfg(test)]
    pub(crate) fn sidebar_path_for_test(&self) -> Option<PathBuf> {
        self.imp().sidebar.borrow().as_ref().and_then(|s| s.current_directory())
    }

    #[cfg(test)]
    pub(crate) fn shown_folders_for_test() -> Vec<PathBuf> {
        SHOWN_FOLDERS.with(|shown| shown.borrow().clone())
    }

    /// The details of the current document, for a script.
    fn script_context(&self, editor: &EditorView) -> crate::scripts::run::Context {
        let (line, column) = editor.cursor_position();
        let buffer = editor.text_buffer();
        let selection = buffer
            .as_ref()
            .and_then(|b| b.selection_bounds().map(|(a, z)| b.text(&a, &z, false).to_string()))
            .unwrap_or_default();
        let word = buffer
            .as_ref()
            .map(|b| {
                let at = b.iter_at_mark(&b.get_insert());
                let (mut start, mut end) = (at, at);
                if !start.starts_word() {
                    start.backward_word_start();
                }
                if !end.ends_word() {
                    end.forward_word_end();
                }
                if start.offset() < end.offset() && at.offset() >= start.offset() && at.offset() <= end.offset() {
                    b.text(&start, &end, false).to_string()
                } else {
                    String::new()
                }
            })
            .unwrap_or_default();
        crate::scripts::run::Context {
            file: editor.file_path(),
            language: editor.language_id(),
            line,
            column,
            word,
            selection,
            project: self.project().map(|p| p.root()).or_else(|| self.imp().sidebar.borrow().as_ref().and_then(|s| s.current_directory())),
        }
    }

    /// Run the script or plugin command `id` on the current document.
    pub(crate) fn run_script(&self, id: &str) {
        let Some(command) = self.imp().commands.borrow().iter().find(|c| c.id() == id).cloned() else {
            self.notice(&format!("There is no script \u{201c}{}\u{201d} now", id));
            return;
        };
        let Some(editor) = self.current_editor() else { return };
        if !command.applies_to(editor.language_id().as_deref()) {
            self.notice(&format!("{} is for {} documents", command.name, command.languages.join(", ")));
            return;
        }
        let name = command.name.clone();
        let input = command.input;
        let output = command.output;
        self.run_on_document(&editor, &name, input, output, false, move |target, context, text| {
            let command = command.clone();
            Box::pin(async move { crate::scripts::run::run(&target, &command, &context, text).await })
        });
    }

    /// After `editor` is saved as `path`: the scripts that run on saving.
    fn run_save_scripts(&self, editor: &EditorView, path: &Path) {
        // Not for the scripts themselves, nor for copies of remote files
        // being sent.
        if path.starts_with(crate::scripts::scripts_folder()) || path.starts_with(crate::scripts::plugins_folder()) {
            return;
        }
        let commands: Vec<crate::scripts::Command> = self
            .imp()
            .commands
            .borrow()
            .iter()
            .filter(|c| c.on_save && c.applies_to(editor.language_id().as_deref()))
            .cloned()
            .collect();
        for command in commands {
            // On saving, a script does not change the document (that would
            // need saving again): what it prints goes to the status bar or
            // the Output tab.
            let output = match command.output {
                crate::scripts::Output::Panel | crate::scripts::Output::Clipboard | crate::scripts::Output::Nothing => command.output,
                _ => crate::scripts::Output::Notice,
            };
            let name = command.name.clone();
            let input = if command.input == crate::scripts::Input::None { command.input } else { crate::scripts::Input::Document };
            self.run_on_document(editor, &name, input, output, true, move |target, context, text| {
                let command = command.clone();
                Box::pin(async move { crate::scripts::run::run(&target, &command, &context, text).await })
            });
        }
    }

    /// Run something on `editor`'s text (`input` of it) and put what it
    /// prints where `output` says. Quietly (in the status bar and the
    /// Output tab, not in a dialog) if `quiet`. It runs where the project's
    /// tools do; a box is started for it only if the user asked for it to
    /// run (which `quiet` says they didn't).
    fn run_on_document(
        &self,
        editor: &EditorView,
        name: &str,
        input: crate::scripts::Input,
        output: crate::scripts::Output,
        quiet: bool,
        runner: impl FnOnce(
                Target,
                crate::scripts::run::Context,
                Option<String>,
            ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<crate::scripts::run::Finished, String>>>>
            + 'static,
    ) {
        let context = self.script_context(editor);
        let path = context.file.clone().or_else(|| context.project.clone());
        let target = path.map(|path| crate::config::tools::target_for(&path)).unwrap_or_default();
        if !target.is_box() {
            self.run_on_document_in(target, editor, name, input, output, quiet, runner);
            return;
        }
        let folder = crate::scripts::run::folder(&context);
        let (editor, name) = (editor.downgrade(), name.to_string());
        if quiet {
            let window = self.downgrade();
            glib::MainContext::default().spawn_local(async move {
                let ready = crate::execution::ready(&target, Some(&folder), false, Default::default()).await;
                let (Some(window), Some(editor)) = (window.upgrade(), editor.upgrade()) else { return };
                match ready {
                    Ok(()) => window.run_on_document_in(target, &editor, &name, input, output, quiet, runner),
                    Err(problem) => window.notice(&format!("{} did not run: {}", name, problem.explain(target.label()))),
                }
            });
            return;
        }
        let once = std::cell::Cell::new(Some(runner));
        let go = move |window: &MainWindow, target: &Target| {
            if let (Some(runner), Some(editor)) = (once.take(), editor.upgrade()) {
                window.run_on_document_in(target.clone(), &editor, &name, input, output, quiet, runner);
            }
        };
        self.when_ready(&target, Some(&folder), Purpose::Run, Default::default(), go, |_, _| {});
    }

    /// [`Self::run_on_document`], in the place `target`, which is ready.
    #[allow(clippy::too_many_arguments)]
    fn run_on_document_in(
        &self,
        place: Target,
        editor: &EditorView,
        name: &str,
        input: crate::scripts::Input,
        output: crate::scripts::Output,
        quiet: bool,
        runner: impl FnOnce(
                Target,
                crate::scripts::run::Context,
                Option<String>,
            ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<crate::scripts::run::Finished, String>>>>
            + 'static,
    ) {
        use crate::scripts::{Input, Output};
        let Some(buffer) = editor.text_buffer() else { return };
        let context = self.script_context(editor);
        // The text it works on, held by marks so typing meanwhile does no harm.
        let (start, end) = match (input, buffer.selection_bounds()) {
            (Input::Selection, Some((a, z))) => (a, z),
            (Input::None, _) => {
                let at = buffer.iter_at_mark(&buffer.get_insert());
                (at, at)
            }
            _ => buffer.bounds(),
        };
        let text = (input != Input::None).then(|| buffer.text(&start, &end, false).to_string());
        let whole = start.is_start() && end.is_end();
        let start_mark = buffer.create_mark(None, &start, true);
        let end_mark = buffer.create_mark(None, &end, false);
        let window = self.downgrade();
        let target = editor.downgrade();
        let name = name.to_string();
        self.notice(&format!("Running {}\u{2026}", name));
        let ended_with_newline = text.as_deref().is_some_and(|t| t.ends_with('\n'));
        glib::MainContext::default().spawn_local(async move {
            let result = runner(place, context, text).await;
            let (Some(window), Some(editor)) = (window.upgrade(), target.upgrade()) else { return };
            let finish = |buffer: &gtk4::TextBuffer| {
                buffer.delete_mark(&start_mark);
                buffer.delete_mark(&end_mark);
            };
            let done = match result {
                Ok(done) => done,
                Err(e) => {
                    finish(&buffer);
                    let message = format!("{} could not be run: {}", name, e);
                    if quiet { window.notice(&message) } else { window.show_message("Script", &message) }
                    return;
                }
            };
            if !done.succeeded() {
                finish(&buffer);
                let said = if done.errors.trim().is_empty() { done.output.clone() } else { done.errors.clone() };
                let code = done.code.map(|c| format!("exit code {}", c)).unwrap_or_else(|| "stopped".into());
                window.show_script_output(&name, &format!("{}\n{}", said.trim_end(), ""));
                let first = said.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
                let message = format!("{} failed ({}){}", name, code, if first.is_empty() { String::new() } else { format!(": {}", first) });
                if quiet { window.notice(&message) } else { window.show_message("Script", &message) }
                return;
            }
            let mut printed = done.output;
            // A filter's added final line break, where its input had none.
            if !ended_with_newline && printed.ends_with('\n') && matches!(output, Output::Replace | Output::Insert) {
                printed.pop();
            }
            match output {
                Output::Replace | Output::Document | Output::Insert => {
                    let (mut from, mut to) = match output {
                        Output::Document => buffer.bounds(),
                        Output::Insert => {
                            let at = buffer.iter_at_mark(&buffer.get_insert());
                            (at, at)
                        }
                        _ => (buffer.iter_at_mark(&start_mark), buffer.iter_at_mark(&end_mark)),
                    };
                    let line = editor.cursor_position().0;
                    buffer.begin_user_action();
                    buffer.delete(&mut from, &mut to);
                    buffer.insert(&mut from, &printed);
                    buffer.end_user_action();
                    if output == Output::Document || (output == Output::Replace && whole) {
                        // Where the cursor was, as near as can be.
                        editor.goto_line(line);
                    }
                    window.notice(&format!("{} done", name));
                }
                Output::New => {
                    window.new_file();
                    if let Some(fresh) = window.current_editor() {
                        fresh.set_text(&printed);
                        if let Some(language) = editor.language_id() {
                            fresh.set_language(&language);
                        }
                    }
                }
                Output::Notice => {
                    let first = printed.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
                    window.notice(&if first.is_empty() { format!("{} done", name) } else { first });
                }
                Output::Panel => {
                    window.show_script_output(&name, &printed);
                }
                Output::Clipboard => {
                    window.clipboard().set_text(&printed);
                    window.notice(&format!("{}: copied", name));
                }
                Output::Nothing => window.notice(&format!("{} done", name)),
            }
            finish(&buffer);
        });
    }

    /// Show what a script printed, in the Output tab.
    fn show_script_output(&self, name: &str, text: &str) {
        let existing = self.imp().script_output.borrow().clone();
        let (scrolled, view) = existing.unwrap_or_else(|| {
            let view = gtk4::TextView::new();
            view.set_editable(false);
            view.set_monospace(true);
            view.set_left_margin(6);
            view.set_wrap_mode(gtk4::WrapMode::WordChar);
            let scrolled = gtk4::ScrolledWindow::new();
            scrolled.set_child(Some(&view));
            scrolled.set_vexpand(true);
            self.imp().script_output.replace(Some((scrolled.clone(), view.clone())));
            (scrolled, view)
        });
        view.buffer().set_text(&format!("{}\n\n{}", name, text));
        if let Some(terminal) = self.imp().terminal.borrow().as_ref() {
            terminal.show_page(&scrolled, "Output");
        }
    }

    /// The text in the Output tab, for tests.
    #[cfg(test)]
    pub(crate) fn script_output_text(&self) -> Option<String> {
        let (_, view) = self.imp().script_output.borrow().clone()?;
        let buffer = view.buffer();
        Some(buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string())
    }

    /// Apply Filter: run a shell command on the selection (or the
    /// document), and put what it prints in its place.
    fn show_apply_filter(&self) {
        let dialog = gtk4::Window::builder()
            .title("Apply Filter")
            .modal(true)
            .transient_for(self)
            .default_width(520)
            .resizable(false)
            .build();
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        content.set_margin_all(16);
        let entry = gtk4::Entry::new();
        entry.set_placeholder_text(Some("sort -u, column -t, jq ., fmt -w 72, tr a-z A-Z\u{2026}"));
        entry.set_activates_default(true);
        content.append(&entry);
        let hint = gtk4::Label::new(Some(
            "A shell command, given the selection (or the whole document) on its input; what it prints takes its place.",
        ));
        hint.set_wrap(true);
        hint.set_width_chars(56);
        hint.set_max_width_chars(56);
        hint.set_xalign(0.0);
        hint.add_css_class("dim-label");
        content.append(&hint);
        let recent = recent_filters();
        if !recent.is_empty() {
            let list = gtk4::ListBox::new();
            list.add_css_class("boxed-list");
            for command in &recent {
                let label = gtk4::Label::new(Some(command));
                label.set_xalign(0.0);
                label.set_margin_start(8);
                label.set_margin_top(4);
                label.set_margin_bottom(4);
                label.add_css_class("monospace");
                label.set_ellipsize(pango::EllipsizeMode::End);
                list.append(&label);
            }
            let e = entry.clone();
            list.connect_row_selected(move |_, row| {
                if let Some(command) = row.and_then(|r| recent.get(r.index() as usize)) {
                    e.set_text(command);
                    e.set_position(-1);
                }
            });
            content.append(&list);
        }
        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        buttons.set_halign(gtk4::Align::End);
        let cancel = gtk4::Button::with_label("Cancel");
        let apply = gtk4::Button::with_label("Apply");
        apply.add_css_class("suggested-action");
        buttons.append(&cancel);
        buttons.append(&apply);
        content.append(&buttons);
        dialog.set_child(Some(&content));
        dialog.set_default_widget(Some(&apply));
        let d = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
        let window = self.downgrade();
        let d = dialog.downgrade();
        apply.connect_clicked(move |_| {
            let line = entry.text().trim().to_string();
            if line.is_empty() {
                return;
            }
            if let Some(d) = d.upgrade() {
                d.close();
            }
            if let Some(window) = window.upgrade() {
                window.apply_filter(&line);
            }
        });
        dialog.present();
    }

    /// Run the shell command `line` on the selection (or the document) and
    /// put what it prints in its place.
    pub(crate) fn apply_filter(&self, line: &str) {
        let Some(editor) = self.current_editor() else { return };
        remember_filter(line);
        let command = line.to_string();
        self.run_on_document(
            &editor,
            line,
            crate::scripts::Input::Selection,
            crate::scripts::Output::Replace,
            false,
            move |target, context, text| Box::pin(async move { crate::scripts::run::run_shell(&target, &command, &context, text).await }),
        );
    }

    /// Every command a shortcut can be given, with its place in the menus:
    /// the menus' commands (but not the lists of recent files and projects,
    /// which change), and those with no menu item.
    pub(crate) fn shortcut_commands(&self) -> Vec<(String, String)> {
        let mut entries: Vec<PaletteEntry> = Vec::new();
        if let Some(menu) = self.imp().menu_model.borrow().clone() {
            collect_menu(menu.upcast_ref(), "", &mut entries);
        }
        let mut commands: Vec<(String, String)> = Vec::new();
        for entry in entries {
            let changing = ["win.recent-file-", "win.open-recent-project", "win.no-"].iter().any(|p| entry.action.starts_with(p));
            let detailed = gio::Action::print_detailed_name(&entry.action, entry.target.as_ref()).to_string();
            if !changing && !commands.iter().any(|(_, d)| *d == detailed) {
                commands.push((entry.label, detailed));
            }
        }
        for (label, action) in [("View \u{25b8} Next Tab", "win.next-tab"), ("View \u{25b8} Previous Tab", "win.prev-tab")] {
            if !commands.iter().any(|(_, d)| d == action) {
                commands.push((label.to_string(), action.to_string()));
            }
        }
        commands
    }

    /// The command palette: every command of the menus (and the scripts),
    /// found by typing a few letters of its name.
    fn show_command_palette(&self) {
        let mut entries: Vec<PaletteEntry> = Vec::new();
        if let Some(menu) = self.imp().menu_model.borrow().clone() {
            collect_menu(menu.upcast_ref(), "", &mut entries);
        }
        let app = self.application();
        // Only what can be done now.
        entries.retain(|e| {
            let (group, name) = e.action.split_once('.').unwrap_or(("", &e.action));
            match group {
                "win" => self.lookup_action(name).is_some_and(|a| a.is_enabled()),
                "app" => app.as_ref().and_then(|a| a.lookup_action(name)).is_some_and(|a| a.is_enabled()),
                _ => false,
            }
        });
        for entry in &mut entries {
            let detailed = gio::Action::print_detailed_name(&entry.action, entry.target.as_ref()).to_string();
            entry.shortcut = app
                .as_ref()
                .and_then(|a| a.accels_for_action(&detailed).first().cloned())
                .and_then(|accel| gtk4::accelerator_parse(&accel))
                .map(|(key, mods)| gtk4::accelerator_get_label(key, mods).to_string())
                .unwrap_or_default();
        }
        let palette = CommandPalette::new(self, entries);
        palette.present();
    }

    // -------------------------------------------------------- debugging --

    fn debug_panel(&self) -> std::rc::Rc<crate::ui::debug_panel::DebugPanel> {
        if let Some(panel) = self.imp().debug_panel.borrow().clone() {
            return panel;
        }
        let panel = crate::ui::debug_panel::DebugPanel::new();
        let window = self.downgrade();
        panel.connect_frame_chosen(move |frame| {
            if let (Some(window), Some(path)) = (window.upgrade(), frame.path.as_ref()) {
                window.show_frame(path, frame.line);
            }
        });
        self.imp().debug_panel.replace(Some(panel.clone()));
        panel
    }

    fn show_debug_panel(&self) {
        let panel = self.debug_panel();
        if let Some(terminal) = self.imp().terminal.borrow().as_ref() {
            terminal.show_page(&panel.widget, "Debug");
        }
    }

    /// Every breakpoint: those kept for files not open, and the marks of
    /// open documents (which have followed their edits).
    pub(crate) fn all_breakpoints(&self) -> crate::debug::session::Breakpoints {
        let mut all = self.imp().breakpoints.borrow().clone();
        if let Some(tabs) = self.imp().tab_view.borrow().as_ref() {
            for (path, editor) in tabs.open_files() {
                let lines = editor.breakpoint_lines();
                if lines.is_empty() {
                    all.remove(&path);
                } else {
                    all.insert(path, lines);
                }
            }
        }
        all
    }

    /// A breakpoint was added or removed in `editor`.
    fn breakpoints_changed(&self, editor: &EditorView) {
        let Some(path) = editor.file_path() else {
            self.notice("Save the document first: a breakpoint needs its file");
            return;
        };
        let lines = editor.breakpoint_lines();
        {
            let mut kept = self.imp().breakpoints.borrow_mut();
            if lines.is_empty() {
                kept.remove(&path);
            } else {
                kept.insert(path.clone(), lines.clone());
            }
        }
        if let Some(session) = self.live_session() {
            glib::MainContext::default().spawn_local(async move {
                let _ = session.set_breakpoints(&path, &lines).await;
            });
        }
    }

    fn clear_breakpoints(&self) {
        let had = self.all_breakpoints();
        self.imp().breakpoints.borrow_mut().clear();
        if let Some(tabs) = self.imp().tab_view.borrow().as_ref() {
            for (_, editor) in tabs.open_files() {
                editor.set_breakpoint_lines(&[]);
            }
        }
        if let Some(session) = self.live_session() {
            glib::MainContext::default().spawn_local(async move {
                for path in had.keys() {
                    let _ = session.set_breakpoints(path, &[]).await;
                }
            });
        }
    }

    /// Breakpoint and paused-here marks for `path`, just opened.
    fn restore_debug_marks(&self, path: &Path) {
        let Some(editor) = self.open_editor_for(path) else { return };
        if let Some(lines) = self.imp().breakpoints.borrow().get(path) {
            editor.set_breakpoint_lines(lines);
        }
    }

    /// The session, if one is going.
    fn live_session(&self) -> Option<std::rc::Rc<crate::debug::session::Session>> {
        use crate::debug::session::Status;
        self.imp().debug_session.borrow().clone().filter(|s| !matches!(s.status(), Status::Ended(_)))
    }

    /// Start debugging (building first if the settings say so), or continue
    /// the paused program.
    fn debug_start(&self) {
        use crate::debug::session::Status;
        if let Some(session) = self.live_session() {
            match session.status() {
                Status::Paused { .. } => self.debug_command("continue"),
                _ => self.notice("The program is running: Pause stops it where it is"),
            }
            return;
        }
        let (root, document, commands) = self.build_context();
        let launch = self.launch_settings(&root, document.as_deref(), &commands.run);
        if launch.program.trim().is_empty() {
            self.show_debug_settings(Some("Which program should be debugged?".into()));
            return;
        }
        if launch.build_first && !commands.build.trim().is_empty() {
            self.imp().debug_after_build.set(true);
            self.notice("Building first; debugging starts if the build succeeds");
            self.build_project();
            return;
        }
        self.launch_debugger(root, launch);
    }

    /// The launch settings for the project at `root`: those saved, or a guess.
    fn launch_settings(&self, root: &Path, document: Option<&Path>, run: &str) -> crate::debug::adapters::Launch {
        use crate::debug::adapters::{guess_program, Launch, LaunchSettings};
        LaunchSettings::load().get(root).unwrap_or_else(|| Launch {
            program: guess_program(root, document, run),
            build_first: true,
            ..Default::default()
        })
    }

    fn build_finished_for_debug(&self) {
        if !self.imp().debug_after_build.replace(false) {
            return;
        }
        let succeeded = self.imp().build_output.borrow().as_ref().is_some_and(|o| o.succeeded());
        if !succeeded {
            self.notice("The build did not succeed, so debugging did not start");
            return;
        }
        let (root, document, commands) = self.build_context();
        let launch = self.launch_settings(&root, document.as_deref(), &commands.run);
        self.launch_debugger(root, launch);
    }

    /// Run `launch`'s program under its debugger.
    pub(crate) fn launch_debugger(&self, root: PathBuf, launch: crate::debug::adapters::Launch) {
        use crate::debug::{adapters, session::Session};
        let program = launch.program_path(&root);
        if !program.exists() {
            self.show_debug_settings(Some(format!(
                "There is no {} to debug (has it been built?). Which program should be debugged?",
                program.display()
            )));
            return;
        }
        let name = program.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let target = crate::config::tools::target_for(&root);
        if target.is_box() {
            let panel = self.debug_panel();
            panel.clear();
            panel.set_session(None);
            panel.set_status(&format!("Starting {} in {}\u{2026}", name, target.label()));
            self.show_debug_panel();
        }
        let dir = root.clone();
        let go = move |window: &MainWindow, target: &Target| {
            let (target, root, launch, program, name) = (target.clone(), root.clone(), launch.clone(), program.clone(), name.clone());
            let window = window.downgrade();
            let start = async move {
                let found = adapters::find(&target, &program).await;
                let Some(this) = window.upgrade() else { return };
                let adapter = match found {
                    Ok(adapter) => adapter,
                    Err(e) if target.is_box() => {
                        this.debug_panel().set_status(&format!("There is no debugger for {} in {}.", name, target.label()));
                        this.offer_terminal(&target, &format!("No Debugger in \u{201c}{}\u{201d}", target.label()), &e);
                        return;
                    }
                    Err(e) => {
                        this.show_message("Start Debugging", &e);
                        return;
                    }
                };
                if let Some(old) = this.imp().debug_session.take() {
                    glib::MainContext::default().spawn_local(async move { old.stop().await });
                }
                let panel = this.debug_panel();
                panel.clear();
                panel.set_session(None);
                let place = if target.is_box() { format!(" in {}", target.label()) } else { String::new() };
                panel.set_status(&format!("Starting {} with {}{}\u{2026}", name, adapter.name(), place));
                this.show_debug_panel();
                let breakpoints = this.all_breakpoints();
                drop(this);
                let reports = window.clone();
                let result = Session::start(&target, adapter, &launch, &root, &breakpoints, move |session, report| {
                    if let Some(window) = reports.upgrade() {
                        window.debug_report(session, report);
                    }
                })
                .await;
                let Some(window) = window.upgrade() else { return };
                match result {
                    Ok(session) => {
                        if !matches!(session.status(), crate::debug::session::Status::Ended(_)) {
                            window.imp().debug_session.replace(Some(session.clone()));
                        }
                        window.debug_panel().set_session(Some(session));
                        window.update_debug_actions();
                    }
                    Err(e) => {
                        window.debug_panel().set_status(&format!("Debugging did not start: {}", e));
                        window.show_message("Start Debugging", &e);
                    }
                }
            };
            glib::MainContext::default().spawn_local(start);
        };
        self.when_ready(&target, Some(&dir), Purpose::Run, Default::default(), go, |window, problem| {
            let why = match problem {
                Problem::Cancelled => "Debugging was stopped before it started.".to_string(),
                problem => format!("Debugging did not start. {}", problem.explain(window.tools_target().label())),
            };
            window.debug_panel().set_status(&why);
        });
    }

    /// What the session says, as it goes.
    fn debug_report(&self, session: &std::rc::Rc<crate::debug::session::Session>, report: crate::debug::session::Report) {
        use crate::debug::session::{Report, Status};
        let panel = self.debug_panel();
        match report {
            Report::Output(_, text) => panel.append_output(text),
            Report::Status(status) => {
                self.clear_execution_marks();
                match status {
                    Status::Starting => {}
                    Status::Running => {
                        panel.show_frames(&[]);
                        panel.set_status("Running\u{2026}");
                    }
                    Status::Paused { reason, text, .. } => {
                        panel.set_session(Some(session.clone()));
                        if self.imp().debug_session.borrow().is_none() {
                            self.imp().debug_session.replace(Some(session.clone()));
                        }
                        let frames = session.frames();
                        panel.show_frames(&frames);
                        let why = match reason.as_str() {
                            "breakpoint" | "function breakpoint" => "at a breakpoint".to_string(),
                            "step" => "after a step".to_string(),
                            "pause" => "".to_string(),
                            "entry" => "at the start".to_string(),
                            "exception" => format!("by an exception{}", text.as_ref().map(|t| format!(": {}", t)).unwrap_or_default()),
                            "signal" => format!("by a signal{}", text.as_ref().map(|t| format!(" ({})", t)).unwrap_or_default()),
                            other => format!("({})", other),
                        };
                        let top = frames.iter().find(|f| f.path.as_ref().is_some_and(|p| p.is_file()));
                        let place = top
                            .map(|f| {
                                let file = f.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                                format!(" in {} ({}:{})", f.name, file, f.line)
                            })
                            .unwrap_or_default();
                        panel.set_status(&format!("Paused {}{}", why, place).replace("Paused  ", "Paused "));
                        if let Some(frame) = top {
                            if let Some(path) = frame.path.clone() {
                                self.show_frame(&path, frame.line);
                            }
                        }
                        self.show_debug_panel();
                    }
                    Status::Ended(code) => {
                        panel.show_frames(&[]);
                        panel.set_status(&match code {
                            Some(code) => format!("The program ended (exit code {}).", code),
                            None => "Debugging ended.".to_string(),
                        });
                        self.imp().debug_session.replace(None);
                    }
                }
                self.update_debug_actions();
            }
        }
    }

    /// Show line `line` of `path` as where the program is.
    fn show_frame(&self, path: &Path, line: u32) {
        self.clear_execution_marks();
        self.open_at_line(path, line);
        if let Some(editor) = self.open_editor_for(path) {
            editor.show_execution_line(Some(line));
        }
    }

    fn clear_execution_marks(&self) {
        if let Some(tabs) = self.imp().tab_view.borrow().as_ref() {
            for (_, editor) in tabs.open_files() {
                editor.show_execution_line(None);
            }
        }
    }

    /// The Debug menu's commands, available as the program's state allows.
    fn update_debug_actions(&self) {
        use crate::debug::session::Status;
        let status = self.live_session().map(|s| s.status());
        let paused = matches!(status, Some(Status::Paused { .. }));
        let running = matches!(status, Some(Status::Running));
        for (name, enabled) in [
            ("debug-pause", running),
            ("debug-step-over", paused),
            ("debug-step-in", paused),
            ("debug-step-out", paused),
            ("debug-stop", status.is_some()),
        ] {
            if let Some(action) = self.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                action.set_enabled(enabled);
            }
        }
    }

    /// Continue, step, pause or stop the program being debugged.
    fn debug_command(&self, command: &'static str) {
        let Some(session) = self.live_session() else { return };
        let window = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let result = match command {
                "continue" => session.continue_().await,
                "next" => session.step_over().await,
                "in" => session.step_in().await,
                "out" => session.step_out().await,
                "pause" => session.pause().await,
                _ => {
                    session.stop().await;
                    Ok(())
                }
            };
            if let (Err(e), Some(window)) = (result, window.upgrade()) {
                window.notice(&format!("The debugger refused: {}", e));
            }
        });
    }

    /// Debug Settings: what to run, with what arguments, where. `why` (when
    /// debugging could not start without them) is shown, and saving then
    /// starts debugging.
    pub(crate) fn show_debug_settings(&self, why: Option<String>) -> gtk4::Window {
        use crate::debug::adapters::LaunchSettings;
        let (root, document, commands) = self.build_context();
        let launch = self.launch_settings(&root, document.as_deref(), &commands.run);
        let dialog = gtk4::Window::builder()
            .title("Debug Settings")
            .modal(true)
            .transient_for(self)
            .default_width(560)
            .resizable(false)
            .build();
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        content.set_margin_all(16);
        let heading = gtk4::Label::new(Some(why.as_deref().unwrap_or("How to run the program under the debugger")));
        heading.set_wrap(true);
        heading.set_xalign(0.0);
        heading.add_css_class("heading");
        content.append(&heading);
        let grid = gtk4::Grid::new();
        grid.set_row_spacing(8);
        grid.set_column_spacing(12);
        let label = |text: &str| {
            let l = gtk4::Label::new(Some(text));
            l.set_xalign(1.0);
            l
        };
        let program = gtk4::Entry::new();
        program.set_text(&launch.program);
        program.set_hexpand(true);
        program.set_placeholder_text(Some("target/debug/app, build/app, script.py, a Go package\u{2019}s folder"));
        let choose = gtk4::Button::with_label("Choose\u{2026}");
        let program_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        program_row.append(&program);
        program_row.append(&choose);
        grid.attach(&label("Program"), 0, 0, 1, 1);
        grid.attach(&program_row, 1, 0, 1, 1);
        let arguments = gtk4::Entry::new();
        arguments.set_text(&launch.arguments);
        grid.attach(&label("Arguments"), 0, 1, 1, 1);
        grid.attach(&arguments, 1, 1, 1, 1);
        let folder = gtk4::Entry::new();
        folder.set_text(&launch.folder);
        folder.set_placeholder_text(Some(&root.display().to_string()));
        grid.attach(&label("Run in"), 0, 2, 1, 1);
        grid.attach(&folder, 1, 2, 1, 1);
        let build_first = gtk4::CheckButton::with_label("Build first (and debug only if the build succeeds)");
        build_first.set_active(launch.build_first);
        grid.attach(&build_first, 1, 3, 1, 1);
        let stop_at_start = gtk4::CheckButton::with_label("Stop at the start of the program");
        stop_at_start.set_active(launch.stop_at_start);
        grid.attach(&stop_at_start, 1, 4, 1, 1);
        content.append(&grid);
        let hint = gtk4::Label::new(Some(&format!(
            "Paths are from {}. Programs built for this computer are debugged with GDB (or LLDB), Python with debugpy, Go with Delve.",
            root.display()
        )));
        hint.set_wrap(true);
        hint.set_width_chars(60);
        hint.set_max_width_chars(60);
        hint.set_xalign(0.0);
        hint.add_css_class("dim-label");
        content.append(&hint);
        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        buttons.set_halign(gtk4::Align::End);
        let cancel = gtk4::Button::with_label("Cancel");
        let save = gtk4::Button::with_label(if why.is_some() { "Save and Debug" } else { "Save" });
        save.add_css_class("suggested-action");
        buttons.append(&cancel);
        buttons.append(&save);
        content.append(&buttons);
        dialog.set_child(Some(&content));
        dialog.set_default_widget(Some(&save));

        let parent = dialog.downgrade();
        let entry = program.clone();
        let start = root.clone();
        choose.connect_clicked(move |_| {
            let Some(parent) = parent.upgrade() else { return };
            let chooser = gtk4::FileDialog::builder().title("Program to Debug").modal(true).build();
            chooser.set_initial_folder(Some(&gio::File::for_path(&start)));
            let entry = entry.clone();
            let base = start.clone();
            chooser.open(Some(&parent), gio::Cancellable::NONE, move |result| {
                if let Some(path) = result.ok().and_then(|f| f.path()) {
                    let shown = path.strip_prefix(&base).map(|p| p.to_path_buf()).unwrap_or(path);
                    entry.set_text(&shown.to_string_lossy());
                }
            });
        });
        let d = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
        let d = dialog.downgrade();
        let window = self.downgrade();
        let start_after = why.is_some();
        save.connect_clicked(move |_| {
            let chosen = crate::debug::adapters::Launch {
                program: program.text().trim().to_string(),
                arguments: arguments.text().to_string(),
                folder: folder.text().trim().to_string(),
                stop_at_start: stop_at_start.is_active(),
                build_first: build_first.is_active(),
            };
            let mut settings = LaunchSettings::load();
            settings.set(&root, chosen.clone());
            if let Err(e) = settings.save() {
                log::warn!("Failed to save debug settings: {}", e);
            }
            if let Some(d) = d.upgrade() {
                d.close();
            }
            if let (true, Some(window)) = (start_after, window.upgrade()) {
                if !chosen.program.is_empty() {
                    window.debug_start();
                }
            }
        });
        dialog.present();
        dialog
    }

    /// The debug panel, for tests.
    #[cfg(test)]
    pub(crate) fn debug_panel_for_test(&self) -> std::rc::Rc<crate::ui::debug_panel::DebugPanel> {
        self.debug_panel()
    }

    #[cfg(test)]
    pub(crate) fn debug_status_for_test(&self) -> Option<crate::debug::session::Status> {
        self.imp().debug_session.borrow().as_ref().map(|s| s.status())
    }

    /// Open Location: a file or folder on a server (sftp://, smb://, ftp://,
    /// dav://...) or anywhere else GIO reaches.
    fn show_open_location(&self) {
        let dialog = gtk4::Window::builder()
            .title("Open Location")
            .modal(true)
            .transient_for(self)
            .default_width(520)
            .resizable(false)
            .build();
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        content.set_margin_all(16);
        let entry = gtk4::Entry::new();
        entry.set_placeholder_text(Some("sftp://user@example.org/srv/www/index.html"));
        entry.set_activates_default(true);
        content.append(&entry);
        let hint = gtk4::Label::new(Some(
            "A file or folder: sftp://, ftp://, smb://, dav:// and other locations, or user@host:path. \
             Documents are edited in a copy here, and saving sends them back.",
        ));
        hint.set_wrap(true);
        hint.set_width_chars(56);
        hint.set_max_width_chars(56);
        hint.set_xalign(0.0);
        hint.add_css_class("dim-label");
        content.append(&hint);
        let recent = crate::editor::remote::recent_locations();
        if !recent.is_empty() {
            let heading = gtk4::Label::new(Some("Recent locations"));
            heading.set_xalign(0.0);
            heading.add_css_class("heading");
            content.append(&heading);
            let list = gtk4::ListBox::new();
            list.add_css_class("boxed-list");
            for uri in &recent {
                let label = gtk4::Label::new(Some(uri));
                label.set_xalign(0.0);
                label.set_margin_start(8);
                label.set_margin_end(8);
                label.set_margin_top(4);
                label.set_margin_bottom(4);
                label.set_ellipsize(pango::EllipsizeMode::Middle);
                list.append(&label);
            }
            let e = entry.clone();
            list.connect_row_selected(move |_, row| {
                if let Some(index) = row.map(|r| r.index() as usize) {
                    if let Some(uri) = recent.get(index) {
                        e.set_text(uri);
                        e.set_position(-1);
                    }
                }
            });
            let scrolled = gtk4::ScrolledWindow::new();
            scrolled.set_child(Some(&list));
            scrolled.set_max_content_height(200);
            scrolled.set_propagate_natural_height(true);
            content.append(&scrolled);
        }
        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        buttons.set_halign(gtk4::Align::End);
        let cancel = gtk4::Button::with_label("Cancel");
        let open = gtk4::Button::with_label("Open");
        open.add_css_class("suggested-action");
        buttons.append(&cancel);
        buttons.append(&open);
        content.append(&buttons);
        dialog.set_child(Some(&content));
        dialog.set_default_widget(Some(&open));
        let d = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
        let window = self.downgrade();
        let d = dialog.downgrade();
        open.connect_clicked(move |_| {
            let typed = entry.text().to_string();
            if typed.trim().is_empty() {
                return;
            }
            if let Some(d) = d.upgrade() {
                d.close();
            }
            if let Some(window) = window.upgrade() {
                window.open_location(&crate::editor::remote::location(&typed));
            }
        });
        dialog.present();
    }

    /// Open the file or folder at `uri`: connecting to its server first
    /// (asking for a password if it needs one), copying a document to edit
    /// it, and showing a folder in the sidebar (where GVfs offers it as a
    /// folder here) or in a file chooser to pick documents from.
    pub fn open_location(&self, uri: &str) {
        use crate::editor::remote;
        let file = gio::File::for_uri(uri);
        if !remote::is_remote_uri(uri) {
            if let Some(path) = file.path() {
                self.open_file(&path);
            }
            return;
        }
        // Open already: go to it (fetching it again would put the server's
        // copy over the changes being made).
        if let Some(copy) = remote::cache_path(uri).filter(|c| remote::lookup(c).is_some()) {
            if self.open_editor_for(&copy).is_some() {
                self.focus_file(&copy);
                return;
            }
        }
        let window = self.downgrade();
        let uri = uri.to_string();
        let operation = gtk4::MountOperation::new(Some(self));
        self.notice(&format!("Connecting to {}\u{2026}", remote::describe(&uri)));
        glib::MainContext::default().spawn_local(async move {
            let result = async {
                remote::mount(&file, Some(operation.upcast_ref())).await?;
                if remote::is_folder(&file).await? {
                    return Ok(None);
                }
                remote::fetch(&file).await.map(Some)
            }
            .await;
            let Some(window) = window.upgrade() else { return };
            match result {
                Ok(Some(fetched)) => {
                    remote::remember_location(&file.parent().map(|p| p.uri().to_string()).unwrap_or_else(|| uri.clone()));
                    window.open_fetched(&fetched, &uri);
                }
                Ok(None) => {
                    remote::remember_location(&uri);
                    // Connected now: the address without its password
                    // reaches the same server, and is what the dialog shows.
                    window.open_remote_folder(&gio::File::for_uri(&remote::without_password(&uri)));
                }
                Err(e) => {
                    window.recover_pending_draft(&uri);
                    let message = format!("{} could not be opened. {}", uri, remote::explain(&uri, &e));
                    window.show_message("Open Location", &remote::shown(&message, &uri));
                }
            }
        });
    }

    /// `uri` could not be fetched: unsaved changes to it from the last run
    /// go into a new document, so they are not lost (its draft stays until
    /// that is saved or closed).
    pub(crate) fn recover_pending_draft(&self, uri: &str) {
        let Some(copy) = crate::editor::remote::cache_path(uri) else { return };
        let Some(draft) = self.imp().pending_drafts.borrow_mut().remove(&copy) else { return };
        let Some(tab_view) = self.imp().tab_view.borrow().clone() else { return };
        tab_view.add_new_file();
        if let Some(editor) = tab_view.current_editor() {
            editor.restore_draft(&crate::editor::drafts::Draft { path: None, base: None, ..draft });
            self.focus_editor_tab(&editor);
            editor.show_message_banner(&format!(
                "{} couldn't be reached, so your unsaved changes to it from last time are here, in a new document.",
                crate::editor::remote::describe(uri)
            ));
        }
    }

    /// Open the copy at `copy` of the document at `uri`.
    /// Open what was fetched for `uri`; a copy kept from before, holding
    /// changes the server never got, says so and offers to send them.
    pub(crate) fn open_fetched(&self, fetched: &crate::editor::remote::Fetched, uri: &str) {
        self.open_copy(fetched.path(), uri);
        if let crate::editor::remote::Fetched::Unsent(copy) = fetched {
            if let Some(editor) = self.open_editor_for(copy) {
                crate::editor::remote::offer_unsent(&editor);
            }
        }
        // Unsaved changes to it from the last run, waiting for it to arrive.
        let pending = self.imp().pending_drafts.borrow_mut().remove(fetched.path());
        if let (Some(draft), Some(editor)) = (pending, self.open_editor_for(fetched.path())) {
            editor.restore_draft(&draft);
            self.focus_editor_tab(&editor);
            self.notice(&format!("Restored your unsaved changes to {}", crate::editor::remote::describe(uri)));
        }
    }

    pub(crate) fn open_copy(&self, copy: &Path, uri: &str) {
        let Some(tab_view) = self.imp().tab_view.borrow().clone() else { return };
        tab_view.open_file(copy);
        self.update_status_bar();
        if let Some(editor) = self.open_editor_for(copy) {
            tab_view.set_tooltip(&editor, &crate::editor::remote::without_password(uri));
        }
        self.add_to_recent_files(copy);
        self.notice(&format!(
            "Opened {}: saving sends it back to the server",
            crate::editor::remote::describe(uri)
        ));
    }

    /// A folder on a server: in the sidebar when GVfs shows it as a folder
    /// here, and in a file chooser to pick documents from.
    fn open_remote_folder(&self, folder: &gio::File) {
        if let Some(local) = folder.path().filter(|p| p.is_dir()) {
            self.set_sidebar_path(&local);
        }
        let dialog = gtk4::FileDialog::builder().title("Open File").modal(true).build();
        dialog.set_initial_folder(Some(folder));
        let window = self.downgrade();
        dialog.open_multiple(Some(self), gio::Cancellable::NONE, move |result| {
            let (Some(window), Ok(files)) = (window.upgrade(), result) else { return };
            for i in 0..files.n_items() {
                if let Some(file) = files.item(i).and_downcast::<gio::File>() {
                    window.open_location(&file.uri());
                }
            }
        });
    }

    /// The project open, if any.
    pub fn project(&self) -> Option<Project> {
        self.imp().project.borrow().clone()
    }

    /// The files open, for tests.
    #[cfg(test)]
    pub(crate) fn open_paths(&self) -> Vec<PathBuf> {
        self.imp().tab_view.borrow().as_ref().map(|t| t.open_files().into_iter().map(|(p, _)| p).collect()).unwrap_or_default()
    }

    /// The titles of the tabs, untitled documents too, for tests.
    #[cfg(test)]
    pub(crate) fn tab_titles(&self) -> Vec<String> {
        let tab_view = self.imp().tab_view.borrow().clone();
        tab_view.map(|t| t.editors().iter().map(|e| t.title_of(e)).collect()).unwrap_or_default()
    }

    /// The folder in the sidebar, for tests.
    #[cfg(test)]
    pub(crate) fn sidebar_folder(&self) -> Option<PathBuf> {
        self.imp().sidebar.borrow().as_ref().and_then(|s| s.current_directory())
    }

    /// The documents, in tab order, for tests.
    #[cfg(test)]
    pub(crate) fn editors_for_test(&self) -> Vec<EditorView> {
        self.imp().tab_view.borrow().as_ref().map(|t| t.editors()).unwrap_or_default()
    }

    /// Bring `path`'s tab forward, for tests.
    #[cfg(test)]
    pub(crate) fn focus_file_for_test(&self, path: &Path) {
        self.focus_file(path);
    }

    /// Close as after "Don't Save" for every unsaved document, for tests.
    #[cfg(test)]
    pub(crate) fn close_without_asking(&self) {
        self.imp().close_confirmed.set(true);
        self.close();
    }

    /// The Open Recent menu's files, for tests.
    #[cfg(test)]
    pub(crate) fn recent_file_labels(&self) -> Vec<String> {
        let Some(menu) = self.imp().recent_files_menu.borrow().clone() else { return Vec::new() };
        (0..menu.n_items())
            .filter_map(|i| menu.item_attribute_value(i, "label", None).and_then(|v| v.get::<String>()))
            .collect()
    }

    /// Save the document in front as `path`, as Save As does, for tests.
    #[cfg(test)]
    pub(crate) fn save_current_as(&self, path: &Path) {
        let tabs = self.imp().tab_view.borrow().clone().unwrap();
        tabs.save_editor(&self.current_editor().unwrap(), path).unwrap();
    }

    /// The Open Recent Project menu's labels, for tests.
    #[cfg(test)]
    pub(crate) fn recent_project_labels(&self) -> Vec<String> {
        let Some(menu) = self.imp().recent_projects_menu.borrow().clone() else { return Vec::new() };
        (0..menu.n_items())
            .filter_map(|i| menu.item_attribute_value(i, "label", None).and_then(|v| v.get::<String>()))
            .collect()
    }

    /// The open project, if `document` is in it (or there is no document).
    pub(super) fn project_for(&self, document: Option<&Path>) -> Option<Project> {
        self.project().filter(|p| document.is_none_or(|d| p.contains(d)))
    }

    /// The window's title and the Project menu, for the project open.
    fn update_project_state(&self) {
        let project = self.project();
        for name in ["project-settings", "close-project"] {
            if let Some(action) = self.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                action.set_enabled(project.is_some());
            }
        }
        let title = match &project {
            Some(project) => format!("{} \u{2014} indiEdit", project.name),
            None => "indiEdit".to_string(),
        };
        self.set_title(Some(&title));
        self.update_tools_button();
    }

    fn populate_recent_projects_menu(&self) {
        let Some(menu) = self.imp().recent_projects_menu.borrow().clone() else { return };
        menu.remove_all();
        let home = dirs::home_dir();
        for file in RecentProjects::load().projects.iter().filter(|f| f.is_file()) {
            let name = Project::load(file)
                .map(|p| p.name)
                .unwrap_or_else(|_| file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
            let folder = file.parent().unwrap_or(file);
            let shown = match home.as_ref().and_then(|h| folder.strip_prefix(h).ok()) {
                Some(inside) => format!("~/{}", inside.display()),
                None => folder.display().to_string(),
            };
            let item = gio::MenuItem::new(Some(&format!("{} \u{2014} {}", name, shown)), None);
            item.set_action_and_target_value(
                Some("win.open-recent-project"),
                Some(&file.to_string_lossy().to_string().to_variant()),
            );
            menu.append_item(&item);
        }
        if menu.n_items() == 0 {
            // An action that does not exist: shown greyed out.
            menu.append(Some("No Recent Projects"), Some("win.no-recent-projects"));
        }
    }

    /// Make `project` the open one, keeping the documents open now: a new
    /// project, one just opened, or the same one with new settings.
    fn adopt_project(&self, project: Project) {
        if let Some(old) = self.imp().project.borrow().as_ref() {
            project::unregister(&old.root());
        }
        project::register(&project);
        let mut recent = RecentProjects::load();
        recent.add(&project.file);
        if let Err(e) = recent.save() {
            log::warn!("Failed to save recent projects: {}", e);
        }
        let root = project.root();
        let showing = self.imp().sidebar.borrow().as_ref().and_then(|s| s.current_directory());
        if showing.as_deref() != Some(root.as_path()) {
            self.set_sidebar_path(&root);
        }
        self.imp().project.replace(Some(project));
        self.update_project_state();
        self.populate_recent_projects_menu();
    }

    /// New Project: a project for the folder in the sidebar (or the
    /// document's), keeping the documents open now.
    pub(crate) fn show_new_project(&self) -> std::rc::Rc<crate::ui::project_dialog::ProjectDialog> {
        let folder = project::normalize(&self.search_root());
        let name = folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Project".into());
        let suggested = build::default_commands(&folder, self.current_file_path().as_deref());
        let window = self.downgrade();
        let dialog = crate::ui::project_dialog::show(self, Project::create(&folder, &name), true, suggested, move |project| {
            let Some(window) = window.upgrade() else { return };
            // What was open belongs to the project now; the old project (if
            // one was open) keeps what it had.
            if window.project().is_some() {
                window.save_session();
            }
            let name = project.name.clone();
            window.adopt_project(project);
            window.save_session();
            window.notice(&format!("Created the project \u{201c}{}\u{201d}", name));
        });
        dialog.window.present();
        dialog
    }

    pub(crate) fn show_project_settings(&self) -> Option<std::rc::Rc<crate::ui::project_dialog::ProjectDialog>> {
        let project = self.project()?;
        let suggested = build::default_commands(&project.root(), self.current_file_path().as_deref());
        let window = self.downgrade();
        let dialog = crate::ui::project_dialog::show(self, project, false, suggested, move |project| {
            if let Some(window) = window.upgrade() {
                window.adopt_project(project);
            }
        });
        dialog.window.present();
        Some(dialog)
    }

    fn show_open_project(&self) {
        let filter = gtk4::FileFilter::new();
        filter.set_name(Some("indiEdit projects"));
        filter.add_suffix(project::EXTENSION);
        let filters = gio::ListStore::new::<gtk4::FileFilter>();
        filters.append(&filter);
        let dialog = gtk4::FileDialog::builder()
            .title("Open Project")
            .modal(true)
            .filters(&filters)
            .default_filter(&filter)
            .build();
        if let Some(dir) = self.start_folder() {
            dialog.set_initial_folder(Some(&gio::File::for_path(&dir)));
        }
        let window = self.downgrade();
        dialog.open(Some(self), gio::Cancellable::NONE, move |result| {
            if let (Some(window), Ok(file)) = (window.upgrade(), result) {
                if let Some(path) = file.path() {
                    window.open_project_file(&path);
                }
            }
        });
    }

    /// Open the project in `file`.
    pub fn open_project_file(&self, file: &Path) {
        if self.project().is_some_and(|p| same_file(&p.file, file)) {
            self.notice("That project is open already");
            return;
        }
        match Project::load(file) {
            Ok(project) if project.needs_approval() => self.ask_about_project(project),
            Ok(project) => self.switch_to(Some(project)),
            Err(e) => {
                if !file.exists() {
                    let mut recent = RecentProjects::load();
                    recent.remove(file);
                    let _ = recent.save();
                    self.populate_recent_projects_menu();
                }
                self.show_message("Open Project", &format!("{} could not be opened: {}", file.display(), e));
            }
        }
    }

    /// Ask before using a project file indiEdit didn't write: it names
    /// commands Build and Run would run, or a folder other than its own,
    /// and could have come from anywhere.
    fn ask_about_project(&self, project: Project) {
        let mut detail = format!("It covers the folder {}.", project.root().display());
        if !project.build.trim().is_empty() {
            detail.push_str(&format!("\n\nBuild runs:\n{}", project.build.trim()));
        }
        if !project.run.trim().is_empty() {
            detail.push_str(&format!("\n\nRun runs:\n{}", project.run.trim()));
        }
        detail.push_str("\n\nUse its commands only if you trust where the file came from.");
        let title = format!("Use the Commands in \u{201c}{}\u{201d}?", project_display_name(&project));
        let window = self.downgrade();
        let answer = move |choice: usize| {
            let Some(window) = window.upgrade() else { return };
            match choice {
                // Use its commands.
                2 => {
                    project.approve();
                    window.switch_to(Some(project.clone()));
                }
                // Open it, with the user's own commands for Build and Run.
                1 => {
                    window.switch_to(Some(project.clone()));
                    window.notice("Opened the project without its commands: Build and Run use your own");
                }
                _ => {}
            }
        };
        #[cfg(test)]
        if let Some(choice) = PROJECT_ANSWER.with(|a| a.take()) {
            answer(choice);
            return;
        }
        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(title)
            .detail(detail)
            .buttons(["Cancel", "Open Without Its Commands", "Use Its Commands"])
            .cancel_button(0)
            .default_button(1)
            .build();
        dialog.choose(Some(self), gio::Cancellable::NONE, move |result| {
            if let Ok(choice) = result {
                answer(choice as usize);
            }
        });
    }

    /// How the next project question is answered, for tests.
    #[cfg(test)]
    pub(crate) fn answer_project_question_for_test(choice: usize) {
        PROJECT_ANSWER.with(|a| a.set(Some(choice)));
    }

    pub(crate) fn close_project(&self) {
        if self.project().is_some() {
            self.switch_to(None);
        }
    }

    /// Put away the documents open now (asking about unsaved changes
    /// first), and open `project`'s, or with none, those last open outside
    /// projects.
    fn switch_to(&self, project: Option<Project>) {
        let Some(tab_view) = self.imp().tab_view.borrow().clone() else { return };
        let window = self.downgrade();
        let unsaved = tab_view.unsaved_editors();
        let tabs = tab_view.clone();
        tab_view.confirm_close(unsaved, move |go_on| {
            let Some(window) = window.upgrade() else { return };
            if !go_on {
                return;
            }
            window.save_session();
            for editor in tabs.editors() {
                tabs.close_editor(&editor, true);
            }
            match project {
                Some(project) => {
                    let session = Session::load_from(&project.session_file());
                    let name = project.name.clone();
                    window.adopt_project(project);
                    window.open_session(&session);
                    window.notice(&format!("Opened the project \u{201c}{}\u{201d}", name));
                }
                None => {
                    if let Some(old) = window.imp().project.take() {
                        project::unregister(&old.root());
                    }
                    window.update_project_state();
                    let session = Session::load();
                    if let Some(folder) = session.current_directory.as_ref().filter(|d| d.is_dir()) {
                        window.set_sidebar_path(folder);
                    }
                    window.open_session(&session);
                    // Not to be reopened next time.
                    window.save_session();
                }
            }
        });
    }

    /// Go to File: open a file in the project (or the sidebar's folder) by
    /// typing part of its name.
    fn show_go_to_file(&self) {
        let root = self.project().map(|p| p.root()).unwrap_or_else(|| project::normalize(&self.search_root()));
        // Recent files first, the current one last (it is open already).
        let current = self.current_file_path();
        let mut first: Vec<PathBuf> =
            RecentFiles::load().get_files().iter().filter(|f| Some(*f) != current.as_ref()).cloned().collect();
        first.extend(current);
        let window = self.downgrade();
        let finder = crate::ui::go_to_file::GoToFile::new(self, &root, &first, move |path| {
            if let Some(window) = window.upgrade() {
                window.open_file(&path);
            }
        });
        finder.present();
    }

    /// Have editing commands noted in a macro being recorded.
    fn record_commands_in_macros(&self) {
        use crate::editor::macros::{self, Step};
        for name in self.list_actions() {
            if !macros::records_action(&name) {
                continue;
            }
            let Some(action) = self.lookup_action(&name).and_downcast::<gio::SimpleAction>() else { continue };
            let name = name.to_string();
            action.connect_activate(move |_, parameter| {
                macros::record(Step::Action { action: name.clone(), parameter: parameter.map(|p| p.print(true).to_string()) });
            });
        }
    }

    /// Start or stop recording a macro.
    pub(crate) fn set_macro_recording(&self, recording: bool) {
        use crate::editor::macros;
        if recording == macros::is_recording() {
            return;
        }
        if recording {
            macros::start_recording();
        } else {
            let steps = macros::stop_recording();
            if steps.is_empty() {
                self.notice("Nothing was recorded");
            } else {
                self.notice(&format!(
                    "Recorded a macro of {} {}: {} plays it",
                    steps.len(),
                    if steps.len() == 1 { "step" } else { "steps" },
                    crate::app::with_shortcut("Play Macro", "win.play-macro")
                ));
            }
        }
        if let Some(bar) = self.imp().status_bar.borrow().as_ref() {
            bar.set_recording(recording);
        }
        if let Some(action) = self.lookup_action("record-macro").and_downcast::<gio::SimpleAction>() {
            action.set_state(&recording.to_variant());
        }
        if let Some(editor) = self.current_editor() {
            editor.focus_text();
        }
    }

    /// Play `steps` in the current document, `repeat` times over, as one
    /// change. Pasting is waited for, so this finishes in the background.
    pub(crate) fn play_macro(&self, steps: Vec<crate::editor::macros::Step>, repeat: crate::editor::macros::Repeat) {
        use crate::editor::macros;
        if macros::is_recording() {
            self.notice("Stop recording before playing a macro");
            return;
        }
        if macros::is_playing() {
            return;
        }
        if steps.is_empty() {
            self.notice(&format!(
                "No macro to play: record one with {}",
                crate::app::with_shortcut("Edit \u{25b8} Macros \u{25b8} Record Macro", "win.record-macro")
            ));
            return;
        }
        let Some(editor) = self.current_editor() else { return };
        let window = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let run = |name: &str, parameter: Option<&glib::Variant>| -> bool {
                let Some(window) = window.upgrade() else { return false };
                if window.lookup_action(name).is_none() {
                    return false;
                }
                gio::prelude::ActionGroupExt::activate_action(&window, name, parameter);
                true
            };
            let result = macros::play_repeatedly(&editor, &steps, repeat, &run).await;
            let Some(window) = window.upgrade() else { return };
            match result {
                Ok(times) if repeat != macros::Repeat::Times(1) => {
                    window.notice(&format!("Played the macro {} {}", times, if times == 1 { "time" } else { "times" }))
                }
                Ok(_) => {}
                Err(e) => window.show_message("Play Macro", &format!("The macro stopped: {}", e)),
            }
        });
    }

    fn show_play_repeatedly(&self) {
        use crate::editor::macros::{self, Repeat};
        let dialog = gtk4::Window::builder()
            .title("Play Macro Repeatedly")
            .modal(true)
            .transient_for(self)
            .resizable(false)
            .build();
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        content.set_margin_all(16);
        let times_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let times = gtk4::CheckButton::with_label("Play it");
        times.set_active(true);
        let count = gtk4::SpinButton::with_range(1.0, 100_000.0, 1.0);
        count.set_value(10.0);
        times_row.append(&times);
        times_row.append(&count);
        times_row.append(&gtk4::Label::new(Some("times")));
        content.append(&times_row);
        let to_end = gtk4::CheckButton::with_label("Play it until the end of the document");
        to_end.set_group(Some(&times));
        content.append(&to_end);
        let saved = macros::library();
        let choice = gtk4::DropDown::from_strings(
            &std::iter::once("The macro recorded last")
                .chain(saved.macros.iter().map(|m| m.name.as_str()))
                .collect::<Vec<_>>(),
        );
        let which = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        which.append(&gtk4::Label::new(Some("Macro:")));
        choice.set_hexpand(true);
        which.append(&choice);
        content.append(&which);
        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        buttons.set_halign(gtk4::Align::End);
        let cancel = gtk4::Button::with_label("Cancel");
        let play = gtk4::Button::with_label("Play");
        play.add_css_class("suggested-action");
        buttons.append(&cancel);
        buttons.append(&play);
        content.append(&buttons);
        dialog.set_child(Some(&content));
        dialog.set_default_widget(Some(&play));
        let d = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
        let window = self.downgrade();
        let d = dialog.downgrade();
        play.connect_clicked(move |_| {
            let Some(window) = window.upgrade() else { return };
            let steps = match choice.selected() {
                0 => macros::last(),
                n => saved.macros.get(n as usize - 1).map(|m| m.steps.clone()).unwrap_or_default(),
            };
            let repeat = if to_end.is_active() { Repeat::ToEnd } else { Repeat::Times(count.value() as u32) };
            if let Some(d) = d.upgrade() {
                d.close();
            }
            window.play_macro(steps, repeat);
        });
        dialog.present();
    }

    /// Save the macro recorded last under a name.
    fn show_save_macro(&self) {
        use crate::editor::macros;
        let steps = macros::last();
        if steps.is_empty() {
            self.notice(&format!(
                "No macro to save: record one with {}",
                crate::app::with_shortcut("Edit \u{25b8} Macros \u{25b8} Record Macro", "win.record-macro")
            ));
            return;
        }
        let dialog = gtk4::Window::builder()
            .title("Save Macro")
            .modal(true)
            .transient_for(self)
            .default_width(380)
            .resizable(false)
            .build();
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        content.set_margin_all(16);
        let name = gtk4::Entry::new();
        name.set_placeholder_text(Some("Name"));
        name.set_activates_default(true);
        content.append(&name);
        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        buttons.set_halign(gtk4::Align::End);
        let cancel = gtk4::Button::with_label("Cancel");
        let save = gtk4::Button::with_label("Save");
        save.add_css_class("suggested-action");
        buttons.append(&cancel);
        buttons.append(&save);
        content.append(&buttons);
        dialog.set_child(Some(&content));
        dialog.set_default_widget(Some(&save));
        let d = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
        let window = self.downgrade();
        let d = dialog.downgrade();
        save.connect_clicked(move |_| {
            let title = name.text().trim().to_string();
            if title.is_empty() {
                name.add_css_class("error");
                return;
            }
            let Some(window) = window.upgrade() else { return };
            if let Some(d) = d.upgrade() {
                d.close();
            }
            window.save_macro(&title, steps.clone());
        });
        dialog.present();
    }

    pub(crate) fn save_macro(&self, name: &str, steps: Vec<crate::editor::macros::Step>) {
        use crate::editor::macros;
        let path = macros::library_path();
        let mut library = match macros::Library::load(&path) {
            Ok(library) => library,
            Err(e) => {
                self.show_message("Save Macro", &format!("The macros file cannot be read, so the macro was not saved: {}", e));
                return;
            }
        };
        library.put(name, steps);
        match library.save(&path) {
            Ok(()) => {
                self.populate_saved_macros_menu();
                self.notice(&format!("Saved the macro \u{201c}{}\u{201d}: Edit \u{25b8} Macros \u{25b8} Saved Macros plays it", name));
            }
            Err(e) => self.show_message("Save Macro", &format!("The macro was not saved: {}", e)),
        }
    }

    /// Open the macros file (written first if there is none).
    fn edit_macros(&self) {
        use crate::editor::macros;
        let path = macros::library_path();
        if !path.exists() {
            if let Err(e) = macros::Library::default().save(&path) {
                self.show_message("Edit Macros", &format!("The macros file could not be written: {}", e));
                return;
            }
        }
        self.open_file(&path);
    }

    pub(crate) fn populate_saved_macros_menu(&self) {
        let Some(menu) = self.imp().saved_macros_menu.borrow().clone() else { return };
        menu.remove_all();
        for saved in crate::editor::macros::library().macros {
            let item = gio::MenuItem::new(Some(&saved.name), None);
            item.set_action_and_target_value(Some("win.play-saved-macro"), Some(&saved.name.to_variant()));
            menu.append_item(&item);
        }
        if menu.n_items() == 0 {
            // An action that does not exist: shown greyed out.
            menu.append(Some("No Saved Macros"), Some("win.no-saved-macros"));
        }
    }

    /// List the saved macros again whenever their file changes.
    fn watch_macros_file(&self) {
        let file = gio::File::for_path(crate::editor::macros::library_path());
        let Ok(monitor) = file.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) else { return };
        let window = self.downgrade();
        monitor.connect_changed(move |_, _, _, _| {
            if let Some(window) = window.upgrade() {
                window.populate_saved_macros_menu();
            }
        });
        self.imp().macros_monitor.replace(Some(monitor));
    }

    /// Which of the header bar, menu bar, sidebar, terminal, status bar and
    /// preview show, for tests.
    #[cfg(test)]
    pub(crate) fn panels_for_test(&self) -> [bool; 6] {
        let imp = self.imp();
        let shows = |w: Option<gtk4::Widget>| w.is_some_and(|w| w.is_visible());
        [
            shows(imp.header_bar.borrow().clone().map(|w| w.upcast())),
            shows(imp.menu_bar.borrow().clone().map(|w| w.upcast())),
            shows(imp.sidebar.borrow().clone().map(|w| w.upcast())),
            shows(imp.terminal.borrow().clone().map(|w| w.upcast())),
            shows(imp.status_bar.borrow().clone().map(|w| w.upcast())),
            imp.preview_shown.get(),
        ]
    }

    #[cfg(test)]
    pub(crate) fn status_bar_for_test(&self) -> StatusBar {
        self.imp().status_bar.borrow().clone().unwrap()
    }

    /// The saved macros as the menu lists them, for tests.
    #[cfg(test)]
    pub(crate) fn saved_macro_labels(&self) -> Vec<String> {
        let Some(menu) = self.imp().saved_macros_menu.borrow().clone() else { return Vec::new() };
        (0..menu.n_items())
            .filter_map(|i| menu.item_attribute_value(i, "label", None).and_then(|v| v.get::<String>()))
            .collect()
    }

    /// Insert Snippet: choose one of the current language's snippets.
    fn show_insert_snippet(&self) {
        let Some(editor) = self.current_editor() else { return };
        let picker = crate::ui::snippet_picker::SnippetPicker::new(self, &editor);
        picker.present();
    }

    /// Make a snippet of the selected text (or the whole document).
    fn show_new_snippet(&self) {
        let Some(editor) = self.current_editor() else { return };
        let Some(buffer) = editor.text_buffer() else { return };
        let (start, end) = buffer.selection_bounds().unwrap_or_else(|| buffer.bounds());
        let text = buffer.text(&start, &end, false).to_string();
        if text.trim().is_empty() {
            self.notice("Select the text to make a snippet of first");
            return;
        }
        let language = editor.language_id().map(|id| (id, editor.language_name()));
        let window = self.downgrade();
        let dialog = crate::ui::snippet_picker::new_snippet_dialog(self, &text, language, move |result| {
            let Some(window) = window.upgrade() else { return };
            match result {
                Ok(snippet) if snippet.trigger.is_empty() => {
                    window.notice(&format!("Added the snippet \u{201c}{}\u{201d}", snippet.name))
                }
                Ok(snippet) => window.notice(&format!(
                    "Added the snippet \u{201c}{}\u{201d}: type {} then Tab to insert it",
                    snippet.name, snippet.trigger
                )),
                Err(e) => window.show_message("New Snippet", &format!("The snippet was not saved: {}", e)),
            }
        });
        dialog.present();
    }

    /// Open the snippets file, writing it from the built-in snippets the
    /// first time. Saving it puts the changes to use.
    fn edit_snippets(&self) {
        match crate::editor::snippet_view::ensure_file() {
            Ok(path) => self.open_file(&path),
            Err(e) => self.show_message("Edit Snippets", &format!("The snippets file could not be written: {}", e)),
        }
    }

    /// Go to Symbol: the current document's outline, from its language
    /// server if one follows it.
    fn show_symbols_dialog(&self) {
        let Some(editor) = self.current_editor() else { return };
        let window = self.downgrade();
        let target = editor.downgrade();
        let outline = crate::ui::outline::Outline::new(self, &editor, move |line, column| {
            let (Some(window), Some(editor)) = (window.upgrade(), target.upgrade()) else { return };
            match editor.file_path() {
                // Remembered, so Go Back returns.
                Some(path) => window.jump_to(&path, line + 1, column + 1),
                None => {
                    editor.goto_position(line as i32 + 1, Some(column + 1));
                    editor.focus_text();
                }
            }
        });
        outline.present();
    }

    fn show_diff_dialog(&self) {
        let editor = match self.current_editor() {
            Some(e) => e,
            None => {
                self.show_message("Find Differences", "Open a document to compare first.");
                return;
            }
        };

        let dialog = gtk4::FileDialog::builder()
            .title("Choose a file to compare against")
            .modal(true)
            .build();

        if let Some(dir) = self.start_folder() {
            dialog.set_initial_folder(Some(&gio::File::for_path(&dir)));
        }

        let window = self.clone();
        dialog.open(Some(self), gio::Cancellable::NONE, move |result| {
            match result {
                Ok(file) => {
                    if let Some(path) = file.path() {
                        window.run_diff(&editor, &path);
                    }
                }
                Err(e) => log::debug!("Compare dialog dismissed: {}", e),
            }
        });
    }

    fn run_diff(&self, editor: &EditorView, other: &Path) {
        let other_text = match std::fs::read_to_string(other) {
            Ok(t) => t,
            Err(e) => {
                self.show_message("Find Differences", &format!("Could not read file: {}", e));
                return;
            }
        };

        let a_label = {
            let tv = self.imp().tab_view.borrow();
            tv.as_ref()
                .and_then(|t| t.current_file_path())
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
                .unwrap_or_else(|| "current document".to_string())
        };
        let b_label = other
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "selected file".to_string());

        let diff = crate::editor::diff::unified_diff(&editor.text(), &other_text, &a_label, &b_label, 3);
        if diff.is_empty() {
            self.show_message("Find Differences", "The documents are identical.");
            return;
        }

        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.add_new_file();
            if let Some(new_editor) = tab_view.current_editor() {
                new_editor.set_text(&diff);
                new_editor.set_language("diff");
            }
        }
    }

    fn show_entities_dialog(&self) {
        use crate::editor::markup::common_entities;
        use std::rc::Rc;

        let dialog = gtk4::Window::builder()
            .title("HTML Entities")
            .modal(true)
            .transient_for(self)
            .default_width(380)
            .default_height(460)
            .build();
        let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        vbox.set_margin_all(12);
        dialog.set_child(Some(&vbox));

        let search = gtk4::SearchEntry::new();
        vbox.append(&search);

        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_vexpand(true);
        scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        let listbox = gtk4::ListBox::new();
        scrolled.set_child(Some(&listbox));
        vbox.append(&scrolled);

        let entities: Rc<Vec<(&'static str, &'static str)>> = Rc::new(common_entities().to_vec());
        let visible: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

        let populate = {
            let listbox = listbox.clone();
            let entities = entities.clone();
            let visible = visible.clone();
            move |filter: &str| {
                listbox.remove_all();
                let needle = filter.to_lowercase();
                let mut vis = Vec::new();
                for (desc, ent) in entities.iter() {
                    if needle.is_empty()
                        || desc.to_lowercase().contains(&needle)
                        || ent.to_lowercase().contains(&needle)
                    {
                        let label = gtk4::Label::new(Some(&format!("{}    {}", ent, desc)));
                        label.set_halign(gtk4::Align::Start);
                        label.set_margin_top(3);
                        label.set_margin_bottom(3);
                        label.set_margin_start(6);
                        listbox.append(&label);
                        vis.push(ent.to_string());
                    }
                }
                *visible.borrow_mut() = vis;
            }
        };
        populate("");

        let insert = {
            let window = self.clone();
            let visible = visible.clone();
            let dialog_weak = dialog.downgrade();
            move |index: i32| {
                if index < 0 {
                    return;
                }
                let ent = visible.borrow().get(index as usize).cloned();
                if let Some(ent) = ent {
                    if let Some(e) = window.current_editor() {
                        e.insert_text(&ent);
                    }
                    if let Some(d) = dialog_weak.upgrade() {
                        d.close();
                    }
                }
            }
        };

        {
            let populate = populate.clone();
            search.connect_search_changed(move |entry| populate(entry.text().as_str()));
        }
        {
            let insert = insert.clone();
            listbox.connect_row_activated(move |_, row| insert(row.index()));
        }
        {
            let insert = insert.clone();
            search.connect_activate(move |_| insert(0));
        }

        dialog.present();
        search.grab_focus();
    }

    /// List the languages to highlight the current document as, under its
    /// language in the status bar.
    pub(crate) fn show_language_picker(&self) {
        use crate::ui::language_picker::LanguagePicker;
        let Some(editor) = self.current_editor() else { return };
        let Some(anchor) = self.imp().status_bar.borrow().as_ref().and_then(|b| b.language_label()) else { return };
        let default = Settings::load().new_document_language;
        let window = self.downgrade();
        let picked = editor.downgrade();
        let picker = LanguagePicker::new(
            editor.language_id().as_deref(),
            Some(default.as_str()).filter(|d| !d.is_empty()),
            move |id| {
                if let (Some(window), Some(editor)) = (window.upgrade(), picked.upgrade()) {
                    window.set_document_language(&editor, id.as_deref());
                }
            },
            |id| {
                let mut settings = Settings::load();
                settings.new_document_language = id.unwrap_or_default();
                let _ = settings.save();
            },
        );
        let window = self.downgrade();
        crate::utils::remove_once_closed(&picker.popover);
        picker.popover.connect_closed(move |_| {
            // The window's settings follow any new default.
            if let Some(window) = window.upgrade() {
                if let Some(tab_view) = window.imp().tab_view.borrow().as_ref() {
                    tab_view.update_settings(&Settings::load());
                }
            }
        });
        picker.popover.set_parent(&anchor);
        picker.popover.popup();
        self.imp().language_picker.replace(Some(picker));
    }

    /// Highlight `editor` as the language `id` (plain text for `None`), as the
    /// user chose, with the language server for it.
    pub(crate) fn set_document_language(&self, editor: &EditorView, id: Option<&str>) {
        editor.choose_language(id);
        let servers = crate::lsp::manager();
        servers.detach(editor);
        servers.attach(editor);
        if self.is_following(editor) {
            self.show_document_state(editor);
        }
    }

    /// The window's size, whether it is maximized, and where it is (unless
    /// maximized), to open as it is next time.
    fn geometry(&self) -> Geometry {
        // Tiled to half the screen, GTK keeps the size from before as the
        // default; the window is to open as it was, so it is the size now.
        let (width, height) = if self.is_tiled() { (self.width(), self.height()) } else { self.default_size() };
        let maximized = self.is_maximized();
        // Where it was before being maximized, if it is.
        let position = if maximized { None } else { crate::ui::window_place::position(self.upcast_ref()) };
        Geometry { width, height, maximized, position }
    }

    /// Whether focus mode is on.
    pub(crate) fn focus_mode(&self) -> bool {
        self.imp().focus.borrow().is_some()
    }

    /// Focus mode, for writing: the window full screen with the document in
    /// front alone, in a column of comfortable width (see
    /// EditorView::set_focus_mode); no header bar, menu bar, tabs, sidebar,
    /// terminal, preview or status bar. Leaving it (the same command, or
    /// Escape) puts them all back as they were.
    pub(crate) fn set_focus_mode(&self, on: bool) {
        let imp = self.imp();
        if self.focus_mode() == on {
            return;
        }
        let header = imp.header_bar.borrow().clone();
        let menu_bar = imp.menu_bar.borrow().clone();
        let sidebar = imp.sidebar.borrow().clone();
        let terminal = imp.terminal.borrow().clone();
        let status_bar = imp.status_bar.borrow().clone();
        let update_banner = imp.update_banner.borrow().as_ref().map(|b| b.bar.clone());
        if on {
            let before = FocusRestore {
                header: header.as_ref().is_some_and(|w| w.is_visible()),
                menu_bar: menu_bar.as_ref().is_some_and(|w| w.is_visible()),
                update_banner: update_banner.as_ref().is_some_and(|w| w.is_visible()),
                sidebar: sidebar.as_ref().is_some_and(|w| w.is_visible()),
                terminal: terminal.as_ref().is_some_and(|w| w.is_visible()),
                status_bar: status_bar.as_ref().is_some_and(|w| w.is_visible()),
                preview: imp.preview_shown.get(),
                fullscreen: self.is_fullscreen(),
                geometry: self.geometry(),
            };
            imp.focus.replace(Some(before));
            if let Some(w) = &header {
                w.set_visible(false);
            }
            if let Some(w) = &menu_bar {
                w.set_visible(false);
            }
            if let Some(w) = &update_banner {
                w.set_visible(false);
            }
            if let Some(w) = &sidebar {
                w.set_visible(false);
            }
            if let Some(w) = &terminal {
                w.set_visible(false);
            }
            if let Some(w) = &status_bar {
                w.set_visible(false);
            }
            if before.preview {
                self.toggle_preview();
            }
            if let Some(tab_view) = imp.tab_view.borrow().as_ref() {
                tab_view.set_focus_mode(true);
            }
            self.fullscreen();
        } else {
            let Some(before) = imp.focus.take() else { return };
            imp.focus_went_full_screen.set(false);
            if !before.fullscreen {
                self.unfullscreen();
            }
            if let Some(tab_view) = imp.tab_view.borrow().as_ref() {
                tab_view.set_focus_mode(false);
            }
            if let Some(w) = &header {
                w.set_visible(before.header);
            }
            if let Some(w) = &menu_bar {
                w.set_visible(before.menu_bar);
            }
            if let Some(w) = &update_banner {
                w.set_visible(before.update_banner);
            }
            if let Some(w) = &sidebar {
                w.set_visible(before.sidebar || w.is_visible());
            }
            if let Some(w) = &terminal {
                w.set_visible(before.terminal || w.is_visible());
            }
            if let Some(w) = &status_bar {
                w.set_visible(before.status_bar);
            }
            if before.preview && !imp.preview_shown.get() {
                self.toggle_preview();
            }
        }
        if let Some(action) = self.lookup_action("focus-mode").and_downcast::<gio::SimpleAction>() {
            action.set_state(&on.to_variant());
        }
        // Typing goes on where it was, and the cursor shows.
        if let Some(view) = self.current_editor().and_then(|e| e.source_view()) {
            view.grab_focus();
            glib::idle_add_local_once(move || {
                view.scroll_mark_onscreen(&view.buffer().get_insert());
            });
        }
    }

    /// Escape leaves focus mode, when nothing else takes it (Vi mode, the
    /// search bar, a popup...); and so does the window's leaving full screen
    /// some other way (the window manager's own command, say).
    fn setup_focus_mode_exits(&self) {
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Bubble);
        let window = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(window) = window.upgrade() else { return glib::Propagation::Proceed };
            let plain = (state & gtk4::accelerator_get_default_mod_mask()).is_empty();
            if key == gtk4::gdk::Key::Escape && plain && window.focus_mode() {
                window.set_focus_mode(false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.add_controller(keys);
        self.connect_fullscreened_notify(|window| {
            let entered_full_screen = window.imp().focus.borrow().is_some_and(|f| !f.fullscreen);
            if !window.is_fullscreen() && entered_full_screen && window.imp().focus_went_full_screen.replace(false) {
                window.set_focus_mode(false);
            } else if window.is_fullscreen() && entered_full_screen {
                // Full screen as asked: leaving it from now on leaves focus mode.
                window.imp().focus_went_full_screen.set(true);
            }
        });
    }

    /// The completion list closes on a click anywhere in the window outside
    /// it (in the text, the sidebar, a tab...), and when the window stops
    /// being the one in use (a click in another application, say).
    fn setup_completion_dismissal(&self) {
        let click = gtk4::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let window = self.downgrade();
        click.connect_pressed(move |gesture, _, _, _| {
            let Some(window) = window.upgrade() else { return };
            // A click in the list itself (a popup of its own) chooses from it.
            let surface = gesture.current_event().and_then(|event| event.surface());
            if surface.is_some() && surface != window.native().and_then(|n| n.surface()) {
                return;
            }
            window.hide_completions();
        });
        self.add_controller(click);
        self.connect_is_active_notify(|window| {
            if !window.is_active() {
                window.hide_completions();
            }
        });
    }

    fn hide_completions(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            for editor in tab_view.editors() {
                editor.hide_completion();
            }
        }
    }

    fn toggle_sidebar(&self) {
        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            sidebar.set_visible(!sidebar.get_visible());
        }
    }

    /// Keep Show Sidebar (its menu item and header bar button) on while the
    /// sidebar shows, however it came to be shown or hidden.
    fn follow_sidebar_visibility(&self) {
        let Some(sidebar) = self.imp().sidebar.borrow().clone() else { return };
        let window = self.downgrade();
        let update = move |sidebar: &Sidebar| {
            let Some(window) = window.upgrade() else { return };
            if let Some(action) = window.lookup_action("toggle-sidebar").and_downcast::<gio::SimpleAction>() {
                action.set_state(&sidebar.get_visible().to_variant());
            }
        };
        update(&sidebar);
        sidebar.connect_visible_notify(update);
    }

    /// Put `sidebar` on the left or right of `paned`, and `rest` (the editors
    /// and everything with them) on the other side, taking up the room the
    /// window gains or loses.
    fn arrange_sidebar(paned: &gtk4::Paned, sidebar: &gtk4::Widget, rest: &gtk4::Widget, on_right: bool) {
        paned.set_start_child(None::<&gtk4::Widget>);
        paned.set_end_child(None::<&gtk4::Widget>);
        let (start, end) = if on_right { (rest, sidebar) } else { (sidebar, rest) };
        paned.set_start_child(Some(start));
        paned.set_end_child(Some(end));
        paned.set_resize_start_child(on_right);
        paned.set_resize_end_child(!on_right);
        paned.set_shrink_start_child(false);
        paned.set_shrink_end_child(false);
    }

    /// Move the sidebar to the window's right or left, keeping its width,
    /// with its header bar button at that end of the bar.
    pub fn place_sidebar(&self, on_right: bool) {
        let imp = self.imp();
        if let Some((left, right)) = imp.sidebar_toggles.borrow().as_ref() {
            left.set_visible(!on_right);
            right.set_visible(on_right);
        }
        let (Some(paned), Some(sidebar)) = (imp.content_paned.borrow().clone(), imp.sidebar.borrow().clone()) else {
            return;
        };
        let sidebar: gtk4::Widget = sidebar.upcast();
        let (start, end) = (paned.start_child(), paned.end_child());
        if (if on_right { &end } else { &start }).as_ref() == Some(&sidebar) {
            return;
        }
        let Some(rest) = [start, end].into_iter().flatten().find(|c| *c != sidebar) else { return };
        let width = sidebar.width().max(sidebar.width_request());
        Self::arrange_sidebar(&paned, &sidebar, &rest, on_right);
        if paned.width() > 0 {
            paned.set_position(if on_right { paned.width() - width } else { width });
        }
    }

    /// Show or hide the header bar. Without it the desktop gives the window
    /// a title bar of its own (or GTK a plain one), which GTK sets up only as
    /// a window appears: one already showing is hidden, taken off the screen
    /// and shown again, as it was.
    pub fn show_header_bar(&self, shown: bool) {
        if self.titlebar().is_some() == shown {
            return;
        }
        let Some(header) = self.imp().header_bar.borrow().clone() else { return };
        let realized = self.is_realized();
        let maximized = self.is_maximized();
        if realized {
            self.set_visible(false);
            self.unrealize();
        }
        self.set_titlebar(if shown { Some(&header) } else { None });
        if realized {
            if maximized {
                self.maximize();
            }
            self.present();
        }
    }

    /// Type `query` into the language list open from the status bar, and
    /// press Enter, for tests. Says whether a list was open.
    #[cfg(test)]
    pub(crate) fn pick_language(&self, query: &str) -> bool {
        let picker = self.imp().language_picker.borrow();
        let Some(picker) = picker.as_ref().filter(|p| p.popover.is_visible()) else { return false };
        picker.search.set_text(query);
        picker.search.emit_activate();
        true
    }

    /// Press the language list's button that makes the document's language
    /// new documents', for tests.
    #[cfg(test)]
    pub(crate) fn make_language_default(&self) {
        let picker = self.imp().language_picker.borrow();
        picker.as_ref().unwrap().default_button.emit_clicked();
    }

    /// The language the status bar shows, for tests.
    #[cfg(test)]
    pub(crate) fn status_language(&self) -> String {
        let bar = self.imp().status_bar.borrow();
        bar.as_ref().and_then(|b| b.language_label()).map(|l| l.text().to_string()).unwrap_or_default()
    }

    /// Which side the sidebar is on (true for the right), for tests.
    #[cfg(test)]
    pub(crate) fn sidebar_on_right(&self) -> bool {
        let imp = self.imp();
        let paned = imp.content_paned.borrow().clone().unwrap();
        let sidebar = imp.sidebar.borrow().clone().unwrap();
        paned.end_child().as_ref() == Some(sidebar.upcast_ref())
    }

    /// The header bar's sidebar buttons (for a sidebar on the left, and on
    /// the right), and the sidebar, for tests.
    #[cfg(test)]
    pub(crate) fn sidebar_parts(&self) -> (gtk4::ToggleButton, gtk4::ToggleButton, Sidebar) {
        let (left, right) = self.imp().sidebar_toggles.borrow().clone().unwrap();
        (left, right, self.imp().sidebar.borrow().clone().unwrap())
    }

    fn toggle_terminal(&self) {
        if let Some(terminal) = self.imp().terminal.borrow().as_ref() {
            let visible = !terminal.is_visible();
            terminal.set_visible(visible);
            if visible {
                terminal.grab_focus();
                // A project that uses a box gets a terminal there.
                let target = self.tools_target();
                if target.is_box() && !terminal.has_terminal(&target) {
                    self.new_terminal();
                }
            }
        }
    }

    /// Colour the preview pane as the colour scheme `scheme` colours the
    /// editor's text, rather than as the desktop theme would: a light editor
    /// in a dark theme gets a light preview.
    /// The preview in the editor's colours, its text as large as the
    /// editor's (in the desktop's own font, for reading).
    fn style_preview(&self, settings: &Settings) {
        // One style for every window's preview (they share the settings):
        // a style added per window would leave the first one's in force.
        thread_local! {
            static PREVIEW_CSS: std::cell::OnceCell<gtk4::CssProvider> = const { std::cell::OnceCell::new() };
        }
        let provider = PREVIEW_CSS.with(|css| {
            css.get_or_init(|| {
                let provider = gtk4::CssProvider::new();
                gtk4::style_context_add_provider_for_display(
                    &WidgetExt::display(self),
                    &provider,
                    gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
                provider
            })
            .clone()
        });
        let (background, foreground) = scheme_text_colors(&settings.color_scheme);
        let mut rules = format!("font-size: {}pt;", settings.font_size);
        if let Some(background) = background {
            rules.push_str(&format!("background-color: {};", background));
        }
        if let Some(foreground) = foreground {
            rules.push_str(&format!("color: {};", foreground));
        }
        provider.load_from_string(&format!(".indiedit-preview, .indiedit-preview > viewport {{ {} }}", rules));
    }

    /// The preview's text, for tests.
    #[cfg(test)]
    pub(crate) fn preview_label(&self) -> gtk4::Label {
        self.imp().preview_label.borrow().clone().unwrap()
    }

    fn toggle_preview(&self) {
        let Some(scrolled) = self.imp().preview_scrolled.borrow().clone() else { return };
        let shown = !self.imp().preview_shown.get();
        if !shown {
            self.remember_preview_width();
        }
        self.imp().preview_shown.set(shown);
        scrolled.set_visible(shown);
        if shown {
            if let Some(editor) = self.current_editor() {
                self.place_preview(&editor);
            }
            self.imp().preview_last.replace(String::new()); // force a render
            self.refresh_preview();
            if self.imp().preview_source_id.borrow().is_none() {
                let window = self.clone();
                let id = glib::timeout_add_local(std::time::Duration::from_millis(400), move || {
                    window.refresh_preview();
                    glib::ControlFlow::Continue
                });
                self.imp().preview_source_id.replace(Some(id));
            }
        } else if let Some(id) = self.imp().preview_source_id.borrow_mut().take() {
            id.remove();
        }
    }

    /// Keep the preview's width, as the user left it, for where it goes next.
    fn remember_preview_width(&self) {
        let Some(scrolled) = self.imp().preview_scrolled.borrow().clone() else { return };
        if scrolled.is_visible() && scrolled.width() > 0 {
            self.imp().preview_width.set(scrolled.width());
        }
    }

    /// Put the preview, while it shows, beside `editor`'s text, under its tab.
    fn place_preview(&self, editor: &EditorView) {
        if !self.imp().preview_shown.get() {
            return;
        }
        let Some(scrolled) = self.imp().preview_scrolled.borrow().clone() else { return };
        self.remember_preview_width();
        let width = match self.imp().preview_width.get() {
            0 => 420,
            width => width,
        };
        editor.show_beside(scrolled.upcast_ref(), width);
        // Its text, once the switch is done.
        self.imp().preview_last.replace(String::new());
        let window = self.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(window) = window.upgrade() {
                window.refresh_preview();
            }
        });
    }

    fn refresh_preview(&self) {
        let Some(label) = self.imp().preview_label.borrow().as_ref().cloned() else { return };
        if !self.imp().preview_shown.get() {
            return;
        }
        if let Some(editor) = self.current_editor() {
            let text = editor.text();
            if *self.imp().preview_last.borrow() == text {
                return; // unchanged since last render
            }
            self.imp().preview_last.replace(text.clone());
            let markup = crate::editor::markup::render_preview(&text, &editor.language_name());
            label.set_markup(&markup);
        }
    }

    /// Type `query` into the search bar, as the user would, for tests.
    #[cfg(test)]
    pub(crate) fn search_for(&self, query: &str) {
        let bar = self.imp().search_bar.borrow().clone().unwrap();
        bar.set_query(query);
    }

    /// Press Enter in the search bar, for tests.
    #[cfg(test)]
    pub(crate) fn press_enter_in_search(&self) {
        let bar = self.imp().search_bar.borrow().clone().unwrap();
        bar.activate_entry();
    }

    /// The preview's place: the document it is beside, if it shows, for tests.
    #[cfg(test)]
    pub(crate) fn preview_beside(&self) -> Option<EditorView> {
        let scrolled = self.imp().preview_scrolled.borrow().clone()?;
        if !scrolled.get_visible() {
            return None;
        }
        scrolled.ancestor(EditorView::static_type()).and_downcast()
    }

    fn split_view(&self, orientation: gtk4::Orientation) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.split(orientation);
        }
    }

    fn unsplit_view(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.unsplit();
        }
    }

    fn focus_other_pane(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.focus_other_pane();
        }
    }

    fn move_to_other_pane(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.move_tab_to_other_pane();
        }
    }

    fn next_tab(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.next_tab();
        }
    }

    fn prev_tab(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.prev_tab();
        }
    }

    fn zoom(&self, delta: i32) {
        let mut settings = Settings::load();
        let new_size = (settings.font_size as i32 + delta).clamp(8, 72) as u32;
        settings.font_size = new_size;
        let _ = settings.save();

        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.update_font(&settings);
        }
        self.style_preview(&settings);
    }

    fn zoom_reset(&self) {
        let mut settings = Settings::load();
        settings.font_size = 12;
        let _ = settings.save();

        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.update_font(&settings);
        }
        self.style_preview(&settings);
    }

    /// The keyboard shortcuts window. As the window's help overlay, it shows
    /// each command's shortcut as it is now, changed or not.
    fn show_shortcuts_dialog(&self) {
        if self.help_overlay().is_none() {
            let builder = gtk4::Builder::from_string(include_str!("shortcuts.ui"));
            let Some(dialog) = builder.object::<gtk4::ShortcutsWindow>("shortcuts") else { return };
            self.set_help_overlay(Some(&dialog));
        }
        if let Some(dialog) = self.help_overlay() {
            dialog.present();
        }
    }

    /// The shortcuts changed (in Preferences): the shortcuts window is made
    /// afresh when next shown.
    pub(crate) fn shortcuts_changed(&self) {
        if let Some(dialog) = self.help_overlay() {
            if !dialog.is_visible() {
                self.set_help_overlay(None);
            }
        }
    }

    pub fn show_preferences(&self) {
        let dialog = PreferencesDialog::new(self);
        dialog.present();
    }

    pub fn apply_settings(&self, settings: &Settings) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.update_settings(settings);
        }
        self.place_sidebar(settings.sidebar_on_right);
        self.show_header_bar(settings.show_header_bar);
        self.style_preview(settings);
        // Reconfigure auto-save timer when settings change
        self.setup_auto_save();
        let servers = crate::lsp::manager();
        servers.set_enabled(settings.language_servers);
        if settings.language_servers {
            let editors = self.imp().tab_view.borrow().as_ref().map(|t| t.open_files()).unwrap_or_default();
            for (_, editor) in editors {
                servers.attach(&editor);
            }
        }
        // Keep View > Vi Mode ticked to match, whichever way it was changed,
        // and let Vim have its Ctrl keys while it is on.
        if let Some(action) = self.lookup_action("vim-mode").and_downcast::<gio::SimpleAction>() {
            action.set_state(&settings.vim_mode.to_variant());
        }
        if let Some(action) = self.lookup_action("spell-language").and_downcast::<gio::SimpleAction>() {
            action.set_state(&settings.spell_language.to_variant());
        }
        if let Some(app) = self.application().and_downcast::<IndiEditApp>() {
            app.set_vim_keys(settings.vim_mode);
        }
        if let Some(editor) = self.current_editor() {
            self.show_document_state(&editor);
        }
    }

    fn update_status_bar(&self) {
        if let (Some(tab_view), Some(status_bar)) = (
            self.imp().tab_view.borrow().as_ref(),
            self.imp().status_bar.borrow().as_ref(),
        ) {
            if let Some(editor) = tab_view.current_editor() {
                status_bar.update_from_editor(&editor);
            }
        }
    }

    pub fn set_sidebar_path(&self, path: &Path) {
        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            sidebar.set_root_path(path);
        }
    }

    pub fn setup_auto_save(&self) {
        // Cancel any existing auto-save timer
        if let Some(source_id) = self.imp().auto_save_source_id.borrow_mut().take() {
            source_id.remove();
        }

        let settings = Settings::load();
        if !settings.auto_save {
            return;
        }

        let interval = settings.auto_save_interval.max(5); // Minimum 5 seconds
        let window = self.clone();

        let source_id = glib::timeout_add_seconds_local(interval, move || {
            window.auto_save_modified_files();
            glib::ControlFlow::Continue
        });

        self.imp().auto_save_source_id.replace(Some(source_id));
    }

    fn auto_save_modified_files(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.auto_save();
        }
    }
}

/// The Code menu: what language servers know about the code.
impl MainWindow {
    /// A brief message in the status bar.
    pub(super) fn notice(&self, text: &str) {
        if let Some(status_bar) = self.imp().status_bar.borrow().as_ref() {
            status_bar.show_notice(text);
        }
    }

    /// Open `path` at `line` and `column` (from 1), remembering where the
    /// cursor was so Go Back can return there.
    fn jump_to(&self, path: &Path, line: u32, column: u32) {
        if let (Some(editor), Some(here)) = (self.current_editor(), self.current_file_path()) {
            if let Some(cursor) = editor.cursor_iter() {
                let mut jumps = self.imp().jumps.borrow_mut();
                jumps.push((here, cursor.offset()));
                if jumps.len() > 100 {
                    jumps.remove(0);
                }
            }
        }
        self.open_build_location(path, line, Some(column));
    }

    /// Return to where the cursor was before the last jump.
    fn go_back(&self) {
        let Some((path, offset)) = self.imp().jumps.borrow_mut().pop() else {
            self.notice("Nowhere to go back to");
            return;
        };
        self.open_file(&path);
        if !self.current_file_path().is_some_and(|p| same_file(&p, &path)) {
            return;
        }
        if let Some(editor) = self.current_editor() {
            if let (Some(buffer), Some(view)) = (editor.text_buffer(), editor.source_view()) {
                buffer.place_cursor(&buffer.iter_at_offset(offset));
                view.scroll_to_mark(&buffer.get_insert(), 0.1, false, 0.0, 0.5);
            }
            editor.focus_text();
        }
    }

    fn show_places(&self, title: &str, places: Vec<lsp::actions::Place>, root: Option<&Path>) {
        let panel = self.imp().references.borrow().clone();
        let terminal = self.imp().terminal.borrow().clone();
        if let (Some(panel), Some(terminal)) = (panel, terminal) {
            panel.show(title, places, root);
            terminal.show_page(&panel.widget, "References");
        }
    }

    fn project_root_of(editor: &EditorView) -> Option<PathBuf> {
        lsp::manager().document(editor).map(|doc| doc.client.root.clone())
    }

    fn go_to_definition(&self) {
        let Some(editor) = self.current_editor() else { return };
        let word = lsp::actions::word_at_cursor(&editor).unwrap_or_default();
        let window = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let result = lsp::actions::definition(&editor).await;
            let Some(window) = window.upgrade() else { return };
            match result {
                Err(e) => window.notice(&e),
                Ok(places) if places.is_empty() => window.notice(&format!("No definition found for \u{201c}{}\u{201d}", word)),
                Ok(places) => {
                    let first = places[0].clone();
                    if places.len() > 1 {
                        let title = format!("{} definitions of \u{201c}{}\u{201d}", places.len(), word);
                        window.show_places(&title, places, Self::project_root_of(&editor).as_deref());
                    }
                    window.jump_to(&first.path, first.line + 1, first.column + 1);
                }
            }
        });
    }

    fn find_references(&self) {
        let Some(editor) = self.current_editor() else { return };
        let word = lsp::actions::word_at_cursor(&editor).unwrap_or_default();
        let window = self.downgrade();
        self.notice(&format!("Finding references to \u{201c}{}\u{201d}\u{2026}", word));
        glib::MainContext::default().spawn_local(async move {
            let result = lsp::actions::references(&editor).await;
            let Some(window) = window.upgrade() else { return };
            match result {
                Err(e) => window.notice(&e),
                Ok(places) if places.is_empty() => window.notice(&format!("No references to \u{201c}{}\u{201d} found", word)),
                Ok(places) => {
                    let files = places.iter().map(|p| &p.path).collect::<std::collections::HashSet<_>>().len();
                    let title = format!(
                        "{} reference{} to \u{201c}{}\u{201d} in {} file{}",
                        places.len(),
                        if places.len() == 1 { "" } else { "s" },
                        word,
                        files,
                        if files == 1 { "" } else { "s" }
                    );
                    window.notice(&title);
                    window.show_places(&title, places, Self::project_root_of(&editor).as_deref());
                }
            }
        });
    }

    fn show_rename_dialog(&self) {
        let Some(editor) = self.current_editor() else { return };
        let Some(word) = lsp::actions::word_at_cursor(&editor) else {
            self.notice("Put the cursor on the name to rename");
            return;
        };
        let dialog = gtk4::Window::builder()
            .title("Rename Symbol")
            .modal(true)
            .transient_for(self)
            .default_width(400)
            .resizable(false)
            .build();
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        content.set_margin_all(16);
        let heading = gtk4::Label::new(Some(&format!("Rename \u{201c}{}\u{201d} everywhere it is used to:", word)));
        heading.set_xalign(0.0);
        heading.set_wrap(true);
        content.append(&heading);
        let entry = gtk4::Entry::new();
        entry.set_text(&word);
        entry.set_activates_default(true);
        content.append(&entry);
        let note = gtk4::Label::new(Some("Files not open are opened, so the changes can be checked before saving."));
        note.set_xalign(0.0);
        note.set_wrap(true);
        note.add_css_class("dim-label");
        content.append(&note);
        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        buttons.set_halign(gtk4::Align::End);
        let cancel = gtk4::Button::with_label("Cancel");
        let rename = gtk4::Button::with_label("Rename");
        rename.add_css_class("suggested-action");
        buttons.append(&cancel);
        buttons.append(&rename);
        content.append(&buttons);
        dialog.set_child(Some(&content));
        dialog.set_default_widget(Some(&rename));

        let dlg = dialog.clone();
        cancel.connect_clicked(move |_| dlg.close());
        let dlg = dialog.clone();
        let window = self.downgrade();
        let name_entry = entry.clone();
        rename.connect_clicked(move |_| {
            let new_name = name_entry.text().trim().to_string();
            dlg.close();
            if new_name.is_empty() || new_name == word {
                return;
            }
            if let Some(window) = window.upgrade() {
                window.rename_symbol(&editor, &new_name);
            }
        });
        dialog.present();
        entry.grab_focus();
        entry.select_region(0, -1);
    }

    fn rename_symbol(&self, editor: &EditorView, new_name: &str) {
        let editor = editor.clone();
        let new_name = new_name.to_string();
        let window = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let result = lsp::actions::rename(&editor, &new_name).await;
            let Some(window) = window.upgrade() else { return };
            let changes = match result {
                Ok(changes) => changes,
                Err(e) => {
                    window.notice(&e);
                    return;
                }
            };
            let original = editor.file_path();
            let failed = lsp::actions::apply(&changes, |path| window.editor_for_path(path));
            if let Some(original) = original {
                window.focus_file(&original);
            }
            let changed_files = changes.files.len() - failed.len();
            let mut message = format!(
                "Renamed {} occurrence{} in {} file{}",
                changes.edit_count(),
                if changes.edit_count() == 1 { "" } else { "s" },
                changed_files,
                if changed_files == 1 { "" } else { "s" }
            );
            if changes.skipped > 0 {
                message.push_str(&format!("; {} file operation(s) were skipped", changes.skipped));
            }
            if !failed.is_empty() {
                let names: Vec<String> = failed.iter().map(|p| p.display().to_string()).collect();
                window.show_message("Some Files Were Not Changed", &format!("These could not be opened:\n{}", names.join("\n")));
            }
            window.notice(&message);
        });
    }

    /// The editor showing `path`, opening it in a tab if it is not open.
    fn editor_for_path(&self, path: &Path) -> Option<EditorView> {
        let find = |window: &Self| {
            let tabs = window.imp().tab_view.borrow().clone()?;
            tabs.open_files().into_iter().find(|(p, _)| same_file(p, path)).map(|(_, e)| e)
        };
        if let Some(editor) = find(self) {
            return Some(editor);
        }
        self.open_file(path);
        find(self)
    }

    fn format_document(&self) {
        let Some(editor) = self.current_editor() else { return };
        let window = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let result = lsp::actions::format(&editor).await;
            let Some(window) = window.upgrade() else { return };
            match result {
                Err(e) => window.notice(&e),
                Ok(0) => window.notice("Already formatted"),
                Ok(n) => window.notice(&format!("Formatted ({} change{})", n, if n == 1 { "" } else { "s" })),
            }
        });
    }

    fn restart_language_server(&self) {
        let Some(editor) = self.current_editor() else { return };
        lsp::manager().restart(&editor);
        match lsp::manager().status(&editor) {
            Some(status) => self.notice(&format!("Restarted: {}", status)),
            None => self.notice("No language server is following this document"),
        }
    }

    /// Open `language_servers.toml`, creating it with examples first.
    fn edit_language_servers(&self) {
        let path = lsp::manager::config_path();
        if !path.exists() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(e) = crate::config::write_file(&path, LANGUAGE_SERVERS_TEMPLATE) {
                self.show_message("Could Not Create the File", &format!("{}: {}", path.display(), e));
                return;
            }
        }
        self.open_file(&path);
    }
}

/// Quick fixes and signature hints.
impl MainWindow {
    /// Make edits language servers send (some quick fixes are carried out
    /// that way) in this window, opening files as needed.
    fn register_edit_applier(&self) {
        let window = self.downgrade();
        lsp::manager().set_document_opener(std::rc::Rc::new(move |path, position| {
            let Some(window) = window.upgrade() else { return false };
            window.jump_to(path, 1, 1);
            let Some(editor) = window.current_editor() else { return false };
            if !window.current_file_path().is_some_and(|p| same_file(&p, path)) {
                return false;
            }
            if let Some(iter) = position.and_then(|(p, encoding)| editor.iter_at_lsp(p, encoding)) {
                editor.goto_position(iter.line() + 1, Some(iter.line_offset() as u32 + 1));
            }
            true
        }));
        let window = self.downgrade();
        lsp::manager().set_edit_applier(std::rc::Rc::new(move |changes| {
            let Some(window) = window.upgrade() else { return false };
            let original = window.current_file_path();
            let failed = lsp::actions::apply(changes, |path| window.editor_for_path(path));
            if let Some(original) = original {
                window.focus_file(&original);
            }
            failed.is_empty()
        }));
    }

    /// Ask the server what it can fix or change at the cursor, and offer it
    /// in a menu there.
    fn show_quick_fixes(&self) {
        let Some(editor) = self.current_editor() else { return };
        let window = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let result = lsp::actions::code_actions(&editor).await;
            let Some(window) = window.upgrade() else { return };
            match result {
                Err(e) => window.notice(&e),
                Ok(list) if list.is_empty() => window.notice("No quick fixes or refactorings here"),
                Ok(list) => window.show_code_action_menu(&editor, list),
            }
        });
    }

    fn show_code_action_menu(&self, editor: &EditorView, list: Vec<lsp::protocol::CodeAction>) {
        let Some(view) = editor.source_view() else { return };
        let listbox = gtk4::ListBox::new();
        listbox.set_selection_mode(gtk4::SelectionMode::Browse);
        listbox.set_activate_on_single_click(true);
        for action in &list {
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 16);
            row.set_margin_start(6);
            row.set_margin_end(6);
            row.set_margin_top(4);
            row.set_margin_bottom(4);
            let title = gtk4::Label::new(None);
            title.set_xalign(0.0);
            title.set_hexpand(true);
            let escaped = glib::markup_escape_text(&action.title);
            title.set_markup(&if action.preferred { format!("<b>{}</b>", escaped) } else { escaped.to_string() });
            row.append(&title);
            let kind = gtk4::Label::new(Some(&code_action_kind_label(action)));
            kind.add_css_class("dim-label");
            row.append(&kind);
            let list_row = gtk4::ListBoxRow::new();
            list_row.set_child(Some(&row));
            if let Some(reason) = &action.disabled {
                list_row.set_sensitive(false);
                list_row.set_tooltip_text(Some(reason));
                kind.set_text(reason);
            }
            listbox.append(&list_row);
        }
        let popover = gtk4::Popover::new();
        popover.set_has_arrow(false);
        popover.set_position(gtk4::PositionType::Bottom);
        // Long lists scroll; short ones fit exactly.
        if list.len() > 12 {
            let scrolled = gtk4::ScrolledWindow::new();
            scrolled.set_hscrollbar_policy(gtk4::PolicyType::Never);
            scrolled.set_propagate_natural_width(true);
            scrolled.set_min_content_height(320);
            scrolled.set_child(Some(&listbox));
            popover.set_child(Some(&scrolled));
        } else {
            popover.set_child(Some(&listbox));
        }
        popover.set_parent(&view);
        let buffer = view.buffer();
        let location = view.iter_location(&buffer.iter_at_mark(&buffer.get_insert()));
        let (x, y) = view.buffer_to_window_coords(gtk4::TextWindowType::Widget, location.x(), location.y());
        popover.set_pointing_to(Some(&gtk4::gdk::Rectangle::new(x, y, 1, location.height().max(1))));
        crate::utils::remove_once_closed(&popover);

        let window = self.downgrade();
        let chosen_editor = editor.clone();
        let menu = popover.clone();
        listbox.connect_row_activated(move |_, row| {
            menu.popdown();
            let (Some(window), Some(action)) = (window.upgrade(), list.get(row.index() as usize)) else { return };
            window.run_code_action(&chosen_editor, action.clone());
        });
        popover.popup();
        // Start on the first action that can be used, for the keyboard.
        let mut index = 0;
        while let Some(row) = listbox.row_at_index(index) {
            if row.is_sensitive() {
                listbox.select_row(Some(&row));
                row.grab_focus();
                break;
            }
            index += 1;
        }
    }

    fn run_code_action(&self, editor: &EditorView, action: lsp::protocol::CodeAction) {
        let editor = editor.clone();
        let window = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let original = editor.file_path();
            let result = {
                let Some(opener) = window.upgrade() else { return };
                lsp::actions::run_code_action(&editor, &action, |changes| {
                    lsp::actions::apply(changes, |path| opener.editor_for_path(path))
                })
                .await
            };
            let Some(window) = window.upgrade() else { return };
            if let Some(original) = original {
                window.focus_file(&original);
            }
            editor.focus_text();
            if let Err(e) = result {
                window.notice(&e);
            }
        });
    }

    /// Search the project's symbols, starting from the selected text.
    fn show_workspace_symbols(&self) {
        let editor = self.current_editor();
        let selected = editor
            .as_ref()
            .and_then(|e| e.text_buffer())
            .and_then(|b| b.selection_bounds().map(|(a, z)| b.text(&a, &z, false).to_string()))
            .filter(|t| !t.contains('\n'))
            .unwrap_or_default();
        let window = self.downgrade();
        let search = crate::ui::symbol_search::SymbolSearch::new(self, editor.as_ref(), &selected, move |place| {
            if let Some(window) = window.upgrade() {
                window.jump_to(&place.path, place.line + 1, place.column + 1);
            }
        });
        search.present();
    }

    /// Refresh the Problems tab soon (servers report in bursts).
    fn schedule_problems_refresh(&self) {
        if let Some(timer) = self.imp().problems_refresh.take() {
            timer.remove();
        }
        let window = self.downgrade();
        let timer = glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
            if let Some(window) = window.upgrade() {
                window.imp().problems_refresh.replace(None);
                window.refresh_problems();
            }
        });
        self.imp().problems_refresh.replace(Some(timer));
    }

    fn refresh_problems(&self) {
        let panel = self.imp().problems.borrow().clone();
        if let Some(panel) = panel {
            panel.show(lsp::manager().problems(), Some(&self.search_root()));
        }
    }

    /// Show the Problems tab.
    pub(super) fn show_problems(&self) {
        self.refresh_problems();
        let panel = self.imp().problems.borrow().clone();
        let terminal = self.imp().terminal.borrow().clone();
        if let (Some(panel), Some(terminal)) = (panel, terminal) {
            terminal.show_page(&panel.widget, "Problems");
        }
    }

    /// F8 and Shift+F8: through the build's errors when the Build tab is in
    /// front (or the language servers report nothing), otherwise through the
    /// language servers' problems.
    fn step_problem(&self, forward: bool) {
        let panel = self.imp().problems.borrow().clone();
        let terminal = self.imp().terminal.borrow().clone();
        let output = self.imp().build_output.borrow().clone();
        let (Some(panel), Some(terminal)) = (panel, terminal) else { return };
        self.refresh_problems();
        let build_in_front = output.as_ref().is_some_and(|o| terminal.is_showing(&o.widget));
        let problems_in_front = terminal.is_showing(&panel.widget);
        if !problems_in_front && (build_in_front || panel.is_empty()) {
            self.step_build_problem(forward);
            return;
        }
        terminal.show_page(&panel.widget, "Problems");
        let here = self.current_file_path().zip(self.current_editor().map(|e| e.cursor_position())).map(
            |(path, (line, column))| (path, (line - 1).max(0) as u32, (column - 1).max(0) as u32),
        );
        panel.step(forward, here);
    }

    /// Open the file a problem is in, at the problem.
    fn open_problem(&self, problem: &lsp::manager::Problem) {
        match problem.position {
            None => self.jump_to(&problem.path, problem.line + 1, problem.column + 1),
            // Reported for a file not open: its column is the server's.
            Some((position, encoding)) => {
                self.jump_to(&problem.path, problem.line + 1, 1);
                let editor = self.current_editor().filter(|_| {
                    self.current_file_path().is_some_and(|p| same_file(&p, &problem.path))
                });
                if let Some(iter) = editor.as_ref().and_then(|e| e.iter_at_lsp(position, encoding)) {
                    let editor = editor.unwrap();
                    editor.goto_position(iter.line() + 1, Some(iter.line_offset() as u32 + 1));
                }
            }
        }
    }

    /// Update the sidebar's Git status and the branch shown, soon.
    fn schedule_git_status(&self) {
        if let Some(timer) = self.imp().git_refresh.take() {
            timer.remove();
        }
        let window = self.downgrade();
        let timer = glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            if let Some(window) = window.upgrade() {
                window.imp().git_refresh.replace(None);
                window.refresh_git_status();
            }
        });
        self.imp().git_refresh.replace(Some(timer));
    }

    fn refresh_git_status(&self) {
        use crate::editor::git;
        let folder = self.imp().sidebar.borrow().as_ref().and_then(|s| s.current_directory());
        let file = self.current_file_path();
        let window = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let found = gio::spawn_blocking(move || {
                let status = folder.as_deref().and_then(git::repo_root).and_then(|repo| git::status(&repo));
                let branch = file
                    .or(folder)
                    .as_deref()
                    .and_then(git::repo_root)
                    .and_then(|repo| git::branch(&repo).map(|branch| (branch, repo)));
                (status, branch)
            })
            .await;
            let (Some(window), Ok((status, branch))) = (window.upgrade(), found) else { return };
            let sidebar = window.imp().sidebar.borrow().clone();
            if let Some(sidebar) = sidebar {
                sidebar.set_git_status(status);
            }
            let status_bar = window.imp().status_bar.borrow().clone();
            if let Some(status_bar) = status_bar {
                status_bar.update_branch(branch.as_ref().map(|(b, _)| b.as_str()), branch.as_ref().map(|(_, r)| r.as_path()));
            }
        });
    }

    /// Open a diff of the document against its last commit.
    fn git_compare(&self) {
        let Some(editor) = self.current_editor() else { return };
        let name = editor
            .file_path()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| "document".to_string());
        let Some(committed) = editor.git_committed_text() else {
            self.notice(&format!("\u{201c}{}\u{201d} is not in the last commit of a Git checkout", name));
            return;
        };
        let diff = crate::editor::diff::unified_diff(&committed, &editor.text(), &format!("{} (last commit)", name), &name, 3);
        if diff.is_empty() {
            self.notice("No changes since the last commit");
            return;
        }
        self.show_text_tab(&diff, "diff");
    }

    /// Open `text` in a new tab, with `language`'s highlighting, as nothing
    /// to save.
    fn show_text_tab(&self, text: &str, language: &str) {
        let tab_view = self.imp().tab_view.borrow().clone();
        if let Some(tab_view) = tab_view {
            tab_view.add_new_file();
            if let Some(editor) = tab_view.current_editor() {
                editor.set_text(text);
                editor.set_language(language);
                if let Some(buffer) = editor.text_buffer() {
                    buffer.place_cursor(&buffer.start_iter());
                    buffer.set_modified(false);
                }
            }
        }
    }

    /// Show a commit (as from the blame column): its message and changes.
    fn show_commit(&self, root: PathBuf, commit: String) {
        let window = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let shown = gio::spawn_blocking(move || crate::editor::git::show_commit(&root, &commit)).await;
            let Some(window) = window.upgrade() else { return };
            match shown {
                Ok(Some(text)) => window.show_text_tab(&text, "diff"),
                _ => window.notice("Could not show that commit"),
            }
        });
    }

    fn git_step(&self, forward: bool) {
        let Some(editor) = self.current_editor() else { return };
        if !editor.git_step(forward) {
            self.notice("No changes since the last commit");
        }
    }

    fn git_revert(&self) {
        let Some(editor) = self.current_editor() else { return };
        if !editor.git_revert_at_cursor() {
            self.notice("The cursor is not on a change since the last commit");
        }
    }

    fn show_signature_hints(&self) {
        let Some(editor) = self.current_editor() else { return };
        match lsp::manager().capabilities(&editor) {
            Some(caps) if caps.signature_help => editor.show_signature_hints(),
            Some(_) => self.notice("This language server gives no signature hints"),
            None => self.notice(
                &lsp::manager().status(&editor).unwrap_or_else(|| "No language server is following this document".into()),
            ),
        }
    }
}

/// How the quick-fix menu describes an action's kind.
fn code_action_kind_label(action: &lsp::protocol::CodeAction) -> String {
    let kind = action.kind.as_deref().unwrap_or("");
    if action.is_quick_fix() {
        "Quick fix".into()
    } else if kind.starts_with("refactor") {
        "Refactor".into()
    } else if kind.starts_with("source") {
        "Source".into()
    } else {
        String::new()
    }
}

/// The starting contents of `language_servers.toml`.
const LANGUAGE_SERVERS_TEMPLATE: &str = "\
# Language servers for indiEdit.
#
# indiEdit finds the usual language servers by itself: rust-analyzer,
# clangd, pyright (or pylsp), gopls, typescript-language-server, and more.
# Use this file to choose a different server for a language, or to turn a
# language's server off. Languages are named as indiEdit names them, such as
# rust, c, cpp, python3, go, js, typescript, java, ruby, php, sh, and css.
# After saving, use Code > Restart Language Server.
#
# [python3]
# command = [\"pylsp\"]
#
# [cpp]
# enabled = false
";

/// Whether two paths name the same file, allowing for symbolic links and
/// `.` or `..` in either.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || match (a.canonicalize(), b.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
}

/// Where Help ▸ Support indiEdit goes: Indomitus Group's donation page for
/// indiEdit, which takes a card payment of any amount.
const SUPPORT_PAGE: &str = "https://donate.stripe.com/4gM8wQ3ew5LgbGP8Nwew809";

#[cfg(test)]
thread_local! {
    static SHOWN_FOLDERS: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    static OPENED_PAGES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static UPDATE_URL: RefCell<String> = const { RefCell::new(String::new()) };
    static PROJECT_ANSWER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// A project's name, or its file's.
fn project_display_name(project: &Project) -> String {
    if project.name.trim().is_empty() {
        project.file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
    } else {
        project.name.clone()
    }
}

/// The strip under the menus offering a newer version, and the version it
/// offers (see `MainWindow::create_update_banner`).
pub struct UpdateBanner {
    bar: gtk4::Box,
    title: gtk4::Label,
    notes: gtk4::Label,
    #[cfg_attr(not(test), allow(dead_code))]
    download: gtk4::Button,
    #[cfg_attr(not(test), allow(dead_code))]
    skip: gtk4::Button,
    #[cfg_attr(not(test), allow(dead_code))]
    close: gtk4::Button,
    offered: RefCell<Option<crate::updates::Latest>>,
}

/// A window's size, whether it is maximized, and where it is.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    width: i32,
    height: i32,
    maximized: bool,
    position: Option<(i32, i32)>,
}

/// How a window was before focus mode: what showed, and whether it was full
/// screen already.
#[derive(Clone, Copy, Debug)]
pub struct FocusRestore {
    header: bool,
    menu_bar: bool,
    /// The newer version's banner (or one offered since focus mode began).
    update_banner: bool,
    sidebar: bool,
    terminal: bool,
    status_bar: bool,
    preview: bool,
    fullscreen: bool,
    geometry: Geometry,
}

mod imp {
    use super::*;
    use glib::subclass::prelude::*;
    use gtk4::subclass::prelude::*;

    #[derive(Default)]
    pub struct MainWindow {
        pub sidebar: RefCell<Option<Sidebar>>,
        pub tab_view: RefCell<Option<TabView>>,
        pub terminal: RefCell<Option<TerminalPanel>>,
        pub search_bar: RefCell<Option<SearchBar>>,
        pub status_bar: RefCell<Option<StatusBar>>,
        pub content_paned: RefCell<Option<gtk4::Paned>>,
        /// The language list last opened from the status bar.
        pub language_picker: RefCell<Option<crate::ui::language_picker::LanguagePicker>>,
        /// The header bar, kept while hidden.
        pub header_bar: RefCell<Option<gtk4::HeaderBar>>,
        /// The header bar's sidebar buttons: the one for a sidebar on the left,
        /// and the one for a sidebar on the right.
        pub sidebar_toggles: RefCell<Option<(gtk4::ToggleButton, gtk4::ToggleButton)>>,
        pub editor_terminal_paned: RefCell<Option<gtk4::Paned>>,
        pub auto_save_source_id: RefCell<Option<glib::SourceId>>,
        pub recent_files_menu: RefCell<Option<gio::Menu>>,
        pub preview_scrolled: RefCell<Option<gtk4::ScrolledWindow>>,
        pub preview_label: RefCell<Option<gtk4::Label>>,
        /// Whether the preview shows (beside the document in front), and how
        /// wide it was last.
        pub preview_shown: std::cell::Cell<bool>,
        pub preview_width: std::cell::Cell<i32>,
        pub preview_source_id: RefCell<Option<glib::SourceId>>,
        pub preview_last: RefCell<String>,
        /// Set once the user has dealt with unsaved changes, so the window can
        /// close without asking again.
        pub close_confirmed: std::cell::Cell<bool>,
        /// The document the status bar and Document menu describe.
        pub followed_editor: glib::WeakRef<EditorView>,
        /// Unsaved changes from the last run to remote documents still being
        /// fetched, by the copy each is of: see `restore_drafts`.
        pub pending_drafts: RefCell<std::collections::HashMap<PathBuf, crate::editor::drafts::Draft>>,
        /// The Build tab's output, once created.
        pub build_output: RefCell<Option<std::rc::Rc<BuildOutput>>>,
        /// What stops each wait for a box to be ready.
        pub box_waits: RefCell<Vec<std::sync::Arc<std::sync::atomic::AtomicBool>>>,
        pub box_picker: RefCell<Option<std::rc::Rc<crate::ui::box_picker::BoxPicker>>>,
        /// Counts builds, so documents can tell whose problem marks they show.
        pub build_generation: std::cell::Cell<u64>,
        /// The References tab, once created.
        pub references: RefCell<Option<std::rc::Rc<crate::ui::references::ReferencesPanel>>>,
        /// Where the cursor was before each jump to a definition or reference.
        pub jumps: RefCell<Vec<(PathBuf, i32)>>,
        /// The Problems tab, and the pending refresh of it.
        pub problems: RefCell<Option<std::rc::Rc<crate::ui::problems::ProblemsPanel>>>,
        pub problems_refresh: RefCell<Option<glib::SourceId>>,
        /// The pending refresh of the files' Git status and branch.
        pub git_refresh: RefCell<Option<glib::SourceId>>,
        /// The project open, if any.
        pub project: RefCell<Option<crate::config::Project>>,
        pub recent_projects_menu: RefCell<Option<gio::Menu>>,
        pub saved_macros_menu: RefCell<Option<gio::Menu>>,
        /// The menu bar's menus (for the command palette).
        pub menu_model: RefCell<Option<gio::Menu>>,
        pub scripts_menu: RefCell<Option<gio::Menu>>,
        /// The scripts and plugin commands, as last read.
        pub commands: RefCell<Vec<crate::scripts::Command>>,
        pub scripts_monitors: RefCell<Vec<gio::FileMonitor>>,
        pub script_output: RefCell<Option<(gtk4::ScrolledWindow, gtk4::TextView)>>,
        pub debug_panel: RefCell<Option<std::rc::Rc<crate::ui::debug_panel::DebugPanel>>>,
        pub debug_session: RefCell<Option<std::rc::Rc<crate::debug::session::Session>>>,
        /// Breakpoints in files that are not open (open ones keep theirs as
        /// marks, which follow edits).
        pub breakpoints: RefCell<crate::debug::session::Breakpoints>,
        /// Whether debugging waits for the build in progress to succeed.
        pub debug_after_build: std::cell::Cell<bool>,
        /// Watches the macros file, to list its macros when it changes.
        pub macros_monitor: RefCell<Option<gio::FileMonitor>>,
        /// The menu bar, kept to hide in focus mode.
        pub menu_bar: RefCell<Option<gtk4::PopoverMenuBar>>,
        /// The newer version's banner, and whether a check is under way.
        pub update_banner: RefCell<Option<UpdateBanner>>,
        pub update_checking: std::cell::Cell<bool>,
        /// In focus mode: how the window was before.
        pub focus: RefCell<Option<FocusRestore>>,
        /// Set once focus mode has made the window full screen, so its
        /// leaving full screen leaves focus mode.
        pub focus_went_full_screen: std::cell::Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MainWindow {
        const NAME: &'static str = "IndiEditMainWindow";
        type Type = super::MainWindow;
        type ParentType = gtk4::ApplicationWindow;
    }

    impl ObjectImpl for MainWindow {}
    impl WidgetImpl for MainWindow {}
    impl WindowImpl for MainWindow {}
    impl ApplicationWindowImpl for MainWindow {}
}

// ------------------------------------------------------ command palette --

/// A command the palette offers: where it is in the menus, and its action.
#[derive(Clone, Debug)]
pub(crate) struct PaletteEntry {
    pub label: String,
    pub action: String,
    pub target: Option<glib::Variant>,
    pub shortcut: String,
}

/// The colours the colour scheme `id` gives text, as CSS colours: its
/// background and its foreground, each `None` where it leaves that to the
/// desktop theme.
pub(crate) fn scheme_text_colors(id: &str) -> (Option<String>, Option<String>) {
    let Some(scheme) = sourceview5::StyleSchemeManager::default().scheme(id) else { return (None, None) };
    let Some(style) = scheme.style("text") else { return (None, None) };
    let color = |name: &str| {
        style
            .property::<bool>(&format!("{}-set", name))
            .then(|| style.property::<Option<String>>(name))
            .flatten()
            .filter(|c| gtk4::gdk::RGBA::parse(c.as_str()).is_ok())
    };
    (color("background"), color("foreground"))
}

/// Every item of `menu`, with the menus it is in (`Edit ▸ Toggle Comment`).
fn collect_menu(menu: &gio::MenuModel, path: &str, out: &mut Vec<PaletteEntry>) {
    for index in 0..menu.n_items() {
        let label = menu.item_attribute_value(index, "label", None).and_then(|v| v.get::<String>());
        let here = match &label {
            Some(label) => {
                // "Sort Lines..." (asking first) apart from "Sort Lines".
                let label = label.replace("...", "\u{2026}");
                if path.is_empty() { label.to_string() } else { format!("{} \u{25b8} {}", path, label) }
            }
            None => path.to_string(),
        };
        if let Some(action) = menu.item_attribute_value(index, "action", None).and_then(|v| v.get::<String>()) {
            let target = menu.item_attribute_value(index, "target", None);
            out.push(PaletteEntry { label: here.clone(), action, target, shortcut: String::new() });
        }
        for link in ["submenu", "section"] {
            if let Some(inner) = menu.item_link(index, link) {
                collect_menu(&inner, &here, out);
            }
        }
    }
}

struct CommandPalette {
    picker: std::rc::Rc<crate::ui::picker::Picker>,
    window: glib::WeakRef<MainWindow>,
    entries: Vec<PaletteEntry>,
    shown: RefCell<Vec<usize>>,
}

impl CommandPalette {
    fn new(window: &MainWindow, entries: Vec<PaletteEntry>) -> std::rc::Rc<Self> {
        let picker = crate::ui::picker::Picker::new(window, "Command Palette", "Command");
        let palette = std::rc::Rc::new(CommandPalette {
            picker: picker.clone(),
            window: window.downgrade(),
            entries,
            shown: RefCell::new(Vec::new()),
        });
        let weak = std::rc::Rc::downgrade(&palette);
        picker.connect_query(move |text| {
            if let Some(palette) = weak.upgrade() {
                palette.filter(text);
            }
        });
        let weak = std::rc::Rc::downgrade(&palette);
        picker.connect_choose(move |index| {
            if let Some(palette) = weak.upgrade() {
                palette.choose(index);
            }
        });
        picker.keep_alive(palette.clone());
        palette.filter("");
        palette
    }

    fn present(&self) {
        self.picker.present();
    }

    fn filter(&self, query: &str) {
        let shown: Vec<usize> = if query.trim().is_empty() {
            (0..self.entries.len()).collect()
        } else {
            let labels: Vec<String> = self.entries.iter().map(|e| e.label.clone()).collect();
            crate::ui::go_to_file::rank(query, &labels, 200)
        };
        let rows = shown
            .iter()
            .map(|i| {
                let entry = &self.entries[*i];
                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                row.set_margin_start(6);
                row.set_margin_end(6);
                row.set_margin_top(4);
                row.set_margin_bottom(4);
                let (menus, name) = entry.label.rsplit_once(" \u{25b8} ").unwrap_or(("", &entry.label));
                let title = gtk4::Label::new(None);
                title.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(name)));
                title.set_xalign(0.0);
                row.append(&title);
                let place = gtk4::Label::new(Some(menus));
                place.add_css_class("dim-label");
                place.set_xalign(0.0);
                place.set_hexpand(true);
                place.set_ellipsize(pango::EllipsizeMode::End);
                row.append(&place);
                let keys = gtk4::Label::new(Some(&entry.shortcut));
                keys.add_css_class("dim-label");
                row.append(&keys);
                row.upcast()
            })
            .collect();
        self.picker.set_status(&format!("{} commands", shown.len()));
        self.shown.replace(shown);
        self.picker.set_rows(rows, Some(0));
    }

    fn choose(&self, index: usize) {
        let Some(entry) = self.shown.borrow().get(index).map(|i| self.entries[*i].clone()) else { return };
        self.picker.close();
        let Some(window) = self.window.upgrade() else { return };
        let (group, name) = entry.action.split_once('.').unwrap_or(("", &entry.action));
        match group {
            "win" => gio::prelude::ActionGroupExt::activate_action(&window, name, entry.target.as_ref()),
            "app" => {
                if let Some(app) = window.application() {
                    gio::prelude::ActionGroupExt::activate_action(&app, name, entry.target.as_ref());
                }
            }
            _ => {}
        }
    }
}

/// Remove the invisible and control characters from `editor`'s selection,
/// or its whole text, saying how many there were.
fn zap_gremlins(editor: &EditorView) {
    use crate::editor::transforms as tx;
    let Some(buffer) = editor.text_buffer() else { return };
    let (start, end) = buffer.selection_bounds().unwrap_or((buffer.start_iter(), buffer.end_iter()));
    let found = buffer.text(&start, &end, true).chars().filter(|&c| tx::is_gremlin(c)).count();
    if found > 0 {
        editor.apply_transform(false, tx::zap_gremlins);
    }
    editor.notice(&match found {
        0 => "No invisible or control characters to remove".to_string(),
        1 => "Removed 1 invisible or control character".to_string(),
        n => format!("Removed {n} invisible or control characters"),
    });
}

/// The palette's entries for `window`, for tests.
#[cfg(test)]
pub(crate) fn palette_entries(window: &MainWindow) -> Vec<PaletteEntry> {
    let mut entries = Vec::new();
    if let Some(menu) = window.imp().menu_model.borrow().clone() {
        collect_menu(menu.upcast_ref(), "", &mut entries);
    }
    entries
}

fn filters_file() -> PathBuf {
    Settings::config_dir().join("recent_filters.json")
}

/// The filter commands used lately, newest first.
fn recent_filters() -> Vec<String> {
    std::fs::read_to_string(filters_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub(crate) fn remember_filter(line: &str) {
    let mut recent = recent_filters();
    recent.retain(|l| l != line);
    recent.insert(0, line.to_string());
    recent.truncate(10);
    let file = filters_file();
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&recent) {
        let _ = crate::config::write_file(&file, &text);
    }
}

