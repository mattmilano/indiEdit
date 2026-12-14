//! Which language server serves a document, and which folder it serves.
//!
//! Each language has a list of well-known servers; the first one installed is
//! used. `language_servers.toml` in the configuration folder can choose a
//! different command for a language, or turn its server off:
//!
//! ```toml
//! [python]
//! command = ["pylsp"]
//!
//! [rust]
//! enabled = false
//! ```
//!
//! Languages are named by their GtkSourceView id (shown in the status bar's
//! language menu as, say, "Python 3", with id `python3`).
//!
//! This module is UI-free and unit-tested.

use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

struct Builtin {
    /// GtkSourceView language ids.
    languages: &'static [&'static str],
    /// The protocol's language id.
    language_id: &'static str,
    /// Commands to try, in order of preference.
    servers: &'static [&'static [&'static str]],
    /// Files marking a project's top folder, most telling first.
    roots: &'static [&'static str],
}

const C_ROOTS: &[&str] = &["compile_commands.json", "compile_flags.txt", ".clangd"];
const JS_ROOTS: &[&str] = &["tsconfig.json", "jsconfig.json", "package.json"];
const TS_SERVER: &[&[&str]] = &[&["typescript-language-server", "--stdio"]];

const BUILTIN: &[Builtin] = &[
    // Cargo.lock lives at a workspace's top only, so a file in any member
    // crate shares one rust-analyzer with the rest of the workspace.
    Builtin { languages: &["rust"], language_id: "rust", servers: &[&["rust-analyzer"]], roots: &["Cargo.lock", "Cargo.toml"] },
    Builtin { languages: &["c", "chdr"], language_id: "c", servers: &[&["clangd"]], roots: C_ROOTS },
    Builtin { languages: &["cpp", "cpphdr", "cuda"], language_id: "cpp", servers: &[&["clangd"]], roots: C_ROOTS },
    Builtin { languages: &["objc"], language_id: "objective-c", servers: &[&["clangd"]], roots: C_ROOTS },
    Builtin {
        languages: &["python", "python3"],
        language_id: "python",
        servers: &[
            &["pyright-langserver", "--stdio"],
            &["basedpyright-langserver", "--stdio"],
            &["pylsp"],
            &["jedi-language-server"],
        ],
        roots: &["pyproject.toml", "setup.py", "setup.cfg", "pyrightconfig.json", "requirements.txt"],
    },
    Builtin { languages: &["go"], language_id: "go", servers: &[&["gopls"]], roots: &["go.work", "go.mod"] },
    Builtin { languages: &["js"], language_id: "javascript", servers: TS_SERVER, roots: JS_ROOTS },
    Builtin { languages: &["jsx"], language_id: "javascriptreact", servers: TS_SERVER, roots: JS_ROOTS },
    Builtin { languages: &["typescript"], language_id: "typescript", servers: TS_SERVER, roots: JS_ROOTS },
    Builtin { languages: &["typescript-jsx"], language_id: "typescriptreact", servers: TS_SERVER, roots: JS_ROOTS },
    Builtin { languages: &["sh"], language_id: "shellscript", servers: &[&["bash-language-server", "start"]], roots: &[] },
    Builtin { languages: &["lua"], language_id: "lua", servers: &[&["lua-language-server"]], roots: &[".luarc.json"] },
    Builtin { languages: &["java"], language_id: "java", servers: &[&["jdtls"]], roots: &["pom.xml", "build.gradle", "build.gradle.kts"] },
    Builtin { languages: &["kotlin"], language_id: "kotlin", servers: &[&["kotlin-language-server"]], roots: &["build.gradle.kts", "build.gradle", "pom.xml"] },
    Builtin { languages: &["c-sharp"], language_id: "csharp", servers: &[&["csharp-ls"], &["OmniSharp", "-lsp"]], roots: &[] },
    Builtin { languages: &["dart"], language_id: "dart", servers: &[&["dart", "language-server", "--protocol=lsp"]], roots: &["pubspec.yaml"] },
    Builtin { languages: &["swift"], language_id: "swift", servers: &[&["sourcekit-lsp"]], roots: &["Package.swift"] },
    Builtin { languages: &["ruby"], language_id: "ruby", servers: &[&["ruby-lsp"], &["solargraph", "stdio"]], roots: &["Gemfile"] },
    Builtin { languages: &["php"], language_id: "php", servers: &[&["intelephense", "--stdio"], &["phpactor", "language-server"]], roots: &["composer.json"] },
    Builtin { languages: &["haskell"], language_id: "haskell", servers: &[&["haskell-language-server-wrapper", "--lsp"]], roots: &["stack.yaml", "cabal.project"] },
    Builtin { languages: &["ocaml"], language_id: "ocaml", servers: &[&["ocamllsp"]], roots: &["dune-project"] },
    Builtin { languages: &["elixir"], language_id: "elixir", servers: &[&["elixir-ls"], &["language_server.sh"]], roots: &["mix.exs"] },
    Builtin { languages: &["scala"], language_id: "scala", servers: &[&["metals"]], roots: &["build.sbt"] },
    Builtin { languages: &["nix"], language_id: "nix", servers: &[&["nil"], &["nixd"]], roots: &["flake.nix"] },
    Builtin { languages: &["vala"], language_id: "vala", servers: &[&["vala-language-server"]], roots: &["meson.build"] },
    Builtin { languages: &["zig"], language_id: "zig", servers: &[&["zls"]], roots: &["build.zig"] },
    Builtin { languages: &["html"], language_id: "html", servers: &[&["vscode-html-language-server", "--stdio"]], roots: &[] },
    Builtin { languages: &["css", "scss", "less"], language_id: "css", servers: &[&["vscode-css-language-server", "--stdio"]], roots: &[] },
    Builtin { languages: &["json"], language_id: "json", servers: &[&["vscode-json-language-server", "--stdio"]], roots: &[] },
    Builtin { languages: &["yaml"], language_id: "yaml", servers: &[&["yaml-language-server", "--stdio"]], roots: &[] },
    Builtin { languages: &["toml"], language_id: "toml", servers: &[&["taplo", "lsp", "stdio"]], roots: &[] },
    Builtin { languages: &["latex"], language_id: "latex", servers: &[&["texlab"]], roots: &[] },
    Builtin { languages: &["markdown"], language_id: "markdown", servers: &[&["marksman", "server"]], roots: &[] },
    Builtin { languages: &["cmake"], language_id: "cmake", servers: &[&["cmake-language-server"]], roots: &[] },
    Builtin { languages: &["docker"], language_id: "dockerfile", servers: &[&["docker-langserver", "--stdio"]], roots: &[] },
];

