use crate::config::Settings;
use crate::ui::MainWindow;
use crate::utils::WidgetMarginExt;
use gtk4::prelude::*;
use gtk4::glib;
use std::cell::RefCell;
use std::rc::Rc;

pub struct PreferencesDialog {
    window: gtk4::Window,
}

impl PreferencesDialog {
    pub fn new(parent: &MainWindow) -> Self {
        let settings = Rc::new(RefCell::new(Settings::load()));
        let main_window = Rc::new(parent.clone());

        let window = gtk4::Window::builder()
            .title("Preferences")
            .default_width(500)
            .default_height(600)
            .modal(true)
            .resizable(true)
            .build();

        window.set_transient_for(Some(parent));

        let main_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        window.set_child(Some(&main_box));

        let notebook = gtk4::Notebook::new();
        notebook.set_vexpand(true);
        main_box.append(&notebook);

        Self::build_editor_page(&notebook, &settings, &main_window);
        Self::build_window_page(&notebook, &settings, &main_window);
        Self::build_files_page(&notebook, &settings);
        let shortcuts = crate::ui::shortcuts_page::ShortcutsPage::new(parent);
        notebook.append_page(shortcuts.widget(), Some(&gtk4::Label::new(Some("Shortcuts"))));
        // The page lives as long as the window.
        window.connect_close_request(move |_| {
            let _ = &shortcuts;
            glib::Propagation::Proceed
        });

        let button_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        button_box.set_halign(gtk4::Align::End);
        button_box.set_margin_all(12);

        let close_btn = gtk4::Button::with_label("Close");
        close_btn.add_css_class("suggested-action");
        button_box.append(&close_btn);

        main_box.append(&button_box);

        // Apply settings when closing the dialog
        let win = window.clone();
        let settings_for_close = settings.clone();
        let main_window_for_close = main_window.clone();
        close_btn.connect_clicked(move |_| {
            let s = settings_for_close.borrow();
            main_window_for_close.apply_settings(&s);
            win.close();
        });

        // Also apply when window is closed via other means (X button, etc.)
        let settings_for_destroy = settings.clone();
        let main_window_for_destroy = main_window.clone();
        window.connect_close_request(move |_| {
            let s = settings_for_destroy.borrow();
            main_window_for_destroy.apply_settings(&s);
            glib::Propagation::Proceed
        });

        Self { window }
    }

    fn build_editor_page(notebook: &gtk4::Notebook, settings: &Rc<RefCell<Settings>>, main_window: &Rc<MainWindow>) {
        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);

        let page = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
        page.set_margin_all(16);

        Self::build_appearance_section(&page, settings, main_window);
        Self::build_indentation_section(&page, settings);
        Self::build_text_section(&page, settings);
        Self::build_closing_section(&page, settings);

        scrolled.set_child(Some(&page));

