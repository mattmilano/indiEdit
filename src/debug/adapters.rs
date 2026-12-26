//! Which debugger to use for a program, and how to launch it: GDB (its own
//! Debug Adapter Protocol mode, GDB 14 and later) or lldb-dap for programs
//! built from C, C++, Rust and the like; debugpy for Python; Delve for Go.
//! And the launch settings kept for each project.

use crate::execution::programs::which;
use crate::execution::{boxes, host, probe, Target};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gdb,
    Lldb,
    Debugpy,
    Delve,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter {
    pub kind: Kind,
    pub command: Vec<String>,
}

impl Adapter {
    pub fn name(&self) -> &'static str {
        match self.kind {
            Kind::Gdb => "GDB",
            Kind::Lldb => "LLDB",
            Kind::Debugpy => "debugpy",
            Kind::Delve => "Delve",
        }
    }

    /// The `launch` request's arguments for `config`, run from `root`, its
    /// files named as they are on `target`.
    pub fn launch_arguments(&self, target: &Target, config: &Launch, root: &Path) -> Value {
        let there = |path: PathBuf| crate::execution::path_in(target, &path).unwrap_or(path);
        let program = there(config.program_path(root));
        let cwd = there(config.cwd_path(root));
        let args = config.argument_list();
        match self.kind {
            Kind::Gdb => json!({
                "program": program,
                "args": args,
                "cwd": cwd,
                "stopAtBeginningOfMainSubprogram": config.stop_at_start,
            }),
            Kind::Lldb => json!({ "program": program, "args": args, "cwd": cwd, "stopOnEntry": config.stop_at_start }),
            Kind::Debugpy => json!({
                "request": "launch",
                "program": program,
                "args": args,
                "cwd": cwd,
                "console": "internalConsole",
                "justMyCode": true,
                "stopOnEntry": config.stop_at_start,
            }),
            Kind::Delve => json!({
                "request": "launch",
                "mode": "debug",
                // What it prints comes from the debugger, as with the others.
                "outputMode": "remote",
                "program": program,
                "args": args,
                "cwd": cwd,
                "stopOnEntry": config.stop_at_start,
            }),
        }
    }
}

/// Whether `program` can be run from the search path.
fn found(program: &str) -> bool {
    if host::is_outside() {
        return which(program).is_some();
    }
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
        .unwrap_or(false)
}

/// What to run as `program` on `target`, if it is installed there: in a box
/// its full path, looked for by the box's own rules.
fn locate(target: &Target, program: &str) -> Option<String> {
    match target {
        Target::Host => found(program).then(|| program.to_string()),
        Target::Box { id, .. } => boxes::first_installed(id, &[program]).ok().flatten().map(|(_, path)| path),
    }
}

/// `gdb`'s major version, if it is installed.
fn gdb_version(target: &Target) -> Option<u32> {
    let output = probe(target, &["gdb", "--version"])?;
    let first = String::from_utf8_lossy(&output.stdout).lines().next()?.to_string();
    // "GNU gdb (Debian 16.3-1) 16.3": the last word.
    first.split_whitespace().last()?.split('.').next()?.parse().ok()
}

fn has_debugpy(target: &Target, python: &str) -> bool {
    probe(target, &[python, "-c", "import debugpy"]).is_some_and(|output| output.status.success())
}

/// [`for_program`], without keeping the window waiting for a box.
pub async fn find(target: &Target, program: &Path) -> Result<Adapter, String> {
    if !target.is_box() {
        return for_program(target, program);
    }
    let (target, program) = (target.clone(), program.to_path_buf());
    let found = gio::spawn_blocking(move || for_program(&target, &program)).await;
    found.unwrap_or_else(|_| Err("The debuggers there could not be looked for.".into()))
}