/// Built-in languages GtkSourceView does not know, which would never find
/// their server. GtkSourceView's ids differ from the protocol's ("js", not
/// "javascript"), so this guards against using the wrong ones. Needs GTK.
#[cfg(test)]
pub(crate) fn unknown_builtin_languages() -> Vec<&'static str> {
    let known = sourceview5::LanguageManager::default().language_ids();
    BUILTIN
        .iter()
        .flat_map(|b| b.languages.iter().copied())
        .filter(|language| !known.iter().any(|k| k == language))
        .collect()
}

/// Servers known not to run a project's own code when they start on it:
/// they read the code without building, evaluating or importing it (the
/// audit of December 2026 measured clangd and pyright doing so; the others
/// only parse). Every other server, and any command the user configures,
/// starts only in a folder the user trusts (see `config::trust`), as many
/// run build scripts, build files or plugins from the project.
const READS_WITHOUT_RUNNING: &[&str] = &[
    "clangd",
    "pyright-langserver",
    "basedpyright-langserver",
    "bash-language-server",
    "intelephense",
    "vscode-html-language-server",
    "vscode-css-language-server",
    "vscode-json-language-server",
    "yaml-language-server",
    "taplo",
    "texlab",
    "marksman",
    "cmake-language-server",
    "docker-langserver",
];

/// Whether `server` may run code from the project it serves, and so waits
/// for the user to trust the project's folder. Only indiEdit's own command
/// for a server on the list is known not to: a command the user writes may
/// name the same program with options that load plugins or run tools.
pub fn runs_project_code(server: &Server) -> bool {
    let program = server.command.first().map(|c| Path::new(c).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
    !(server.builtin && program.is_some_and(|p| READS_WITHOUT_RUNNING.contains(&p.as_str())))
}

/// A server to start for a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    /// The program's name, for the status bar ("rust-analyzer").
    pub name: String,
    /// The command, with the program as a full path.
    pub command: Vec<String>,
    /// The protocol's id for the document's language.
    pub language_id: String,
    pub root_markers: Vec<String>,
    /// Whether the command is indiEdit's own definition, not one from the
    /// user's language_servers.toml.
    pub builtin: bool,
}

