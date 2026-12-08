use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

use super::Settings;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecentFiles {
    pub files: Vec<PathBuf>,
}

impl RecentFiles {
    pub fn recent_files_path() -> PathBuf {
        Settings::config_dir().join("recent_files.json")
    }

    pub fn load() -> Self {
        let path = Self::recent_files_path();
        if path.exists() {
            match fs::read_to_string(&path) {
                Ok(content) => {
                    match serde_json::from_str(&content) {
                        Ok(recent) => return recent,
                        Err(e) => {
                            log::warn!("Failed to parse recent files: {}", e);
                        }
                    }
                }
                Err(e) => {
                    log::warn!("Failed to read recent files: {}", e);
                }
            }
        }
        Self::default()
    }

    pub fn save(&self) -> Result<(), Box<dyn std::error::Error>> {
        let path = Self::recent_files_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let content = serde_json::to_string_pretty(self)?;
        super::write_file(&path, &content)?;
        Ok(())
    }

    pub fn add(&mut self, path: PathBuf, limit: usize) {
        // Remove if already exists (to move to front)
        self.files.retain(|p| p != &path);
        // Add to front
        self.files.insert(0, path);
        // Trim to limit
        self.files.truncate(limit);
    }

    #[allow(dead_code)] // part of the RecentFiles API, not currently called
    pub fn remove(&mut self, path: &PathBuf) {
        self.files.retain(|p| p != path);
    }

    pub fn clear(&mut self) {
        self.files.clear();
    }

    pub fn get_files(&self) -> &[PathBuf] {
        &self.files
    }
}