/// The debugger on `target` (ready, if it is a box) for `program` (a Python
/// file, a Go package, or a program built for this machine), or what to
/// install there to get one.
pub fn for_program(target: &Target, program: &Path) -> Result<Adapter, String> {
    let extension = program.extension().and_then(|e| e.to_str()).unwrap_or("");
    let go_package = program.is_dir() && std::fs::read_dir(program).is_ok_and(|mut entries| {
        entries.any(|e| e.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "go")))
    });
    if extension == "py" {
        return if has_debugpy(target, "python3") {
            Ok(Adapter { kind: Kind::Debugpy, command: vec!["python3".into(), "-m".into(), "debugpy.adapter".into()] })
        } else {
            Err("Debugging Python needs debugpy: install it with \u{201c}pip install debugpy\u{201d} (or the python3-debugpy package).".into())
        };
    }
    if extension == "go" || go_package {
        // "go install" puts it in ~/go/bin, which PATH may leave out.
        let dlv = match target {
            Target::Host => which("dlv").map(|path| path.to_string_lossy().to_string()),
            Target::Box { .. } => locate(target, "dlv"),
        };
        return match dlv {
            Some(dlv) => Ok(Adapter { kind: Kind::Delve, command: vec![dlv, "dap".into()] }),
            None => Err("Debugging Go needs Delve: install it with \u{201c}go install github.com/go-delve/delve/cmd/dlv@latest\u{201d}.".into()),
        };
    }
    let gdb = gdb_version(target);
    if gdb.is_some_and(|v| v >= 14) {
        return Ok(Adapter { kind: Kind::Gdb, command: vec!["gdb".into(), "--interpreter=dap".into(), "--quiet".into()] });
    }
    for lldb in ["lldb-dap", "lldb-vscode"] {
        if let Some(lldb) = locate(target, lldb) {
            return Ok(Adapter { kind: Kind::Lldb, command: vec![lldb] });
        }
    }
    Err(match gdb {
        Some(v) => format!("GDB {} is too old to debug from indiEdit (14 or later is needed); install a newer GDB, or lldb-dap.", v),
        None => "Debugging needs GDB 14 or later (or lldb-dap): install the gdb package.".into(),
    })
}

/// How to launch a project's program under the debugger.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launch {
    /// The program: a path from the project's folder, or absolute.
    #[serde(default)]
    pub program: String,
    /// Its arguments, as a shell would split them.
    #[serde(default)]
    pub arguments: String,
    /// The folder it runs in (the project's folder when empty).
    #[serde(default)]
    pub folder: String,
    /// Stop at the start of the program, before any breakpoint.
    #[serde(default)]
    pub stop_at_start: bool,
    /// Build first (with the project's build command), and debug only if
    /// that succeeds.
    #[serde(default = "yes")]
    pub build_first: bool,
}

fn yes() -> bool {
    true
}

impl Launch {
    pub fn program_path(&self, root: &Path) -> PathBuf {
        let path = Path::new(self.program.trim());
        if path.is_absolute() { path.to_path_buf() } else { root.join(path) }
    }

    pub fn cwd_path(&self, root: &Path) -> PathBuf {
        let folder = self.folder.trim();
        if folder.is_empty() {
            root.to_path_buf()
        } else if Path::new(folder).is_absolute() {
            PathBuf::from(folder)
        } else {
            root.join(folder)
        }
    }

    /// The arguments, split as a shell would (quotes and backslashes).
    pub fn argument_list(&self) -> Vec<String> {
        split_arguments(&self.arguments)
    }
}

