mod build_commands;
pub mod project;
mod recent_files;
mod settings;
mod session;
pub mod shortcuts;
pub mod tools;
pub mod trust;

pub use build_commands::BuildCommands;
pub use project::Project;
pub use recent_files::RecentFiles;
pub use settings::Settings;
#[cfg(test)]
pub use settings::use_config_dir;
pub use session::Session;

/// Write one of indiEdit's own files whole or not at all, as documents are
/// saved (see [`crate::editor::safe_write`]): a crash or a full disk part
/// way through leaves the old file rather than half of the new one, and a
/// file kept as a link (into a dotfiles folder, say) stays one.
pub fn write_file(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::editor::safe_write::write(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    /// Every file under `dir`, by its path, with its contents.
    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut folders = vec![dir.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    files.insert(path.strip_prefix(dir).unwrap().to_path_buf(), std::fs::read(&path).unwrap());
                }
            }
        }
        files
    }

    /// Each of indiEdit's own files is written whole or not at all: when a
    /// write fails, every one of them is as it was. (How a failure part way
    /// leaves the old file is measured in `safe_write`'s tests.)
    #[test]
    fn own_files_are_written_whole() {
        let dir = std::env::temp_dir().join(format!("indiedit-own-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        use_config_dir(dir.clone());
        let save_all = |round: u32| {
            let n = round.to_string();
            let mut settings = Settings::default();
            settings.font_family = format!("Font {n}");
            let _ = settings.save();
            let mut session = Session::default();
            session.add_file(PathBuf::from(format!("/r{n}.txt")));
            let _ = session.save();
            let mut recent = RecentFiles::default();
            recent.add(PathBuf::from(format!("/r{n}.txt")), 10);
            let _ = recent.save();
            let mut keys = shortcuts::Shortcuts::default();
            keys.set("win.save", vec![format!("<Control>F{n}")]);
            let _ = keys.save();
            let mut commands = BuildCommands::default();
            let build = crate::editor::build::Commands { build: format!("make {n}"), run: String::new() };
            commands.set(Path::new("/p"), Some(build));
            let _ = commands.save();
            let project = Project {
                name: format!("P{n}"),
                build: format!("make {n}"),
                file: dir.join("projects/p.indiedit-project"),
                ..Default::default()
            };
            let _ = project.save();
            project.approve();
            let mut projects = project::RecentProjects::default();
            projects.add(Path::new(&format!("/p{n}")));
            let _ = projects.save();
            let folder = std::env::temp_dir().join(format!("indiedit-own-files-{}-trusted-{n}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            trust::trust(&folder);
            let macro_ = crate::editor::macros::Macro { name: format!("M{n}"), steps: Vec::new() };
            let _ = crate::editor::macros::Library { macros: vec![macro_] }.save(&dir.join("macros.toml"));
            let snippet = crate::editor::snippets::Snippet { name: format!("S{n}"), ..Default::default() };
            let _ = crate::editor::snippets::Library { snippets: vec![snippet] }.save(&crate::editor::snippets::library_path());
            let mut launch = crate::debug::adapters::LaunchSettings::default();
            launch.set(Path::new("/p"), crate::debug::adapters::Launch { program: format!("prog{n}"), ..Default::default() });
            let _ = launch.save();
            crate::updates::State { last_check: Some(round.into()), skipped: None }.save();
            crate::editor::remote::remember_location(&format!("sftp://host/{n}"));
            crate::ui::remember_filter(&format!("sort {n}"));
            let _ = crate::editor::transforms::save_factory(&dir.join("factories"), "F", &[format!("step{n}")]);
        };
        save_all(1);
        let before = snapshot(&dir);
        crate::editor::safe_write::fail_writes_for_test(true);
        save_all(2);
        crate::editor::safe_write::fail_writes_for_test(false);
        let after = snapshot(&dir);
        let changed: Vec<_> = before.keys().filter(|path| after.get(*path) != before.get(*path)).collect();
        assert!(changed.is_empty(), "changed by a failed write: {changed:?}");
        assert_eq!(after.len(), before.len(), "made by a failed write: {:?}", after.keys().collect::<Vec<_>>());

        // Each of them is written when writing works: none went untried.
        save_all(2);
        let written = snapshot(&dir);
        let untried: Vec<_> = before.keys().filter(|path| written.get(*path) == before.get(*path)).collect();
        assert!(untried.is_empty(), "not written: {untried:?}");
        assert!(before.len() >= 16, "{:?}", before.keys().collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(&dir);
        for n in 1..=2 {
            let _ = std::fs::remove_dir(std::env::temp_dir().join(format!("indiedit-own-files-{}-trusted-{n}", std::process::id())));
        }
    }
}