/// The outcome of looking for a document's server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    Found(Server),
    /// The language has servers, but none is installed: these are the ones
    /// tried, so the user knows what to install.
    NotInstalled(Vec<String>),
    /// Turned off in `language_servers.toml`.
    Disabled,
    /// No server is known for the language.
    Unknown,
}

/// A language's entry in `language_servers.toml`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Override {
    pub command: Option<Vec<String>>,
    pub enabled: Option<bool>,
}

/// The user's `language_servers.toml`, keyed by GtkSourceView language id.
pub type Overrides = HashMap<String, Override>;

/// Read `language_servers.toml`. A missing file means no overrides; a
/// broken one is reported in the log and ignored.
pub fn load_overrides(path: &Path) -> Overrides {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
            log::warn!("Ignoring {:?}: {}", path, e);
            Overrides::new()
        }),
        Err(_) => Overrides::new(),
    }
}

/// Find the server for a document in `language` (a GtkSourceView id),
/// looking for programs in `search_path` (as in `$PATH`).
pub fn find(language: &str, overrides: &Overrides, search_path: &[PathBuf]) -> Lookup {
    let builtin = BUILTIN.iter().find(|b| b.languages.contains(&language));
    let custom = overrides.get(language);
    if custom.and_then(|c| c.enabled) == Some(false) {
        return Lookup::Disabled;
    }
    let language_id = builtin.map(|b| b.language_id).unwrap_or(language).to_string();
    let root_markers: Vec<String> = builtin.map(|b| b.roots.iter().map(|r| r.to_string()).collect()).unwrap_or_default();

    let (candidates, own): (Vec<Vec<String>>, bool) = match custom.and_then(|c| c.command.clone()) {
        Some(command) if !command.is_empty() => (vec![command], false),
        _ => match builtin {
            Some(b) => (b.servers.iter().map(|s| s.iter().map(|a| a.to_string()).collect()).collect(), true),
            None => return Lookup::Unknown,
        },
    };
    for mut command in candidates.clone() {
        if let Some(program) = which(&command[0], search_path) {
            let name = Path::new(&command[0]).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            command[0] = program.to_string_lossy().to_string();
            return Lookup::Found(Server { name, command, language_id, root_markers, builtin: own });
        }
    }
    Lookup::NotInstalled(candidates.into_iter().map(|c| c[0].clone()).collect())
}

/// Where to look for programs: `$PATH`, then the folders language tools
/// usually install to, which a desktop session's `PATH` often lacks.
pub fn search_path() -> Vec<PathBuf> {
    search_path_from(std::env::var_os("PATH").as_deref(), dirs::home_dir().as_deref())
}

/// [`search_path`] for the `PATH` `path` and the home folder `home`. Only
/// full paths are kept: a relative entry (`.`, or the empty one a stray
/// colon makes) would find a program in whatever folder indiEdit was
/// started from, and the server is started in the project's folder, so a
/// project's own `clangd` could run in place of the real one.
fn search_path_from(path: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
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
pub fn which(program: &str, search_path: &[PathBuf]) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let executable = |p: &Path| p.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false);
    if program.contains('/') {
        let path = PathBuf::from(program);
        return executable(&path).then_some(path);
    }
    search_path.iter().map(|dir| dir.join(program)).find(|p| executable(p))
}

/// The folder a server should work in for `file`: the nearest folder above
/// it holding the first of `markers` that exists anywhere above it, else
/// the nearest version-control checkout, else the file's own folder.
pub fn project_root(file: &Path, markers: &[String]) -> PathBuf {
    let dir = file.parent().unwrap_or(file);
    for marker in markers.iter().map(String::as_str).chain([".git", ".hg", ".svn"]) {
        if let Some(found) = dir.ancestors().find(|d| d.join(marker).exists()) {
            return found.to_path_buf();
        }
    }
    dir.to_path_buf()
}

#[cfg(test)]
mod tests {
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

    use super::*;
    use crate::ui::test_support::TempTree;
    use std::os::unix::fs::PermissionsExt;

