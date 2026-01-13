use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub window_width: i32,
    pub window_height: i32,
    pub window_maximized: bool,
    pub sidebar_visible: bool,
    pub sidebar_width: i32,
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
    pub show_whitespace: bool,
    pub show_minimap: bool,
    pub auto_save: bool,
    pub auto_save_interval: u32,
    pub show_right_margin: bool,
    pub right_margin_position: u32,
    pub bracket_matching: bool,
    pub auto_close_brackets: bool,
    pub recent_files_limit: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            window_width: 1200,
            window_height: 800,
            window_maximized: false,
            sidebar_visible: true,
            sidebar_width: 250,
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
            show_whitespace: false,
            show_minimap: false,
            auto_save: false,
            auto_save_interval: 60,
            show_right_margin: false,
            right_margin_position: 80,
            bracket_matching: true,
            auto_close_brackets: true,
            recent_files_limit: 20,
        }
    }
}

impl Settings {
    pub fn config_dir() -> PathBuf {
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join("com.indomitusgroup.inditext")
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
        fs::write(&path, content)?;
        Ok(())
    }

    pub fn font_description(&self) -> String {
        format!("{} {}", self.font_family, self.font_size)
    }
}