/// `text` split into words as a shell would: on spaces, but not inside
/// quotes, with backslashes escaping.
pub fn split_arguments(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => {
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            (Some(_), c) => word.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                in_word = true;
            }
            (None, '\\') => {
                if let Some(next) = chars.next() {
                    word.push(next);
                    in_word = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            (None, c) => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

/// A good guess at what to debug in the project at `root`, with `document`
/// current: a Python file itself; a Go file's package; Cargo's debug build
/// of the package; or the program the run command starts.
pub fn guess_program(root: &Path, document: Option<&Path>, run_command: &str) -> String {
    let relative = |path: &Path| path.strip_prefix(root).map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| path.to_string_lossy().to_string());
    if let Some(document) = document {
        match document.extension().and_then(|e| e.to_str()) {
            Some("py") => return relative(document),
            Some("go") => return relative(document.parent().unwrap_or(root)),
            _ => {}
        }
    }
    if let Ok(manifest) = std::fs::read_to_string(root.join("Cargo.toml")) {
        if let Some(name) = manifest
            .parse::<toml::Table>()
            .ok()
            .and_then(|t| t.get("package")?.get("name")?.as_str().map(String::from))
        {
            return format!("target/debug/{}", name);
        }
    }
    // A run command that starts a program by its path: "./hello", "build/app".
    if let Ok(command) = crate::editor::build::expand(run_command, document, root) {
        let words = split_arguments(&command);
        if let Some(first) = words.first().filter(|w| w.contains('/')) {
            return first.trim_start_matches("./").to_string();
        }
    }
    String::new()
}

/// The launch settings kept for each project folder, in `debug.toml` in
/// the configuration folder.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct LaunchSettings {
    #[serde(default)]
    projects: BTreeMap<String, Launch>,
}

impl LaunchSettings {
    fn path() -> PathBuf {
        crate::config::Settings::config_dir().join("debug.toml")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        crate::config::write_file(&path, &toml::to_string_pretty(self).map_err(std::io::Error::other)?)
    }

    pub fn get(&self, root: &Path) -> Option<Launch> {
        self.projects.get(&root.to_string_lossy().to_string()).cloned()
    }

    pub fn set(&mut self, root: &Path, launch: Launch) {
        self.projects.insert(root.to_string_lossy().to_string(), launch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        assert_eq!(split_arguments("a b  c"), ["a", "b", "c"]);
        assert_eq!(split_arguments("--name \"two words\" 'it''s' x\\ y"), ["--name", "two words", "its", "x y"]);
        assert_eq!(split_arguments("\"\""), [""]);
        assert!(split_arguments("   ").is_empty());
    }

    #[test]
    fn guesses() {
        let dir = std::env::temp_dir().join(format!("indiedit-debug-guess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        assert_eq!(guess_program(&dir, Some(&dir.join("tool.py")), ""), "tool.py");
        assert_eq!(guess_program(&dir, Some(&dir.join("cmd/main.go")), ""), "cmd");
        assert_eq!(guess_program(&dir, Some(&dir.join("hello.c")), "./%e"), "hello");
        assert_eq!(guess_program(&dir, None, "make run"), "");
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"my-tool\"\n").unwrap();
        assert_eq!(guess_program(&dir, Some(&dir.join("src/main.rs")), "cargo run"), "target/debug/my-tool");
        let launch = Launch { program: "target/debug/x".into(), folder: "sub".into(), ..Default::default() };
        assert_eq!(launch.program_path(&dir), dir.join("target/debug/x"));
        assert_eq!(launch.cwd_path(&dir), dir.join("sub"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn launch_arguments() {
        let launch = Launch { program: "/bin/prog".into(), arguments: "-v 'a b'".into(), stop_at_start: true, ..Default::default() };
        let gdb = Adapter { kind: Kind::Gdb, command: vec![] };
        let args = gdb.launch_arguments(&Target::Host, &launch, Path::new("/work"));
        assert_eq!(args["program"], "/bin/prog");
        assert_eq!(args["args"], json!(["-v", "a b"]));
        assert_eq!(args["cwd"], "/work");
        assert_eq!(args["stopAtBeginningOfMainSubprogram"], true);
        let python = Adapter { kind: Kind::Debugpy, command: vec![] };
        assert_eq!(python.launch_arguments(&Target::Host, &launch, Path::new("/work"))["stopOnEntry"], true);
        let python_program = || for_program(&Target::Host, Path::new("/tmp/none.py"));
        assert!(python_program().is_ok() || python_program().unwrap_err().contains("debugpy"));
    }
}