        let label = gtk4::Label::new(Some("Editor"));
        notebook.append_page(&scrolled, Some(&label));
    }

    fn build_appearance_section(page: &gtk4::Box, settings: &Rc<RefCell<Settings>>, main_window: &Rc<MainWindow>) {
        let frame = gtk4::Frame::new(Some("Appearance"));
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        content.set_margin_all(12);

        let s = settings.borrow();

        let font_row = Self::create_row("Font:");
        let font_btn = gtk4::FontDialogButton::new(Some(gtk4::FontDialog::new()));
        let font_desc = pango::FontDescription::from_string(&s.font_description());
        font_btn.set_font_desc(&font_desc);
        font_row.append(&font_btn);
        content.append(&font_row);

        let settings_clone = settings.clone();
        let main_window_clone = main_window.clone();
        font_btn.connect_font_desc_notify(move |btn| {
            if let Some(desc) = btn.font_desc() {
                let mut s = settings_clone.borrow_mut();
                if let Some(family) = desc.family() {
                    s.font_family = family.to_string();
                }
                s.font_size = (desc.size() / pango::SCALE) as u32;
                let _ = s.save();
                // Apply font change immediately
                main_window_clone.apply_settings(&s);
            }
        });

        let scheme_row = Self::create_row("Color Scheme:");
        // Display names with light/dark indicators, and corresponding scheme IDs
        let scheme_display_names = [
            "Adwaita (Light)",
            "Adwaita Dark",
            "Cobalt (Dark)",
            "Kate (Light)",
            "Oblivion (Dark)",
            "Solarized Dark",
            "Solarized Light",
            "Classic (Light)",
            "Tango (Light)",
        ];
        let scheme_ids = [
            "Adwaita",
            "Adwaita-dark",
            "cobalt",
            "kate",
            "oblivion",
            "solarized-dark",
            "solarized-light",
            "classic",
            "tango",
        ];
        let scheme_list = gtk4::StringList::new(&scheme_display_names);
        let scheme_dropdown = gtk4::DropDown::new(Some(scheme_list), gtk4::Expression::NONE);

        let mut found_scheme = false;
        for (i, scheme_id) in scheme_ids.iter().enumerate() {
            if *scheme_id == s.color_scheme {
                scheme_dropdown.set_selected(i as u32);
                found_scheme = true;
                break;
            }
        }
        // Default to Adwaita Dark if current scheme not found
        if !found_scheme {
            scheme_dropdown.set_selected(1); // Adwaita Dark
        }
        scheme_row.append(&scheme_dropdown);
        content.append(&scheme_row);

        // Apply theme changes immediately
        let settings_clone = settings.clone();
        let main_window_clone = main_window.clone();
        scheme_dropdown.connect_selected_notify(move |dropdown| {
            let idx = dropdown.selected() as usize;
            if idx < scheme_ids.len() {
                let mut s = settings_clone.borrow_mut();
                let new_scheme = scheme_ids[idx].to_string();
                if s.color_scheme != new_scheme {
                    s.color_scheme = new_scheme;
                    let _ = s.save();
                    // Apply theme change immediately
                    main_window_clone.apply_settings(&s);
                }
            }
        });

        let line_numbers = gtk4::CheckButton::with_label("Show line numbers");
        line_numbers.set_active(s.show_line_numbers);
        content.append(&line_numbers);

        let settings_clone = settings.clone();
        line_numbers.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.show_line_numbers = btn.is_active();
            let _ = s.save();
        });

        let highlight_line = gtk4::CheckButton::with_label("Highlight current line");
        highlight_line.set_active(s.highlight_current_line);
        content.append(&highlight_line);

        let settings_clone = settings.clone();
        highlight_line.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.highlight_current_line = btn.is_active();
            let _ = s.save();
        });

        let show_whitespace = gtk4::CheckButton::with_label("Show whitespace characters");
        show_whitespace.set_active(s.show_whitespace);
        content.append(&show_whitespace);

        let settings_clone = settings.clone();
        show_whitespace.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.show_whitespace = btn.is_active();
            let _ = s.save();
        });

        let show_minimap = gtk4::CheckButton::with_label("Show minimap");
        show_minimap.set_active(s.show_minimap);
        content.append(&show_minimap);

        let settings_clone = settings.clone();
        show_minimap.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.show_minimap = btn.is_active();
            let _ = s.save();
        });

        frame.set_child(Some(&content));
        page.append(&frame);
    }

    fn build_indentation_section(page: &gtk4::Box, settings: &Rc<RefCell<Settings>>) {
        let frame = gtk4::Frame::new(Some("Indentation"));
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        content.set_margin_all(12);

        let s = settings.borrow();

        let tab_row = Self::create_row("Tab width:");
        let tab_spin = gtk4::SpinButton::with_range(1.0, 16.0, 1.0);
        tab_spin.set_value(s.tab_width as f64);
        tab_row.append(&tab_spin);
        content.append(&tab_row);

        let settings_clone = settings.clone();
        tab_spin.connect_value_changed(move |spin| {
            let mut s = settings_clone.borrow_mut();
            s.tab_width = spin.value() as u32;
            let _ = s.save();
        });

        let use_spaces = gtk4::CheckButton::with_label("Insert spaces instead of tabs");
        use_spaces.set_active(s.use_spaces);
        content.append(&use_spaces);

        let settings_clone = settings.clone();
        use_spaces.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.use_spaces = btn.is_active();
            let _ = s.save();
        });

        let auto_indent = gtk4::CheckButton::with_label("Enable auto-indent");
        auto_indent.set_active(s.auto_indent);
        content.append(&auto_indent);

        let settings_clone = settings.clone();
        auto_indent.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.auto_indent = btn.is_active();
            let _ = s.save();
        });

        Self::add_check(
            &content,
            settings,
            "Match the indentation each file already uses",
            s.detect_indentation,
            |s, on| s.detect_indentation = on,
        );
        Self::add_check(
            &content,
            settings,
            "Follow .editorconfig files",
            s.use_editorconfig,
            |s, on| s.use_editorconfig = on,
        );

        frame.set_child(Some(&content));
        page.append(&frame);
    }

    fn build_text_section(page: &gtk4::Box, settings: &Rc<RefCell<Settings>>) {
        let frame = gtk4::Frame::new(Some("Text"));
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        content.set_margin_all(12);

        let s = settings.borrow();

        let word_wrap = gtk4::CheckButton::with_label("Enable word wrap");
        word_wrap.set_active(s.word_wrap);
        content.append(&word_wrap);

        let settings_clone = settings.clone();
        word_wrap.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.word_wrap = btn.is_active();
            let _ = s.save();
        });

        let right_margin = gtk4::CheckButton::with_label("Show right margin");
        right_margin.set_active(s.show_right_margin);
        content.append(&right_margin);

        let settings_clone = settings.clone();
        right_margin.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.show_right_margin = btn.is_active();
            let _ = s.save();
        });

        let margin_row = Self::create_row("Right margin position:");
        let margin_spin = gtk4::SpinButton::with_range(40.0, 200.0, 1.0);
        margin_spin.set_value(s.right_margin_position as f64);
        margin_row.append(&margin_spin);
        content.append(&margin_row);

        let settings_clone = settings.clone();
        margin_spin.connect_value_changed(move |spin| {
            let mut s = settings_clone.borrow_mut();
            s.right_margin_position = spin.value() as u32;
            let _ = s.save();
        });

        let bracket_match = gtk4::CheckButton::with_label("Highlight matching brackets");
        bracket_match.set_active(s.bracket_matching);
        content.append(&bracket_match);

        let settings_clone = settings.clone();
        bracket_match.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.bracket_matching = btn.is_active();
            let _ = s.save();
        });


        Self::add_check(
            &content,
            settings,
            "Suggest completions from words in open documents",
            s.word_completion,
            |s, on| s.word_completion = on,
        );
        Self::add_check(
            &content,
            settings,
            "Use language servers (completion, problems, go to definition)",
            s.language_servers,
            |s, on| s.language_servers = on,
        );
        Self::add_check(
            &content,
            settings,
            "Expand snippets with Tab, and offer them in completion",
            s.snippets,
            |s, on| s.snippets = on,
        );
        Self::add_check(
            &content,
            settings,
            "Check spelling as you type (in code, comments and strings only)",
            s.spell_check,
            |s, on| s.spell_check = on,
        );
        Self::add_check(
            &content,
            settings,
            "Mark lines changed since the last Git commit",
            s.git_changes,
            |s, on| s.git_changes = on,
        );
        Self::add_check(
            &content,
            settings,
            "Vim key bindings (vi mode)",
            s.vim_mode,
            |s, on| s.vim_mode = on,
        );

        frame.set_child(Some(&content));
        page.append(&frame);
    }

    /// Brackets and quotes typed for the user: whether at all, which ones,
    /// around selected text, and in writing.
    fn build_closing_section(page: &gtk4::Box, settings: &Rc<RefCell<Settings>>) {
        use crate::editor::brackets::PAIRS;
        let frame = gtk4::Frame::new(Some("Brackets and Quotes"));
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        content.set_margin_all(12);
        let s = settings.borrow().clone();

        // A line of explanation under an option, lined up with its words.
        let hint = |text: &str| {
            let label = gtk4::Label::new(None);
            label.set_markup(&format!("<small>{}</small>", text));
            label.set_wrap(true);
            label.set_xalign(0.0);
            label.set_margin_start(28);
            label.add_css_class("dim-label");
            label
        };

        let enabled = gtk4::CheckButton::with_label("Type the closing bracket or quote for me");
        enabled.set_widget_name("close-brackets");
        enabled.set_active(s.auto_close_brackets);
        content.append(&enabled);
        content.append(&hint("Typing ( adds ) right after the cursor; typing ) there yourself just moves past it."));

        // The rest only matters while that is on.
        let options = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        options.set_margin_start(28);
        options.set_margin_top(6);
        let which = gtk4::Label::new(Some("Do it for:"));
        which.set_xalign(0.0);
        options.append(&which);
        let grid = gtk4::Grid::new();
        grid.set_column_spacing(24);
        grid.set_row_spacing(2);
        let names = ["Parentheses", "Square brackets", "Curly braces", "Double quotes", "Single quotes", "Backticks"];
        let checks: Rc<Vec<(char, gtk4::CheckButton)>> = Rc::new(
            PAIRS
                .iter()
                .zip(names)
                .enumerate()
                .map(|(i, (&(open, close), name))| {
                    let label = gtk4::Label::new(None);
                    label.set_markup(&format!(
                        "<tt>{} {}</tt>  {}",
                        glib::markup_escape_text(&open.to_string()),
                        glib::markup_escape_text(&close.to_string()),
                        name
                    ));
                    let check = gtk4::CheckButton::new();
                    check.set_child(Some(&label));
                    check.set_widget_name(&format!("close-{}", open));
                    check.set_active(s.auto_close_pairs.contains(open));
                    // Brackets in the first column, quotes in the second.
                    grid.attach(&check, (i / 3) as i32, (i % 3) as i32, 1, 1);
                    (open, check)
                })
                .collect(),
        );
        options.append(&grid);

        let surround = gtk4::CheckButton::with_label("Wrap selected text in the pair");
        surround.set_widget_name("close-around-selection");
        surround.set_margin_top(6);
        surround.set_active(s.auto_close_surround);
        options.append(&surround);
        options.append(&hint("With a word selected, typing [ turns it into [word] instead of replacing it."));

        let prose = gtk4::CheckButton::with_label("Also add closing quotes in plain text and Markdown");
        prose.set_widget_name("close-quotes-in-prose");
        prose.set_margin_top(6);
        prose.set_active(s.auto_close_quotes_in_prose);
        options.append(&prose);
        options.append(&hint(
            "When this is off, quotes typed in plain text and prose (Markdown, LaTeX\u{2026}) are left alone, \
             as there they are mostly apostrophes. A quote typed right after a letter, as in don\u{2019}t, is \
             never closed, whatever this says.",
        ));
        options.set_sensitive(s.auto_close_brackets);
        content.append(&options);

        let settings_clone = settings.clone();
        let options_clone = options.clone();
        enabled.connect_toggled(move |check| {
            options_clone.set_sensitive(check.is_active());
            let mut s = settings_clone.borrow_mut();
            s.auto_close_brackets = check.is_active();
            let _ = s.save();
        });
        for (_, check) in checks.iter() {
            let (settings_clone, checks) = (settings.clone(), checks.clone());
            check.connect_toggled(move |_| {
                let mut s = settings_clone.borrow_mut();
                s.auto_close_pairs = checks.iter().filter(|(_, c)| c.is_active()).map(|(open, _)| *open).collect();
                let _ = s.save();
            });
        }
        let settings_clone = settings.clone();
        surround.connect_toggled(move |check| {
            let mut s = settings_clone.borrow_mut();
            s.auto_close_surround = check.is_active();
            let _ = s.save();
        });
        let settings_clone = settings.clone();
        prose.connect_toggled(move |check| {
            let mut s = settings_clone.borrow_mut();
            s.auto_close_quotes_in_prose = check.is_active();
            let _ = s.save();
        });

        frame.set_child(Some(&content));
        page.append(&frame);
    }

    /// A check box bound to one setting, saved as soon as it changes.
    fn add_check(
        content: &gtk4::Box,
        settings: &Rc<RefCell<Settings>>,
        label: &str,
        value: bool,
        apply: fn(&mut Settings, bool),
    ) {
        let check = gtk4::CheckButton::with_label(label);
        check.set_active(value);
        content.append(&check);
        let settings = settings.clone();
        check.connect_toggled(move |btn| {
            let mut s = settings.borrow_mut();
            apply(&mut s, btn.is_active());
            let _ = s.save();
        });
    }

    fn build_window_page(notebook: &gtk4::Notebook, settings: &Rc<RefCell<Settings>>, main_window: &Rc<MainWindow>) {
        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        let page = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
        page.set_margin_all(16);

        let frame = gtk4::Frame::new(Some("Layout"));
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        content.set_margin_all(12);

        let side_row = Self::create_row("Sidebar position:");
        let side = gtk4::DropDown::from_strings(&["Left", "Right"]);
        side.set_selected(settings.borrow().sidebar_on_right as u32);
        side_row.append(&side);
        content.append(&side_row);
        let settings_clone = settings.clone();
        let main_window_clone = main_window.clone();
        side.connect_selected_notify(move |side| {
            let on_right = side.selected() == 1;
            let mut s = settings_clone.borrow_mut();
            s.sidebar_on_right = on_right;
            let _ = s.save();
            main_window_clone.place_sidebar(on_right);
        });

        let header = gtk4::CheckButton::with_label("Show the header bar (the buttons above the menus)");
        header.set_active(settings.borrow().show_header_bar);
        content.append(&header);
        let settings_clone = settings.clone();
        let main_window_clone = main_window.clone();
        header.connect_toggled(move |check| {
            let mut s = settings_clone.borrow_mut();
            s.show_header_bar = check.is_active();
            let _ = s.save();
            main_window_clone.show_header_bar(s.show_header_bar);
            // The window comes back in front: keep Preferences above it.
            if let Some(preferences) = check.root().and_downcast::<gtk4::Window>() {
                preferences.present();
            }
        });

        frame.set_child(Some(&content));
        page.append(&frame);
        scrolled.set_child(Some(&page));
        notebook.append_page(&scrolled, Some(&gtk4::Label::new(Some("Window"))));
    }

    fn build_files_page(notebook: &gtk4::Notebook, settings: &Rc<RefCell<Settings>>) {
        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);

        let page = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
        page.set_margin_all(16);

        Self::build_new_documents_section(&page, settings);
        Self::build_saving_section(&page, settings);
        Self::build_session_section(&page, settings);
        if !crate::execution::host::is_outside() {
            Self::build_updates_section(&page, settings);
        }
        Self::build_trust_section(&page);

        scrolled.set_child(Some(&page));

        let label = gtk4::Label::new(Some("Files"));
        notebook.append_page(&scrolled, Some(&label));
    }

    fn build_new_documents_section(page: &gtk4::Box, settings: &Rc<RefCell<Settings>>) {
        use crate::ui::language_picker::languages;
        let frame = gtk4::Frame::new(Some("New Documents"));
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        content.set_margin_all(12);

        let row = Self::create_row("Language:");
        let entries = languages();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        let dropdown = gtk4::DropDown::from_strings(&names);
        // Typing finds a language.
        dropdown.set_expression(Some(gtk4::PropertyExpression::new(
            gtk4::StringObject::static_type(),
            None::<gtk4::Expression>,
            "string",
        )));
        dropdown.set_enable_search(true);
        dropdown.set_search_match_mode(gtk4::StringFilterMatchMode::Substring);
        let current = settings.borrow().new_document_language.clone();
        let index = entries.iter().position(|e| e.id.as_deref().unwrap_or("") == current).unwrap_or(0);
        dropdown.set_selected(index as u32);
        row.append(&dropdown);
        content.append(&row);
        let settings_clone = settings.clone();
        dropdown.connect_selected_notify(move |dropdown| {
            let Some(entry) = entries.get(dropdown.selected() as usize) else { return };
            let mut s = settings_clone.borrow_mut();
            s.new_document_language = entry.id.clone().unwrap_or_default();
            let _ = s.save();
        });

        frame.set_child(Some(&content));
        page.append(&frame);
    }

    fn build_saving_section(page: &gtk4::Box, settings: &Rc<RefCell<Settings>>) {
        let frame = gtk4::Frame::new(Some("Saving"));
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        content.set_margin_all(12);

        let s = settings.borrow();

        let auto_save = gtk4::CheckButton::with_label("Enable auto-save");
        auto_save.set_active(s.auto_save);
        content.append(&auto_save);

        let settings_clone = settings.clone();
        auto_save.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.auto_save = btn.is_active();
            let _ = s.save();
        });

        let interval_row = Self::create_row("Auto-save interval (seconds):");
        let interval_spin = gtk4::SpinButton::with_range(5.0, 600.0, 5.0);
        interval_spin.set_value(s.auto_save_interval as f64);
        interval_row.append(&interval_spin);
        content.append(&interval_row);

        let settings_clone = settings.clone();
        interval_spin.connect_value_changed(move |spin| {
            let mut s = settings_clone.borrow_mut();
            s.auto_save_interval = spin.value() as u32;
            let _ = s.save();
        });

        frame.set_child(Some(&content));
        page.append(&frame);
    }

    fn build_session_section(page: &gtk4::Box, settings: &Rc<RefCell<Settings>>) {
        let frame = gtk4::Frame::new(Some("Session"));
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        content.set_margin_all(12);

        let s = settings.borrow();

        let restore_session = gtk4::CheckButton::with_label("Restore previous session on startup");
        restore_session.set_active(s.session_restore);
        content.append(&restore_session);

        let settings_clone = settings.clone();
        restore_session.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.session_restore = btn.is_active();
            let _ = s.save();
        });

        let keep_unsaved = gtk4::CheckButton::with_label("Keep unsaved documents on exit without asking");
        keep_unsaved.set_active(s.keep_unsaved_on_exit);
        content.append(&keep_unsaved);

        let settings_clone = settings.clone();
        keep_unsaved.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.keep_unsaved_on_exit = btn.is_active();
            let _ = s.save();
        });

        frame.set_child(Some(&content));
        page.append(&frame);
    }

    fn build_updates_section(page: &gtk4::Box, settings: &Rc<RefCell<Settings>>) {
        let frame = gtk4::Frame::new(Some("Updates"));
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        content.set_margin_all(12);

        let check = gtk4::CheckButton::with_label("Check for a new version of indiEdit once a day");
        check.set_active(settings.borrow().check_for_updates);
        content.append(&check);
        let settings_clone = settings.clone();
        check.connect_toggled(move |btn| {
            let mut s = settings_clone.borrow_mut();
            s.check_for_updates = btn.is_active();
            let _ = s.save();
        });

        let about = gtk4::Label::new(Some(
            "indiEdit reads a short file from indomitusgroup.com saying which version is the newest. \
             Nothing about you or your documents is sent, and nothing is installed: a new version is \
             offered with a link to its download page. Help \u{25b8} Check for Updates looks whenever you ask.",
        ));
        about.set_wrap(true);
        about.set_xalign(0.0);
        about.set_max_width_chars(60);
        about.add_css_class("dim-label");
        content.append(&about);

        frame.set_child(Some(&content));
        page.append(&frame);
    }

    /// The Trusted Folders section alone, for tests.
    #[cfg(test)]
    pub(crate) fn trust_section_for_test() -> gtk4::Box {
        let page = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        Self::build_trust_section(&page);
        page
    }

    /// The folders whose code-running language servers may start (see
    /// `config::trust`), each with a button to stop trusting it.
    fn build_trust_section(page: &gtk4::Box) {
        let frame = gtk4::Frame::new(Some("Trusted Folders"));
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        content.set_margin_all(12);
        let about = gtk4::Label::new(Some(
            "Language servers that can run a project's own code (rust-analyzer running build scripts, for one) \
             start only in these folders and the folders inside them. A document elsewhere offers to add its folder.",
        ));
        about.set_wrap(true);
        about.set_xalign(0.0);
        about.set_max_width_chars(60);
        about.add_css_class("dim-label");
        content.append(&about);
        let list = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        content.append(&list);
        fn fill(list: &gtk4::Box) {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let folders = crate::config::trust::trusted();
            if folders.is_empty() {
                let none = gtk4::Label::new(Some("None yet."));
                none.set_xalign(0.0);
                list.append(&none);
            }
            for folder in folders {
                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                let name = gtk4::Label::new(Some(&folder.display().to_string()));
                name.set_xalign(0.0);
                name.set_hexpand(true);
                name.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
                name.set_tooltip_text(Some(&folder.display().to_string()));
                let forget = gtk4::Button::with_label("Forget");
                let refill = list.clone();
                forget.connect_clicked(move |_| {
                    crate::lsp::manager().forget_folder(&folder);
                    fill(&refill);
                });
                row.append(&name);
                row.append(&forget);
                list.append(&row);
            }
        }
        fill(&list);
        // Folders trusted while the window is open show when it's next shown.
        let refill = list.clone();
        list.connect_map(move |_| fill(&refill));
        frame.set_child(Some(&content));
        page.append(&frame);
    }

    fn create_row(label_text: &str) -> gtk4::Box {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let label = gtk4::Label::new(Some(label_text));
        label.set_halign(gtk4::Align::Start);
        label.set_hexpand(true);
        row.append(&label);
        row
    }

    pub fn present(&self) {
        self.window.present();
    }
}
