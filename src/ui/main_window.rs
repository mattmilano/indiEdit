use crate::app::IndiTextApp;
use crate::config::{Session, Settings};
use crate::editor::EditorView;
use crate::ui::{PreferencesDialog, SearchBar, SearchDialog, Sidebar, StatusBar, TabView, TerminalPanel};
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use std::cell::RefCell;
use std::path::Path;

glib::wrapper! {
    pub struct MainWindow(ObjectSubclass<imp::MainWindow>)
        @extends gtk4::ApplicationWindow, gtk4::Window, gtk4::Widget,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl MainWindow {
    pub fn new(app: &IndiTextApp, settings: &Settings) -> Self {
        let window: Self = glib::Object::builder()
            .property("application", app)
            .build();

        window.setup_ui(settings);
        window.setup_actions();
        window.restore_state(settings);
        window.restore_session(settings);
        window.setup_auto_save();

        window
    }

    fn setup_ui(&self, settings: &Settings) {
        self.set_title(Some("indiText"));
        self.set_default_size(settings.window_width, settings.window_height);

        if settings.window_maximized {
            self.maximize();
        }

        let main_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        self.set_child(Some(&main_box));

        let header = self.create_header_bar();
        self.set_titlebar(Some(&header));

        let menubar = self.create_menu_bar();
        main_box.append(&menubar);

        let content_paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
        content_paned.set_vexpand(true);
        main_box.append(&content_paned);

        let sidebar = Sidebar::new();
        sidebar.set_width_request(settings.sidebar_width);
        content_paned.set_start_child(Some(&sidebar));
        content_paned.set_resize_start_child(false);
        content_paned.set_shrink_start_child(false);
        sidebar.set_visible(settings.sidebar_visible);

        let right_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        content_paned.set_end_child(Some(&right_box));

        let editor_terminal_paned = gtk4::Paned::new(gtk4::Orientation::Vertical);
        editor_terminal_paned.set_vexpand(true);
        right_box.append(&editor_terminal_paned);

        let editor_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        editor_box.set_vexpand(true);

        let search_bar = SearchBar::new();
        editor_box.append(&search_bar);

        let tab_view = TabView::new(settings);
        tab_view.set_vexpand(true);
        editor_box.append(&tab_view);

        editor_terminal_paned.set_start_child(Some(&editor_box));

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
        self.imp().status_bar.replace(Some(status_bar));
        self.imp().content_paned.replace(Some(content_paned));
        self.imp().editor_terminal_paned.replace(Some(editor_terminal_paned));

        self.connect_sidebar_signals();
    }

    fn create_header_bar(&self) -> gtk4::HeaderBar {
        let header = gtk4::HeaderBar::new();

        let new_btn = gtk4::Button::from_icon_name("document-new-symbolic");
        new_btn.set_tooltip_text(Some("New File (Ctrl+N)"));
        new_btn.set_action_name(Some("win.new-file"));
        header.pack_start(&new_btn);

        let open_btn = gtk4::Button::from_icon_name("document-open-symbolic");
        open_btn.set_tooltip_text(Some("Open File (Ctrl+O)"));
        open_btn.set_action_name(Some("win.open-file"));
        header.pack_start(&open_btn);

        let save_btn = gtk4::Button::from_icon_name("document-save-symbolic");
        save_btn.set_tooltip_text(Some("Save (Ctrl+S)"));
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
        edit_section.append(Some("Go to Line..."), Some("win.goto-line"));
        menu.append_section(None, &edit_section);

        let view_section = gio::Menu::new();
        view_section.append(Some("Toggle Sidebar"), Some("win.toggle-sidebar"));
        view_section.append(Some("Toggle Terminal"), Some("win.toggle-terminal"));
        view_section.append(Some("Split Horizontally"), Some("win.split-horizontal"));
        view_section.append(Some("Split Vertically"), Some("win.split-vertical"));
        menu.append_section(None, &view_section);

        let app_section = gio::Menu::new();
        app_section.append(Some("Preferences"), Some("app.preferences"));
        app_section.append(Some("Keyboard Shortcuts"), Some("win.show-shortcuts"));
        app_section.append(Some("About indiText"), Some("app.about"));
        menu.append_section(None, &app_section);

        menu_btn.set_menu_model(Some(&menu));
        header.pack_end(&menu_btn);

        header
    }

    fn create_menu_bar(&self) -> gtk4::PopoverMenuBar {
        let menu = gio::Menu::new();

        // File menu
        let file_menu = gio::Menu::new();
        file_menu.append(Some("New"), Some("win.new-file"));
        file_menu.append(Some("New Window"), Some("app.new-window"));
        file_menu.append(Some("Open..."), Some("win.open-file"));

        let file_save_section = gio::Menu::new();
        file_save_section.append(Some("Save"), Some("win.save-file"));
        file_save_section.append(Some("Save As..."), Some("win.save-file-as"));
        file_menu.append_section(None, &file_save_section);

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
        edit_clipboard.append(Some("Paste"), Some("win.paste"));
        edit_menu.append_section(None, &edit_clipboard);

        let edit_selection = gio::Menu::new();
        edit_selection.append(Some("Select All"), Some("win.select-all"));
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

        let edit_prefs = gio::Menu::new();
        edit_prefs.append(Some("Preferences"), Some("app.preferences"));
        edit_menu.append_section(None, &edit_prefs);

        menu.append_submenu(Some("Edit"), &edit_menu);

        // Search menu
        let search_menu = gio::Menu::new();
        search_menu.append(Some("Find..."), Some("win.find"));
        search_menu.append(Some("Find and Replace..."), Some("win.find-replace"));
        search_menu.append(Some("Find in Files..."), Some("win.find-in-files"));

        let search_nav = gio::Menu::new();
        search_nav.append(Some("Go to Line..."), Some("win.goto-line"));
        search_menu.append_section(None, &search_nav);

        menu.append_submenu(Some("Search"), &search_menu);

        // View menu
        let view_menu = gio::Menu::new();
        view_menu.append(Some("Toggle Sidebar"), Some("win.toggle-sidebar"));
        view_menu.append(Some("Toggle Terminal"), Some("win.toggle-terminal"));

        let view_split = gio::Menu::new();
        view_split.append(Some("Split Horizontally"), Some("win.split-horizontal"));
        view_split.append(Some("Split Vertically"), Some("win.split-vertical"));
        view_menu.append_section(None, &view_split);

        let view_zoom = gio::Menu::new();
        view_zoom.append(Some("Zoom In"), Some("win.zoom-in"));
        view_zoom.append(Some("Zoom Out"), Some("win.zoom-out"));
        view_zoom.append(Some("Reset Zoom"), Some("win.zoom-reset"));
        view_menu.append_section(None, &view_zoom);

        menu.append_submenu(Some("View"), &view_menu);

        // Help menu
        let help_menu = gio::Menu::new();
        help_menu.append(Some("Keyboard Shortcuts"), Some("win.show-shortcuts"));
        help_menu.append(Some("About indiText"), Some("app.about"));
        menu.append_submenu(Some("Help"), &help_menu);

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

        let action_goto_line = gio::ActionEntry::builder("goto-line")
            .activate(|win: &Self, _, _| {
                win.show_goto_line();
            })
            .build();

        let action_toggle_sidebar = gio::ActionEntry::builder("toggle-sidebar")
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

        self.add_action_entries([
            action_new,
            action_open,
            action_save,
            action_save_as,
            action_close_tab,
            action_find,
            action_find_replace,
            action_find_in_files,
            action_goto_line,
            action_toggle_sidebar,
            action_toggle_terminal,
            action_split_h,
            action_split_v,
            action_next_tab,
            action_prev_tab,
            action_show_shortcuts,
            action_zoom_in,
            action_zoom_out,
            action_zoom_reset,
            action_undo,
            action_redo,
            action_cut,
            action_copy,
            action_paste,
            action_select_all,
            action_duplicate_line,
            action_delete_line,
            action_move_line_up,
            action_move_line_down,
            action_toggle_comment,
            action_indent,
            action_unindent,
        ]);
    }

    fn editor_action<F: Fn(&EditorView)>(&self, f: F) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            if let Some(editor) = tab_view.current_editor() {
                f(&editor);
            }
        }
    }

    fn connect_sidebar_signals(&self) {
        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            let window = self.clone();
            sidebar.connect_file_activated(move |path| {
                window.open_file(&path);
            });
        }
    }

    fn restore_state(&self, _settings: &Settings) {
        self.connect_close_request(move |win| {
            win.save_state();
            glib::Propagation::Proceed
        });
    }

    fn restore_session(&self, settings: &Settings) {
        if !settings.session_restore {
            self.new_file();
            return;
        }

        let session = Session::load();
        if session.files.is_empty() {
            self.new_file();
            return;
        }

        for file in &session.files {
            if file.path.exists() {
                self.open_file(&file.path);
            }
        }

        if let Some(active) = session.files.iter().find(|f| f.active) {
            self.focus_file(&active.path);
        }
    }

    fn save_state(&self) {
        let mut settings = Settings::load();

        let (width, height) = self.default_size();
        settings.window_width = width;
        settings.window_height = height;
        settings.window_maximized = self.is_maximized();

        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            settings.sidebar_visible = sidebar.is_visible();
        }

        if let Some(terminal) = self.imp().terminal.borrow().as_ref() {
            settings.terminal_visible = terminal.is_visible();
        }

        if let Err(e) = settings.save() {
            log::error!("Failed to save settings: {}", e);
        }

        self.save_session();
    }

    fn save_session(&self) {
        let mut session = Session::default();

        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            for (path, _) in tab_view.open_files() {
                session.add_file(path.clone());
            }
            if let Some(path) = tab_view.current_file_path() {
                session.set_active(&path);
            }
        }

        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            session.current_directory = sidebar.current_directory();
        }

        if let Err(e) = session.save() {
            log::error!("Failed to save session: {}", e);
        }
    }

    pub fn new_file(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.add_new_file();
        }
    }

    pub fn open_file(&self, path: &Path) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.open_file(path);
        }
        self.update_status_bar();
    }

    fn focus_file(&self, path: &Path) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.focus_file(path);
        }
    }

    fn show_open_dialog(&self) {
        // Create filters
        let all_filter = gtk4::FileFilter::new();
        all_filter.set_name(Some("All Files"));
        all_filter.add_pattern("*");

        let text_filter = gtk4::FileFilter::new();
        text_filter.set_name(Some("Text Files"));
        text_filter.add_mime_type("text/plain");
        text_filter.add_mime_type("text/*");
        text_filter.add_pattern("*.txt");
        text_filter.add_pattern("*.md");
        text_filter.add_pattern("*.markdown");
        text_filter.add_pattern("*.rst");
        text_filter.add_pattern("*.log");

        let code_filter = gtk4::FileFilter::new();
        code_filter.set_name(Some("Source Code"));
        code_filter.add_mime_type("text/x-c");
        code_filter.add_mime_type("text/x-c++src");
        code_filter.add_mime_type("text/x-java");
        code_filter.add_mime_type("text/x-python");
        code_filter.add_mime_type("text/x-rust");
        code_filter.add_mime_type("text/javascript");
        code_filter.add_mime_type("application/javascript");
        code_filter.add_mime_type("application/json");
        code_filter.add_mime_type("text/html");
        code_filter.add_mime_type("text/css");
        code_filter.add_mime_type("text/xml");
        code_filter.add_mime_type("application/xml");
        code_filter.add_mime_type("application/x-shellscript");
        code_filter.add_mime_type("application/toml");
        code_filter.add_mime_type("application/x-yaml");
        code_filter.add_pattern("*.rs");
        code_filter.add_pattern("*.py");
        code_filter.add_pattern("*.js");
        code_filter.add_pattern("*.ts");
        code_filter.add_pattern("*.tsx");
        code_filter.add_pattern("*.jsx");
        code_filter.add_pattern("*.c");
        code_filter.add_pattern("*.cpp");
        code_filter.add_pattern("*.h");
        code_filter.add_pattern("*.hpp");
        code_filter.add_pattern("*.java");
        code_filter.add_pattern("*.go");
        code_filter.add_pattern("*.rb");
        code_filter.add_pattern("*.php");
        code_filter.add_pattern("*.sh");
        code_filter.add_pattern("*.bash");
        code_filter.add_pattern("*.zsh");
        code_filter.add_pattern("*.toml");
        code_filter.add_pattern("*.yaml");
        code_filter.add_pattern("*.yml");
        code_filter.add_pattern("*.json");
        code_filter.add_pattern("*.html");
        code_filter.add_pattern("*.css");
        code_filter.add_pattern("*.scss");
        code_filter.add_pattern("*.xml");
        code_filter.add_pattern("*.vue");
        code_filter.add_pattern("*.svelte");

        let filters = gio::ListStore::new::<gtk4::FileFilter>();
        filters.append(&all_filter);
        filters.append(&text_filter);
        filters.append(&code_filter);

        // Get initial folder from sidebar or home directory
        let initial_folder = if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            if let Some(dir) = sidebar.current_directory() {
                Some(gio::File::for_path(&dir))
            } else {
                dirs::home_dir().map(|p| gio::File::for_path(&p))
            }
        } else {
            dirs::home_dir().map(|p| gio::File::for_path(&p))
        };

        let mut builder = gtk4::FileDialog::builder()
            .title("Open File")
            .modal(true)
            .filters(&filters)
            .default_filter(&all_filter);

        if let Some(folder) = initial_folder {
            builder = builder.initial_folder(&folder);
        }

        let dialog = builder.build();

        let window = self.clone();
        dialog.open_multiple(Some(&self.clone()), gio::Cancellable::NONE, move |result| {
            if let Ok(files) = result {
                for i in 0..files.n_items() {
                    if let Some(file) = files.item(i).and_downcast::<gio::File>() {
                        if let Some(path) = file.path() {
                            window.open_file(&path);
                        }
                    }
                }
            }
        });
    }

    fn save_current_file(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            if let Some(path) = tab_view.current_file_path() {
                tab_view.save_file(&path);
            } else {
                self.show_save_as_dialog();
            }
        }
    }

    fn show_save_as_dialog(&self) {
        let initial_folder = if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            if let Some(dir) = sidebar.current_directory() {
                Some(gio::File::for_path(&dir))
            } else {
                dirs::home_dir().map(|p| gio::File::for_path(&p))
            }
        } else {
            dirs::home_dir().map(|p| gio::File::for_path(&p))
        };

        let mut builder = gtk4::FileDialog::builder()
            .title("Save As")
            .modal(true);

        if let Some(folder) = initial_folder {
            builder = builder.initial_folder(&folder);
        }

        let dialog = builder.build();

        let window = self.clone();
        dialog.save(Some(&self.clone()), gio::Cancellable::NONE, move |result| {
            if let Ok(file) = result {
                if let Some(path) = file.path() {
                    if let Some(tab_view) = window.imp().tab_view.borrow().as_ref() {
                        tab_view.save_file_as(&path);
                    }
                }
            }
        });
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
        let dialog = SearchDialog::new(self);
        dialog.present();
    }

    fn show_goto_line(&self) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.show_goto_line_dialog(self);
        }
    }

    fn toggle_sidebar(&self) {
        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            sidebar.set_visible(!sidebar.is_visible());
        }
    }

    fn toggle_terminal(&self) {
        if let Some(terminal) = self.imp().terminal.borrow().as_ref() {
            let visible = !terminal.is_visible();
            terminal.set_visible(visible);
            if visible {
                terminal.grab_focus();
            }
        }
    }

    fn split_view(&self, orientation: gtk4::Orientation) {
        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.split(orientation);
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
    }

    fn zoom_reset(&self) {
        let mut settings = Settings::load();
        settings.font_size = 12;
        let _ = settings.save();

        if let Some(tab_view) = self.imp().tab_view.borrow().as_ref() {
            tab_view.update_font(&settings);
        }
    }

    fn show_shortcuts_dialog(&self) {
        let builder = gtk4::Builder::from_string(include_str!("shortcuts.ui"));
        if let Some(dialog) = builder.object::<gtk4::ShortcutsWindow>("shortcuts") {
            dialog.set_transient_for(Some(self));
            dialog.present();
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
        // Reconfigure auto-save timer when settings change
        self.setup_auto_save();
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
            for (path, editor) in tab_view.open_files() {
                if editor.is_modified() {
                    // Only auto-save files that have been saved before (have a path)
                    if path.exists() || !path.to_string_lossy().starts_with("Untitled") {
                        tab_view.save_file(&path);
                        log::debug!("Auto-saved: {:?}", path);
                    }
                }
            }
        }
    }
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
        pub editor_terminal_paned: RefCell<Option<gtk4::Paned>>,
        pub auto_save_source_id: RefCell<Option<glib::SourceId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MainWindow {
        const NAME: &'static str = "IndiTextMainWindow";
        type Type = super::MainWindow;
        type ParentType = gtk4::ApplicationWindow;
    }

    impl ObjectImpl for MainWindow {}
    impl WidgetImpl for MainWindow {}
    impl WindowImpl for MainWindow {}
    impl ApplicationWindowImpl for MainWindow {}
}
