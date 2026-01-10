use crate::config::Settings;
use gtk4::prelude::*;
use gtk4::glib;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::RefCell;

pub struct PreferencesDialog {
    dialog: adw::PreferencesDialog,
    settings: RefCell<Settings>,
}

impl PreferencesDialog {
    pub fn new(window: &impl IsA<gtk4::Widget>) -> Self {
        let settings = Settings::load();
        let dialog = adw::PreferencesDialog::new();
        dialog.set_title("Preferences");

        let editor_page = adw::PreferencesPage::new();
        editor_page.set_title("Editor");
        editor_page.set_icon_name(Some("document-edit-symbolic"));

        let appearance_group = adw::PreferencesGroup::new();
        appearance_group.set_title("Appearance");

        let font_row = adw::ActionRow::builder()
            .title("Font")
            .subtitle(&settings.font_family)
            .build();

        let font_btn = gtk4::FontDialogButton::new(Some(gtk4::FontDialog::new()));
        let font_desc = pango::FontDescription::from_string(&settings.font_description());
        font_btn.set_font_desc(&font_desc);
        font_btn.set_valign(gtk4::Align::Center);
        font_row.add_suffix(&font_btn);
        appearance_group.add(&font_row);

        let scheme_row = adw::ComboRow::builder()
            .title("Color Scheme")
            .build();

        let schemes = gtk4::StringList::new(&[
            "Adwaita",
            "Adwaita-dark",
            "classic",
            "cobalt",
            "kate",
            "oblivion",
            "solarized-dark",
            "solarized-light",
            "tango",
        ]);
        scheme_row.set_model(Some(&schemes));

        let current_scheme = settings.color_scheme.as_str();
        for (i, s) in ["Adwaita", "Adwaita-dark", "classic", "cobalt", "kate",
                       "oblivion", "solarized-dark", "solarized-light", "tango"].iter().enumerate() {
            if *s == current_scheme {
                scheme_row.set_selected(i as u32);
                break;
            }
        }
        appearance_group.add(&scheme_row);

        let line_numbers_row = adw::SwitchRow::builder()
            .title("Show Line Numbers")
            .active(settings.show_line_numbers)
            .build();
        appearance_group.add(&line_numbers_row);

        let highlight_line_row = adw::SwitchRow::builder()
            .title("Highlight Current Line")
            .active(settings.highlight_current_line)
            .build();
        appearance_group.add(&highlight_line_row);

        let whitespace_row = adw::SwitchRow::builder()
            .title("Show Whitespace")
            .active(settings.show_whitespace)
            .build();
        appearance_group.add(&whitespace_row);

        let minimap_row = adw::SwitchRow::builder()
            .title("Show Minimap")
            .active(settings.show_minimap)
            .build();
        appearance_group.add(&minimap_row);

        editor_page.add(&appearance_group);

        let indentation_group = adw::PreferencesGroup::new();
        indentation_group.set_title("Indentation");

        let tab_width_row = adw::SpinRow::builder()
            .title("Tab Width")
            .adjustment(&gtk4::Adjustment::new(
                settings.tab_width as f64,
                1.0,
                16.0,
                1.0,
                4.0,
                0.0,
            ))
            .build();
        indentation_group.add(&tab_width_row);

        let use_spaces_row = adw::SwitchRow::builder()
            .title("Insert Spaces Instead of Tabs")
            .active(settings.use_spaces)
            .build();
        indentation_group.add(&use_spaces_row);

        let auto_indent_row = adw::SwitchRow::builder()
            .title("Auto Indent")
            .active(settings.auto_indent)
            .build();
        indentation_group.add(&auto_indent_row);

        editor_page.add(&indentation_group);

        let text_group = adw::PreferencesGroup::new();
        text_group.set_title("Text");

        let word_wrap_row = adw::SwitchRow::builder()
            .title("Word Wrap")
            .active(settings.word_wrap)
            .build();
        text_group.add(&word_wrap_row);

        let right_margin_row = adw::SwitchRow::builder()
            .title("Show Right Margin")
            .active(settings.show_right_margin)
            .build();
        text_group.add(&right_margin_row);

        let margin_pos_row = adw::SpinRow::builder()
            .title("Right Margin Position")
            .adjustment(&gtk4::Adjustment::new(
                settings.right_margin_position as f64,
                40.0,
                200.0,
                1.0,
                10.0,
                0.0,
            ))
            .build();
        indentation_group.add(&margin_pos_row);

        let bracket_match_row = adw::SwitchRow::builder()
            .title("Highlight Matching Brackets")
            .active(settings.bracket_matching)
            .build();
        text_group.add(&bracket_match_row);

        let auto_brackets_row = adw::SwitchRow::builder()
            .title("Auto-close Brackets")
            .active(settings.auto_close_brackets)
            .build();
        text_group.add(&auto_brackets_row);

        editor_page.add(&text_group);

        dialog.add(&editor_page);

        let files_page = adw::PreferencesPage::new();
        files_page.set_title("Files");
        files_page.set_icon_name(Some("folder-symbolic"));

        let save_group = adw::PreferencesGroup::new();
        save_group.set_title("Saving");

        let auto_save_row = adw::SwitchRow::builder()
            .title("Auto Save")
            .subtitle("Automatically save files after changes")
            .active(settings.auto_save)
            .build();
        save_group.add(&auto_save_row);

        let save_interval_row = adw::SpinRow::builder()
            .title("Auto Save Interval (seconds)")
            .adjustment(&gtk4::Adjustment::new(
                settings.auto_save_interval as f64,
                5.0,
                600.0,
                5.0,
                30.0,
                0.0,
            ))
            .build();
        save_group.add(&save_interval_row);

        files_page.add(&save_group);

        let session_group = adw::PreferencesGroup::new();
        session_group.set_title("Session");

        let session_restore_row = adw::SwitchRow::builder()
            .title("Restore Previous Session")
            .subtitle("Reopen files from the last session on startup")
            .active(settings.session_restore)
            .build();
        session_group.add(&session_restore_row);

        files_page.add(&session_group);

        dialog.add(&files_page);

        let pref_dialog = Self {
            dialog,
            settings: RefCell::new(settings),
        };

        pref_dialog.connect_changes(
            &font_btn,
            &scheme_row,
            &line_numbers_row,
            &highlight_line_row,
            &whitespace_row,
            &minimap_row,
            &tab_width_row,
            &use_spaces_row,
            &auto_indent_row,
            &word_wrap_row,
            &right_margin_row,
            &margin_pos_row,
            &bracket_match_row,
            &auto_brackets_row,
            &auto_save_row,
            &save_interval_row,
            &session_restore_row,
        );

        pref_dialog
    }

