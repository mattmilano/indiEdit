use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// The user's preferences, stored in `settings.toml`.
///
/// Fields missing from the file take their default values, so a settings file
/// from an older version, which lacks newer fields, still loads instead of
/// being discarded wholesale.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub window_width: i32,
    pub window_height: i32,
    pub window_maximized: bool,
    /// Where the window was on the screen (on X11, where that can be known).
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
    pub sidebar_visible: bool,
    pub sidebar_width: i32,
    /// How wide the Markdown preview was last left, in pixels (0 until it
    /// has been shown).
    pub preview_width: i32,
    /// Show the sidebar on the window's right instead of its left.
    pub sidebar_on_right: bool,
    /// Show the header bar (the buttons above the menus); without it the
    /// desktop gives the window its own title bar.
    pub show_header_bar: bool,
    pub terminal_visible: bool,
    pub terminal_height: i32,
    pub show_line_numbers: bool,
    pub highlight_current_line: bool,
    pub tab_width: u32,
    pub use_spaces: bool,
    pub auto_indent: bool,
    pub word_wrap: bool,
    pub font_family: String,
    pub font_size: u32,
    pub color_scheme: String,
    pub session_restore: bool,
    /// The language new documents are highlighted as: a GtkSourceView
    /// language id such as "markdown", or empty for plain text.
    pub new_document_language: String,
    pub show_whitespace: bool,
    pub show_minimap: bool,
    pub auto_save: bool,
    pub auto_save_interval: u32,
    /// Close the window without asking about unsaved documents, keeping
    /// them (as drafts) for the next start.
    #[serde(default)]
    pub keep_unsaved_on_exit: bool,
    pub show_right_margin: bool,
    pub right_margin_position: u32,
    pub bracket_matching: bool,
    pub auto_close_brackets: bool,
    /// The opening brackets and quotes that close themselves, such as "([{".
    pub auto_close_pairs: String,
    /// Quotes close themselves in plain text and prose (Markdown...) too.
    pub auto_close_quotes_in_prose: bool,
    /// Typed with text selected, an opening bracket or quote puts the pair
    /// around it.
    pub auto_close_surround: bool,
    pub recent_files_limit: usize,
    /// Offer completions for words found in the open documents.
    pub word_completion: bool,
    /// Edit with Vim key bindings.
    pub vim_mode: bool,
    /// Match each file's existing indentation (tabs or spaces, and width).
    pub detect_indentation: bool,
    /// Apply settings from `.editorconfig` files.
    pub use_editorconfig: bool,
    /// Use language servers for completion, problems, and navigation.
    pub language_servers: bool,
    /// Mark lines changed since the last Git commit in the gutter.
    pub git_changes: bool,
    /// Expand snippet triggers with Tab, and offer snippets in completion.
    pub snippets: bool,
    /// Underline misspelled words as you type.
    pub spell_check: bool,
    /// The dictionary to check with, such as "en_GB"; empty for the one of
    /// the user's language.
    pub spell_language: String,
    /// The folder a file was last opened from with the Open dialog, where
    /// the next one starts.
    pub last_open_folder: Option<std::path::PathBuf>,
    /// Whether file dialogs show hidden files, as the user last left them.
    pub file_dialog_show_hidden: bool,
    /// Look once a day for a newer version of indiEdit (see `updates`).
    pub check_for_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            window_width: 1200,
            window_height: 800,
            window_maximized: false,
            window_x: None,
            window_y: None,
            sidebar_visible: true,
            sidebar_width: 250,
            preview_width: 0,
            sidebar_on_right: false,
            show_header_bar: true,
            terminal_visible: false,
            terminal_height: 200,
            show_line_numbers: true,
            highlight_current_line: true,
            tab_width: 4,
            use_spaces: true,
            auto_indent: true,
            word_wrap: false,
            font_family: "Monospace".to_string(),
            font_size: 12,
            color_scheme: "Adwaita-dark".to_string(),
            session_restore: true,
            new_document_language: String::new(),
            show_whitespace: false,
            show_minimap: false,
            auto_save: false,
            auto_save_interval: 60,
            keep_unsaved_on_exit: false,
            show_right_margin: false,
            right_margin_position: 80,
            bracket_matching: true,
            auto_close_brackets: true,
            auto_close_pairs: crate::editor::brackets::DEFAULT_OPENERS.to_string(),
            auto_close_quotes_in_prose: false,
            auto_close_surround: true,
            recent_files_limit: 20,
            word_completion: true,
            vim_mode: false,
            detect_indentation: true,
            use_editorconfig: true,
            language_servers: true,
            git_changes: true,
            snippets: true,
            spell_check: true,
            spell_language: String::new(),
            last_open_folder: None,
            file_dialog_show_hidden: false,
            check_for_updates: true,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// A configuration folder for tests, so they never touch the real one:
    /// each test thread's own (tests run side by side, and one switching the
    /// folder mustn't move another's), and for threads that set none a
    /// folder of this run's that no test looks into.
    static THREAD_CONFIG_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Keep this test thread's configuration in `dir` from now on.
#[cfg(test)]
pub fn use_config_dir(dir: PathBuf) {
    THREAD_CONFIG_DIR.with(|d| d.replace(Some(dir)));
}

impl Settings {
    pub fn config_dir() -> PathBuf {
        #[cfg(test)]
        {
            if let Some(dir) = THREAD_CONFIG_DIR.with(|d| d.borrow().clone()) {
                return dir;
            }
            return std::env::temp_dir().join(format!("indiedit-test-config-{}", std::process::id()));
        }
        #[allow(unreachable_code)]
        let base = crate::execution::host::user_folder("XDG_CONFIG_HOME", ".config").unwrap_or_else(|| PathBuf::from("."));
        base.join("indiedit")
    }

    pub fn config_file() -> PathBuf {
        Self::config_dir().join("settings.toml")
    }

    pub fn load() -> Self {
        let path = Self::config_file();
        if path.exists() {
            match fs::read_to_string(&path) {
                Ok(content) => {
                    match toml::from_str(&content) {
                        Ok(settings) => return settings,
                        Err(e) => {
                            log::warn!("Failed to parse settings file: {}", e);
                        }
                    }
                }
                Err(e) => {
                    log::warn!("Failed to read settings file: {}", e);
                }
            }
        }
        Self::default()
    }

    pub fn save(&self) -> Result<(), Box<dyn std::error::Error>> {
        let path = Self::config_file();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let content = toml::to_string_pretty(self)?;
        super::write_file(&path, &content)?;
        Ok(())
    }

    pub fn font_description(&self) -> String {
        format!("{} {}", self.font_family, self.font_size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_settings_files_keep_their_values() {
        // A file written before newer settings existed.
        let old = "font_size = 15\ntab_width = 2\nuse_spaces = false\n";
        let settings: Settings = toml::from_str(old).expect("old settings file loads");
        assert_eq!(settings.font_size, 15);
        assert_eq!(settings.tab_width, 2);
        assert!(!settings.use_spaces);
        assert!(settings.word_completion, "missing fields take their defaults");
    }

    #[test]
    fn settings_round_trip() {
        let mut settings = Settings::default();
        settings.vim_mode = true;
        let text = toml::to_string_pretty(&settings).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert!(back.vim_mode);
        assert_eq!(back.font_family, settings.font_family);
    }
}
