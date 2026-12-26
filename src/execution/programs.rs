//! Finding programs: where they are looked for, and by which rules.

use super::host;
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// Where to look for programs on this computer: `$PATH`, then the folders
/// language tools usually install to, which a desktop session's `PATH`
/// often lacks.
pub fn search_path() -> Vec<PathBuf> {
    search_path_from(host::variable("PATH").as_deref(), dirs::home_dir().as_deref())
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

/// The first of `programs` installed on this computer, in the folders `dirs`
/// or by its own path: which one, and its full path.
pub fn first_installed(programs: &[&str], dirs: &[PathBuf]) -> Option<(usize, PathBuf)> {
    if !host::is_outside() {
        return programs.iter().enumerate().find_map(|(n, program)| Some((n, which_in(program, dirs)?)));
    }
    // Looked for out there: in a Flatpak, this computer's /usr/bin is
    // elsewhere, and links in it lead nowhere.
    let dirs = dirs.iter().map(|d| d.to_string_lossy()).collect::<Vec<_>>().join(":");
    let mut command = host::command("/bin/sh", Path::new("/"), &[]);
    let said = command.args(["-c", FIND, "indiedit", &dirs]).args(programs).stdin(Stdio::null()).output().ok()?;
    first_found(&said.stdout).map(|(n, path)| (n, PathBuf::from(path)))
}

/// The full path of `program` on this computer, if it is installed.
pub fn which(program: &str) -> Option<PathBuf> {
    first_installed(&[program], &search_path()).map(|(_, path)| path)
}

/// Prints the first of the programs named that is in one of the folders of
/// `$1` (a search path), with its place in the list.
pub const FIND: &str = r#"dirs=$1; shift; n=0; set -f
for p do
  case $p in
    */*) [ -f "$p" ] && [ -x "$p" ] && printf 'INDIEDIT-FOUND=%s %s\n' "$n" "$p" && exit 0 ;;
    *) IFS=:; for d in $dirs; do [ -f "$d/$p" ] && [ -x "$d/$p" ] && printf 'INDIEDIT-FOUND=%s %s\n' "$n" "$d/$p" && exit 0; done; unset IFS ;;
  esac
  n=$((n + 1))
done
exit 1"#;

/// What [`FIND`] found: which of the programs, and where.
pub fn first_found(said: &[u8]) -> Option<(usize, String)> {
    let said = String::from_utf8_lossy(said);
    let (n, path) = said.lines().find_map(|l| l.strip_prefix("INDIEDIT-FOUND="))?.split_once(' ')?;
    Some((n.parse().ok()?, path.to_string()))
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