    fn connect_changes(
        &self,
        font_btn: &gtk4::FontDialogButton,
        scheme_row: &adw::ComboRow,
        line_numbers_row: &adw::SwitchRow,
        highlight_line_row: &adw::SwitchRow,
        whitespace_row: &adw::SwitchRow,
        minimap_row: &adw::SwitchRow,
        tab_width_row: &adw::SpinRow,
        use_spaces_row: &adw::SwitchRow,
        auto_indent_row: &adw::SwitchRow,
        word_wrap_row: &adw::SwitchRow,
        right_margin_row: &adw::SwitchRow,
        margin_pos_row: &adw::SpinRow,
        bracket_match_row: &adw::SwitchRow,
        auto_brackets_row: &adw::SwitchRow,
        auto_save_row: &adw::SwitchRow,
        save_interval_row: &adw::SpinRow,
        session_restore_row: &adw::SwitchRow,
    ) {
        let save_settings = || {
            let settings = Settings::load();
            if let Err(e) = settings.save() {
                log::error!("Failed to save settings: {}", e);
            }
        };

        font_btn.connect_font_desc_notify(move |btn| {
            let mut settings = Settings::load();
            if let Some(desc) = btn.font_desc() {
                if let Some(family) = desc.family() {
                    settings.font_family = family.to_string();
                }
                settings.font_size = (desc.size() / pango::SCALE) as u32;
                let _ = settings.save();
            }
        });

        let schemes = ["Adwaita", "Adwaita-dark", "classic", "cobalt", "kate",
                       "oblivion", "solarized-dark", "solarized-light", "tango"];
        scheme_row.connect_selected_notify(move |row| {
            let mut settings = Settings::load();
            let idx = row.selected() as usize;
            if idx < schemes.len() {
                settings.color_scheme = schemes[idx].to_string();
                let _ = settings.save();
            }
        });

        line_numbers_row.connect_active_notify(move |row| {
            let mut settings = Settings::load();
            settings.show_line_numbers = row.is_active();
            let _ = settings.save();
        });

        highlight_line_row.connect_active_notify(move |row| {
            let mut settings = Settings::load();
            settings.highlight_current_line = row.is_active();
            let _ = settings.save();
        });

        whitespace_row.connect_active_notify(move |row| {
            let mut settings = Settings::load();
            settings.show_whitespace = row.is_active();
            let _ = settings.save();
        });

        minimap_row.connect_active_notify(move |row| {
            let mut settings = Settings::load();
            settings.show_minimap = row.is_active();
            let _ = settings.save();
        });

        tab_width_row.connect_value_notify(move |row| {
            let mut settings = Settings::load();
            settings.tab_width = row.value() as u32;
            let _ = settings.save();
        });

        use_spaces_row.connect_active_notify(move |row| {
            let mut settings = Settings::load();
            settings.use_spaces = row.is_active();
            let _ = settings.save();
        });

        auto_indent_row.connect_active_notify(move |row| {
            let mut settings = Settings::load();
            settings.auto_indent = row.is_active();
            let _ = settings.save();
        });

        word_wrap_row.connect_active_notify(move |row| {
            let mut settings = Settings::load();
            settings.word_wrap = row.is_active();
            let _ = settings.save();
        });

        right_margin_row.connect_active_notify(move |row| {
            let mut settings = Settings::load();
            settings.show_right_margin = row.is_active();
            let _ = settings.save();
        });

        margin_pos_row.connect_value_notify(move |row| {
            let mut settings = Settings::load();
            settings.right_margin_position = row.value() as u32;
            let _ = settings.save();
        });

        bracket_match_row.connect_active_notify(move |row| {
            let mut settings = Settings::load();
            settings.bracket_matching = row.is_active();
            let _ = settings.save();
        });

        auto_brackets_row.connect_active_notify(move |row| {
            let mut settings = Settings::load();
            settings.auto_close_brackets = row.is_active();
            let _ = settings.save();
        });

        auto_save_row.connect_active_notify(move |row| {
            let mut settings = Settings::load();
            settings.auto_save = row.is_active();
            let _ = settings.save();
        });

        save_interval_row.connect_value_notify(move |row| {
            let mut settings = Settings::load();
            settings.auto_save_interval = row.value() as u32;
            let _ = settings.save();
        });

        session_restore_row.connect_active_notify(move |row| {
            let mut settings = Settings::load();
            settings.session_restore = row.is_active();
            let _ = settings.save();
        });
    }

    pub fn present(&self) {
        self.dialog.present(gtk4::Widget::NONE);
    }
}
