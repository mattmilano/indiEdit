//! Finding programs: where they are looked for, and by which rules.

use std::path::{Path, PathBuf};

/// Where to look for programs on this computer: `$PATH`, then the folders
/// language tools usually install to, which a desktop session's `PATH`
/// often lacks.
pub fn search_path() -> Vec<PathBuf> {
    search_path_from(std::env::var_os("PATH").as_deref(), dirs::home_dir().as_deref())
}

/// [`search_path`] for the `PATH` `path` and the home folder `home`. Only
/// full paths are kept: a relative entry (`.`, or the empty one a stray
/// colon makes) would find a program in whatever folder indiEdit was
/// started from, and the server is started in the project's folder, so a
/// project's own `clangd` could run in place of the real one.
pub fn search_path_from(path: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = path.map(|p| std::env::split_paths(p).filter(|dir| dir.is_absolute()).collect()).unwrap_or_default();
    if let Some(home) = home.filter(|home| home.is_absolute()) {
        for extra in [".cargo/bin", "go/bin", ".local/bin", ".npm-global/bin", ".dotnet/tools", ".ghcup/bin"] {
            dirs.push(home.join(extra));
        }
    }
    dirs
}

/// The full path of `program`, found in `search_path` unless it already
/// names a file.
pub fn which_in(program: &str, search_path: &[PathBuf]) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let executable = |p: &Path| p.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false);
    if program.contains('/') {
        let path = PathBuf::from(program);
        return executable(&path).then_some(path);
    }
    search_path.iter().map(|dir| dir.join(program)).find(|p| executable(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Programs are looked for only in folders named in full, so a
    /// project's own program of a server's name is never found.
    #[test]
    fn only_full_paths_are_searched() {
        let path = std::ffi::OsStr::new("/usr/bin::.:bin:./tools:/opt/x/bin:");
        assert_eq!(
            search_path_from(Some(path), Some(Path::new("/home/me"))),
            [
                "/usr/bin", "/opt/x/bin", "/home/me/.cargo/bin", "/home/me/go/bin", "/home/me/.local/bin",
                "/home/me/.npm-global/bin", "/home/me/.dotnet/tools", "/home/me/.ghcup/bin",
            ]
            .map(PathBuf::from)
        );
        assert_eq!(search_path_from(None, Some(Path::new("home"))), Vec::<PathBuf>::new());
        assert_eq!(search_path_from(Some(std::ffi::OsStr::new(".:")), None), Vec::<PathBuf>::new());
    }

    #[test]
    fn programs_must_be_executable() {
        let tree = crate::ui::test_support::TempTree::new(&[]);
        tree.write("bin/clangd", "not executable");
        assert_eq!(which_in("clangd", &[tree.path().join("bin")]), None);
    }
}
