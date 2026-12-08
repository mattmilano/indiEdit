//! Build and run commands the user has set for particular projects, stored in
//! `build_commands.toml` in the configuration folder and keyed by the
//! project's folder.

use crate::editor::build::Commands;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::Settings;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Saved {
    #[serde(default)]
    build: String,
    #[serde(default)]
    run: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BuildCommands {
    #[serde(default)]
    projects: BTreeMap<String, Saved>,
}

impl BuildCommands {
    pub fn path() -> PathBuf {
        Settings::config_dir().join("build_commands.toml")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                log::warn!("Ignoring unreadable {:?}: {}", path, e);
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<(), Box<dyn std::error::Error>> {
        self.save_to(&Self::path())
    }

    fn save_to(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        super::write_file(path, &toml::to_string_pretty(self)?)?;
        Ok(())
    }

    /// The commands set for the project at `root`, if any.
    pub fn get(&self, root: &Path) -> Option<Commands> {
        self.projects
            .get(&root.to_string_lossy().to_string())
            .map(|s| Commands { build: s.build.clone(), run: s.run.clone() })
    }

    /// Set the commands for `root`, or with `None` go back to the defaults.
    pub fn set(&mut self, root: &Path, commands: Option<Commands>) {
        let key = root.to_string_lossy().to_string();
        match commands {
            Some(c) => {
                self.projects.insert(key, Saved { build: c.build, run: c.run });
            }
            None => {
                self.projects.remove(&key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::TempTree;

    #[test]
    fn commands_are_kept_per_project() {
        let tree = TempTree::new(&[]);
        let file = tree.path().join("build_commands.toml");
        let mut store = BuildCommands::default();
        let mine = Commands { build: "make -j8".into(), run: "./app --demo".into() };
        store.set(Path::new("/src/app"), Some(mine.clone()));
        store.set(Path::new("/src/other"), Some(Commands::default()));
        store.save_to(&file).unwrap();

        let loaded = BuildCommands::load_from(&file);
        assert_eq!(loaded.get(Path::new("/src/app")), Some(mine));
        assert_eq!(loaded.get(Path::new("/src/nothing")), None);

        let mut loaded = loaded;
        loaded.set(Path::new("/src/app"), None);
        assert_eq!(loaded.get(Path::new("/src/app")), None);
        assert_eq!(BuildCommands::load_from(&tree.path().join("missing.toml")).get(Path::new("/x")), None);
    }
}