    fn install(tree: &TempTree, name: &str) {
        tree.write(&format!("bin/{name}"), "#!/bin/sh\n");
        let path = tree.path().join("bin").join(name);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_first_installed_server_is_used() {
        let tree = TempTree::new(&[]);
        let path = vec![tree.path().join("bin")];
        assert_eq!(
            find("python3", &Overrides::new(), &path),
            Lookup::NotInstalled(vec![
                "pyright-langserver".into(),
                "basedpyright-langserver".into(),
                "pylsp".into(),
                "jedi-language-server".into()
            ])
        );
        install(&tree, "pylsp");
        install(&tree, "jedi-language-server");
        match find("python3", &Overrides::new(), &path) {
            Lookup::Found(server) => {
                assert_eq!(server.name, "pylsp");
                assert_eq!(server.command, vec![tree.path().join("bin/pylsp").to_string_lossy().to_string()]);
                assert_eq!(server.language_id, "python");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(find("brainfuck", &Overrides::new(), &path), Lookup::Unknown);
    }

    #[test]
    fn programs_must_be_executable() {
        let tree = TempTree::new(&[]);
        tree.write("bin/clangd", "not executable");
        assert_eq!(which("clangd", &[tree.path().join("bin")]), None);
    }

    #[test]
    fn overrides_change_or_disable_a_server() {
        let tree = TempTree::new(&[]);
        install(&tree, "rust-analyzer");
        install(&tree, "my-server");
        let path = vec![tree.path().join("bin")];
        let overrides: Overrides = toml::from_str(
            "[rust]\nenabled = false\n\n[markdown]\ncommand = [\"my-server\", \"--stdio\"]\n\n[brainfuck]\ncommand = [\"my-server\"]\n",
        )
        .unwrap();
        assert_eq!(find("rust", &overrides, &path), Lookup::Disabled);
        match find("markdown", &overrides, &path) {
            Lookup::Found(server) => {
                assert_eq!(server.name, "my-server");
                assert_eq!(server.command[1], "--stdio");
                assert_eq!(server.language_id, "markdown");
            }
            other => panic!("{other:?}"),
        }
        // A server for a language indiEdit knows nothing about.
        assert!(matches!(find("brainfuck", &overrides, &path), Lookup::Found(s) if s.language_id == "brainfuck"));

        // Folder trust: indiEdit's own clangd reads code without running it;
        // a command of the user's naming clangd may not (its options can load
        // plugins), so it waits for trust like any other.
        install(&tree, "clangd");
        let found = |overrides: &Overrides| match find("c", overrides, &path) {
            Lookup::Found(server) => server,
            other => panic!("{other:?}"),
        };
        let own = found(&Overrides::new());
        assert!(own.builtin && !runs_project_code(&own));
        let theirs = found(&toml::from_str("[c]\ncommand = [\"clangd\", \"--query-driver=/**\"]\n").unwrap());
        assert!(!theirs.builtin && runs_project_code(&theirs), "a custom command named clangd skipped folder trust");
        let same = found(&toml::from_str("[c]\ncommand = [\"clangd\"]\n").unwrap());
        assert!(runs_project_code(&same), "even one that looks like indiEdit's own");
        assert_eq!(load_overrides(&tree.path().join("missing.toml")), Overrides::new());
    }

    #[test]
    fn project_roots() {
        let tree = TempTree::new(&[]);
        tree.write("ws/Cargo.lock", "");
        tree.write("ws/Cargo.toml", "");
        tree.write("ws/crates/a/Cargo.toml", "");
        tree.write("ws/crates/a/src/lib.rs", "");
        tree.write("repo/.git/HEAD", "");
        tree.write("repo/tools/x.py", "");
        tree.write("loose/notes.py", "");
        let rust = vec!["Cargo.lock".to_string(), "Cargo.toml".to_string()];
        // A member crate belongs to the workspace, which has the Cargo.lock.
        assert_eq!(project_root(&tree.path().join("ws/crates/a/src/lib.rs"), &rust), tree.path().join("ws"));
        assert_eq!(project_root(&tree.path().join("repo/tools/x.py"), &[]), tree.path().join("repo"));
        // Without any marker, the file's own folder (unless the temporary
        // folder itself sits in a checkout).
        let loose = project_root(&tree.path().join("loose/notes.py"), &["pyproject.toml".to_string()]);
        assert!(loose == tree.path().join("loose") || !loose.starts_with(tree.path()));
    }

    #[test]
    fn every_builtin_language_has_a_server() {
        for b in BUILTIN {
            assert!(!b.servers.is_empty() && !b.languages.is_empty(), "{}", b.language_id);
        }
    }
}
