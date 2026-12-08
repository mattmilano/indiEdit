//! Folders the user trusts with programs that run code from them.
//!
//! Some language servers run a project's own code as soon as they start on
//! it: rust-analyzer its build scripts and procedural macros, the Java and
//! Kotlin servers its Gradle build, sourcekit-lsp its `Package.swift`, and
//! so on. A folder from a download, an archive or someone else's repository
//! could hold anything, so those servers start only for folders the user has
//! said they trust. A trusted folder covers the folders inside it. The list
//! is kept in `trusted-folders.json` in the configuration folder.

use std::path::{Path, PathBuf};

use super::Settings;

fn file() -> PathBuf {
    Settings::config_dir().join("trusted-folders.json")
}

/// The folders the user trusts.
pub fn trusted() -> Vec<PathBuf> {
    std::fs::read_to_string(file()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn save(folders: &[PathBuf]) {
    let path = file();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match serde_json::to_string_pretty(folders) {
        Ok(text) => {
            if let Err(e) = super::write_file(&path, &text) {
                log::warn!("Could not save {}: {}", path.display(), e);
            }
        }
        Err(e) => log::warn!("Could not save {}: {}", path.display(), e),
    }
}

/// The folder as the file system knows it (symbolic links followed), so a
/// link can't stand in for a trusted folder.
fn real(folder: &Path) -> PathBuf {
    std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf())
}

/// Whether `folder` is, or is inside, a folder the user trusts.
pub fn is_trusted(folder: &Path) -> bool {
    let folder = real(folder);
    trusted().iter().any(|t| folder.starts_with(t))
}

/// Trust `folder` (and the folders inside it) from now on.
pub fn trust(folder: &Path) {
    let folder = real(folder);
    let mut folders = trusted();
    if !folders.iter().any(|t| folder.starts_with(t)) {
        folders.retain(|t| !t.starts_with(&folder));
        folders.push(folder);
        folders.sort();
        save(&folders);
    }
}

/// Stop trusting `folder`.
pub fn forget(folder: &Path) {
    let mut folders = trusted();
    let before = folders.len();
    folders.retain(|t| t != folder);
    if folders.len() != before {
        save(&folders);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::TempTree;

    #[test]
    fn trusted_folders() {
        let tree = TempTree::new(&["work/app/src/main.rs", "downloads/thing/src/main.rs", "work-old/x.rs"]);
        crate::config::use_config_dir(tree.path().join("config"));
        let work = tree.path().join("work");
        assert!(!is_trusted(&work.join("app")), "nothing is trusted to begin with");
        trust(&work);
        assert!(is_trusted(&work.join("app")), "a trusted folder covers those inside it");
        assert!(is_trusted(&work));
        assert!(!is_trusted(&tree.path().join("downloads/thing")));
        assert!(!is_trusted(&tree.path().join("work-old")), "a name that merely starts the same isn't inside");
        assert!(!is_trusted(tree.path()), "nor is the folder around it");
        // A link to a folder isn't trusted for its name, but for where it leads.
        std::os::unix::fs::symlink(tree.path().join("downloads/thing"), work.join("link")).unwrap();
        assert!(!is_trusted(&work.join("link")), "a link inside a trusted folder led out of it");
        // Trusting the folder around trusted ones replaces them.
        trust(&work.join("app"));
        assert_eq!(trusted().len(), 1);
        trust(tree.path());
        assert_eq!(trusted(), vec![real(tree.path())]);
        forget(&real(tree.path()));
        assert!(!is_trusted(&work.join("app")));
        assert!(trusted().is_empty());
    }
}
