use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

use super::Settings;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionFile {
    pub path: PathBuf,
    pub cursor_line: i32,
    pub cursor_column: i32,
    pub scroll_position: f64,
    pub active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub files: Vec<SessionFile>,
    pub current_directory: Option<PathBuf>,
    pub split_state: Option<SplitState>,
    /// The project file of the project open at the end, if one was.
    #[serde(default)]
    pub project: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitState {
    pub orientation: SplitOrientation,
    pub position: i32,
    pub children: Vec<SplitChild>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SplitOrientation {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SplitChild {
    View { file_index: usize },
    Split(Box<SplitState>),
}

impl Session {
    pub fn session_file() -> PathBuf {
        Settings::config_dir().join("session.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::session_file())
    }

    pub fn load_from(path: &std::path::Path) -> Self {
        match fs::read_to_string(path) {
            Ok(content) => match serde_json::from_str(&content) {
                Ok(session) => return session,
                Err(e) => log::warn!("Failed to parse session file {:?}: {}", path, e),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("Failed to read session file {:?}: {}", path, e),
        }
        Self::default()
    }

    pub fn save(&self) -> Result<(), Box<dyn std::error::Error>> {
        self.save_to(&Self::session_file())
    }

    pub fn save_to(&self, path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let content = serde_json::to_string_pretty(self)?;
        super::write_file(path, &content)?;
        Ok(())
    }

    pub fn add_file(&mut self, path: PathBuf) {
        if !self.files.iter().any(|f| f.path == path) {
            self.files.push(SessionFile {
                path,
                cursor_line: 0,
                cursor_column: 0,
                scroll_position: 0.0,
                active: false,
            });
        }
    }

    #[allow(dead_code)] // part of the Session API, not currently called
    pub fn remove_file(&mut self, path: &PathBuf) {
        self.files.retain(|f| &f.path != path);
    }

    pub fn update_file(&mut self, path: &PathBuf, cursor_line: i32, cursor_column: i32, scroll_position: f64) {
        if let Some(file) = self.files.iter_mut().find(|f| &f.path == path) {
            file.cursor_line = cursor_line;
            file.cursor_column = cursor_column;
            file.scroll_position = scroll_position;
        }
    }

    pub fn set_active(&mut self, path: &PathBuf) {
        for file in &mut self.files {
            file.active = &file.path == path;
        }
    }
}
