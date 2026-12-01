//! Building and running projects: which commands to use, and finding the
//! errors and warnings in a build's output.
//!
//! The project is found by looking upward from the document for a build file
//! (`Cargo.toml`, `meson.build`, `Makefile`, ...), which also decides the
//! default commands. A lone source file gets commands for its language.
//! Commands may use placeholders for the current document, as in Geany.
//!
//! Errors are recognised in the formats most tools use: `file:line:col:
//! message` (GCC, Clang, Go, javac, make, and many more), Rust's
//! `--> file:line:col` under an `error[...]` heading, TypeScript's
//! `file(line,col): error`, and Python tracebacks.
//!
//! This module is UI-free and unit-tested.

use once_cell::sync::Lazy;
use regex::Regex;
use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// The build and run commands for a project. An empty command means "none".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Commands {
    pub build: String,
    pub run: String,
}

/// Build files that mark a project's top folder, with the commands for it.
/// An empty run command defers to the current document's language.
const PROJECT_FILES: &[(&str, &str, &str)] = &[
    ("Cargo.toml", "cargo build", "cargo run"),
    ("go.mod", "go build ./...", "go run ."),
    ("package.json", "npm run build", "npm start"),
    ("meson.build", "meson compile -C build", ""),
    ("CMakeLists.txt", "cmake -S . -B build && cmake --build build", ""),
    ("Makefile", "make", ""),
    ("makefile", "make", ""),
    ("GNUmakefile", "make", ""),
];

/// Commands for a single file, by extension.
const FILE_COMMANDS: &[(&[&str], &str, &str)] = &[
    (&["c"], "cc -Wall -g -o %e %f", "./%e"),
    (&["cpp", "cc", "cxx", "c++"], "c++ -Wall -g -o %e %f", "./%e"),
    (&["rs"], "rustc -g -o %e %f", "./%e"),
    (&["go"], "go build -o %e %f", "go run %f"),
    (&["py"], "python3 -m py_compile %f", "python3 %f"),
    (&["java"], "javac %f", "java %f"),
    (&["js", "mjs", "cjs"], "node --check %f", "node %f"),
    (&["ts"], "tsc --noEmit %f", ""),
    (&["sh", "bash"], "bash -n %f", "bash %f"),
    (&["rb"], "ruby -c %f", "ruby %f"),
    (&["pl"], "perl -c %f", "perl %f"),
    (&["php"], "php -l %f", "php %f"),
    (&["lua"], "luac -p %f", "lua %f"),
    (&["html", "htm"], "", "xdg-open %f"),
];

/// The folder a project is built in: the nearest folder holding a build
/// file, looking up from the document's folder; otherwise `fallback` (the
/// folder open in the sidebar, or the document's own folder).
pub fn project_root(document: Option<&Path>, fallback: &Path) -> PathBuf {
    let start = document.and_then(Path::parent);
    for dir in start.into_iter().flat_map(Path::ancestors) {
        if PROJECT_FILES.iter().any(|(name, _, _)| dir.join(name).is_file()) {
            return dir.to_path_buf();
        }
    }
    fallback.to_path_buf()
}

/// The commands indiEdit suggests for the project at `root`, taking the run
/// command from the document's language when the project type has none.
pub fn default_commands(root: &Path, document: Option<&Path>) -> Commands {
    let by_file = document
        .and_then(|d| d.extension())
        .map(|e| e.to_string_lossy().to_lowercase())
        .and_then(|ext| FILE_COMMANDS.iter().find(|(exts, _, _)| exts.contains(&ext.as_str())))
        .map(|(_, build, run)| Commands { build: build.to_string(), run: run.to_string() });

    match PROJECT_FILES.iter().find(|(name, _, _)| root.join(name).is_file()) {
        Some(&(name, build, run)) => {
            let build = if name == "meson.build" && !root.join("build").join("build.ninja").is_file() {
                // Not configured yet.
                "meson setup build && meson compile -C build".to_string()
            } else {
                build.to_string()
            };
            let run = if run.is_empty() { by_file.map(|c| c.run).unwrap_or_default() } else { run.to_string() };
            Commands { build, run }
        }
        None => by_file.unwrap_or_default(),
    }
}

/// Fill in a command's placeholders for `document`, run from `root`:
/// `%f` the file, `%d` its folder, `%e` the file without its extension,
/// `%n` its name, `%p` the project folder, `%%` a percent sign. Paths are
/// relative to `root` when inside it, and quoted for the shell as needed.
/// Fails if the command needs a document and there is none.
pub fn expand(command: &str, document: Option<&Path>, root: &Path) -> Result<String, String> {
    let relative = document.map(|d| d.strip_prefix(root).map(Path::to_path_buf).unwrap_or_else(|_| d.to_path_buf()));
    let mut out = String::with_capacity(command.len());
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let Some(code) = chars.next() else {
            out.push('%');
            break;
        };
        let value: PathBuf = match code {
            '%' => {
                out.push('%');
                continue;
            }
            'p' => root.to_path_buf(),
            'f' | 'd' | 'e' | 'n' => {
                let Some(file) = relative.as_ref() else {
                    return Err(format!(
                        "The command uses %{} for the current document, but no saved document is open.",
                        code
                    ));
                };
                match code {
                    'f' => file.clone(),
                    'd' => match file.parent() {
                        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
                        _ => PathBuf::from("."),
                    },
                    'e' => file.with_extension(""),
                    _ => PathBuf::from(file.file_name().unwrap_or_default()),
                }
            }
            other => {
                out.push('%');
                out.push(other);
                continue;
            }
        };
        out.push_str(&shell_quote(&value.to_string_lossy()));
    }
    Ok(out)
}

/// Quote `text` for a POSIX shell, leaving plain words alone.
pub fn shell_quote(text: &str) -> Cow<'_, str> {
    let plain = !text.is_empty()
        && text.chars().all(|c| c.is_ascii_alphanumeric() || "_-./+=:,@".contains(c));
    if plain {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(format!("'{}'", text.replace('\'', r"'\''")))
    }
}

/// Remove terminal colour and style codes, which some tools print even when
/// not writing to a terminal.
pub fn strip_ansi(line: &str) -> Cow<'_, str> {
    static ANSI: Lazy<Regex> = Lazy::new(|| Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]").unwrap());
    ANSI.replace_all(line, "")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

/// A place in the source that a build's output points to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    /// As printed: relative to the build folder, or absolute.
    pub path: String,
    /// 1-based.
    pub line: u32,
    pub column: Option<u32>,
    pub message: String,
    /// The output lines (0-based) it spans: from a heading such as Rust's
    /// `error[E0308]: ...` to the line naming the location.
    pub first_output_line: usize,
    pub output_line: usize,
}

static RUST_HEADING: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^(error|warning)(?:\[[A-Z]+\d+\])?: (.+)$").unwrap());
static RUST_LOCATION: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*--> (.+):(\d+):(\d+)\s*$").unwrap());
static FILE_LINE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^([^\s:][^:]*):(\d+)(?::(\d+))?(?::\s*(.*))?$").unwrap()
});
static KIND: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(fatal error|error|warning|note|remark|info)(?:\[[^\]]*\])?\s*:\s*").unwrap()
});
static TYPESCRIPT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^([^\s(][^(]*)\((\d+),(\d+)\): (error|warning)(?: [A-Z]+\d+)?: (.*)$").unwrap()
});
static PYTHON_FRAME: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"^\s*File "([^"]+)", line (\d+)(?:, (.*))?$"#).unwrap());

/// Reads build output a line at a time and picks out the diagnostics.
#[derive(Default)]
pub struct Parser {
    next_line: usize,
    /// A Rust heading waiting for its `-->` location.
    heading: Option<(usize, Severity, String)>,
}

impl Parser {
    /// Read the next line of output (with colour codes already removed).
    pub fn push(&mut self, line: &str) -> Option<Diagnostic> {
        let index = self.next_line;
        self.next_line += 1;
        let line = line.trim_end_matches(['\r', '\n']);

        if let Some(caps) = RUST_HEADING.captures(line) {
            let severity = if &caps[1] == "error" { Severity::Error } else { Severity::Warning };
            self.heading = Some((index, severity, caps[2].to_string()));
            return None;
        }
        if let Some(caps) = RUST_LOCATION.captures(line) {
            let (first, severity, message) =
                self.heading.take().unwrap_or((index, Severity::Error, String::new()));
            return Some(Diagnostic {
                severity,
                path: caps[1].to_string(),
                line: caps[2].parse().ok()?,
                column: caps[3].parse().ok(),
                message,
                first_output_line: first,
                output_line: index,
            });
        }
        if let Some(caps) = TYPESCRIPT.captures(line) {
            return Some(Diagnostic {
                severity: if &caps[4] == "error" { Severity::Error } else { Severity::Warning },
                path: caps[1].to_string(),
                line: caps[2].parse().ok()?,
                column: caps[3].parse().ok(),
                message: caps[5].to_string(),
                first_output_line: index,
                output_line: index,
            });
        }
        if let Some(caps) = PYTHON_FRAME.captures(line) {
            return Some(Diagnostic {
                severity: Severity::Error,
                path: caps[1].to_string(),
                line: caps[2].parse().ok()?,
                column: None,
                message: caps.get(3).map(|m| m.as_str().to_string()).unwrap_or_default(),
                first_output_line: index,
                output_line: index,
            });
        }
        if let Some(caps) = FILE_LINE.captures(line) {
            let path = &caps[1];
            if path.contains("://") {
                return None;
            }
            let rest = caps.get(4).map(|m| m.as_str()).unwrap_or("");
            let (severity, message) = match KIND.captures(rest) {
                Some(kind) => {
                    let severity = match kind[1].to_lowercase().as_str() {
                        "warning" => Severity::Warning,
                        "note" | "remark" | "info" => Severity::Note,
                        _ => Severity::Error,
                    };
                    (severity, rest[kind.get(0).unwrap().end()..].to_string())
                }
                // Go and make print no kind: their located messages are errors.
                None => (Severity::Error, rest.to_string()),
            };
            return Some(Diagnostic {
                severity,
                path: path.to_string(),
                line: caps[2].parse().ok()?,
                column: caps.get(3).and_then(|m| m.as_str().parse().ok()),
                message,
                first_output_line: index,
                output_line: index,
            });
        }
        None
    }
}

/// Find the file a diagnostic names. Relative paths are tried against the
/// build folder and then its parents (Cargo prints paths relative to the
/// workspace, which may be above the folder the build ran in). Output that
/// merely looks like a location, such as a time of day, names no file.
pub fn resolve(path: &str, root: &Path) -> Option<PathBuf> {
    let path = Path::new(path);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    root.ancestors().map(|dir| dir.join(path)).find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::TempTree;

    fn parse(output: &str) -> Vec<Diagnostic> {
        let mut parser = Parser::default();
        output.lines().filter_map(|line| parser.push(line)).collect()
    }

    fn summary(diagnostics: &[Diagnostic]) -> Vec<(Severity, &str, u32, Option<u32>, &str)> {
        diagnostics
            .iter()
            .map(|d| (d.severity, d.path.as_str(), d.line, d.column, d.message.as_str()))
            .collect()
    }

    #[test]
    fn gcc_output() {
        let output = "bad.c: In function 'main':\n\
bad.c:2:13: warning: initialization of 'int' from 'char *' makes integer from pointer without a cast [-Wint-conversion]\n\
    2 |     int x = \"a\";\n\
      |             ^~~\n\
bad.c:3:12: error: 'y' undeclared (first use in this function)\n\
    3 |     return y;\n\
bad.c:3:12: note: each undeclared identifier is reported only once for each function it appears in\n";
        let found = parse(output);
        assert_eq!(
            summary(&found),
            vec![
                (Severity::Warning, "bad.c", 2, Some(13), "initialization of 'int' from 'char *' makes integer from pointer without a cast [-Wint-conversion]"),
                (Severity::Error, "bad.c", 3, Some(12), "'y' undeclared (first use in this function)"),
                (Severity::Note, "bad.c", 3, Some(12), "each undeclared identifier is reported only once for each function it appears in"),
            ]
        );
        assert_eq!(found[1].output_line, 4);
    }

    #[test]
    fn clang_fatal_error() {
        let found = parse("main.c:1:10: fatal error: 'missing.h' file not found\n");
        assert_eq!(summary(&found), vec![(Severity::Error, "main.c", 1, Some(10), "'missing.h' file not found")]);
    }

    #[test]
    fn rust_output() {
        let output = "   Compiling rerr v0.1.0 (/tmp/rerr)\n\
error[E0308]: mismatched types\n\
 --> src/main.rs:2:18\n\
  |\n\
2 |     let x: i32 = \"a\";\n\
  |            ---   ^^^ expected `i32`, found `&str`\n\
\n\
warning: unused variable: `unused`\n\
 --> src/lib.rs:3:9\n\
  |\n\
For more information about this error, try `rustc --explain E0308`.\n\
error: could not compile `rerr` (bin \"rerr\") due to 1 previous error\n";
        let found = parse(output);
        assert_eq!(
            summary(&found),
            vec![
                (Severity::Error, "src/main.rs", 2, Some(18), "mismatched types"),
                (Severity::Warning, "src/lib.rs", 3, Some(9), "unused variable: `unused`"),
            ]
        );
        // Clicking the heading or the location line goes to the same place.
        assert_eq!((found[0].first_output_line, found[0].output_line), (1, 2));
    }

    #[test]
    fn go_make_javac_typescript_python() {
        let found = parse(
            "# example.com/gobad\n\
./main.go:4:2: declared and not used: x\n\
Makefile:2: *** missing separator.  Stop.\n\
Bad.java:3: error: incompatible types: String cannot be converted to int\n\
bad.ts(1,5): error TS2322: Type 'string' is not assignable to type 'number'.\n\
Traceback (most recent call last):\n\
  File \"/tmp/t.py\", line 3, in <module>\n",
        );
        assert_eq!(
            summary(&found),
            vec![
                (Severity::Error, "./main.go", 4, Some(2), "declared and not used: x"),
                (Severity::Error, "Makefile", 2, None, "*** missing separator.  Stop."),
                (Severity::Error, "Bad.java", 3, None, "incompatible types: String cannot be converted to int"),
                (Severity::Error, "bad.ts", 1, Some(5), "Type 'string' is not assignable to type 'number'."),
                (Severity::Error, "/tmp/t.py", 3, None, "in <module>"),
            ]
        );
    }

    #[test]
    fn ordinary_output_is_not_a_diagnostic() {
        let output = "   Compiling foo v0.1.0 (/x)\n\
make[1]: Entering directory '/x'\n\
bad.c: In function 'main':\n\
    2 |     int x;\n\
In file included from foo.h:3,\n\
See https://example.com:8080/docs for details\n\
http://example.com:80/x:1:2\n\
2 errors generated.\n";
        assert!(parse(output).is_empty(), "{:?}", parse(output));
    }

    #[test]
    fn colour_codes_are_removed() {
        assert_eq!(strip_ansi("\x1b[1m\x1b[31merror\x1b[0m: oops"), "error: oops");
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[test]
    fn placeholders() {
        let root = Path::new("/home/me/proj");
        let doc = Path::new("/home/me/proj/src/hello world.c");
        assert_eq!(
            expand("cc -o %e %f && ./%e", Some(doc), root).unwrap(),
            "cc -o 'src/hello world' 'src/hello world.c' && ./'src/hello world'"
        );
        let doc = Path::new("/home/me/proj/main.py");
        assert_eq!(expand("python3 %f # in %d, %n, 100%%", Some(doc), root).unwrap(), "python3 main.py # in ., main.py, 100%");
        assert_eq!(expand("make -C %p", None, root).unwrap(), "make -C /home/me/proj");
        // A document outside the project is named by its full path.
        let outside = Path::new("/tmp/x.c");
        assert_eq!(expand("cc %f", Some(outside), root).unwrap(), "cc /tmp/x.c");
        assert!(expand("python3 %f", None, root).unwrap_err().contains("%f"));
        // Unknown codes are left alone.
        assert_eq!(expand("date +%Y", None, root).unwrap(), "date +%Y");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn project_detection() {
        let tree = TempTree::new(&[]);
        tree.write("rust/Cargo.toml", "[package]\n");
        tree.write("rust/src/main.rs", "fn main() {}\n");
        tree.write("make/Makefile", "all:\n");
        tree.write("make/tool.py", "");
        tree.write("loose/hello.c", "");
        tree.write("meson/meson.build", "");
        let root = tree.path();

        // The nearest folder with a build file, looking up from the document.
        let main = root.join("rust/src/main.rs");
        assert_eq!(project_root(Some(&main), root), root.join("rust"));
        assert_eq!(
            default_commands(&root.join("rust"), Some(&main)),
            Commands { build: "cargo build".into(), run: "cargo run".into() }
        );

        // A Makefile builds; running uses the document's language.
        let tool = root.join("make/tool.py");
        assert_eq!(
            default_commands(&project_root(Some(&tool), root), Some(&tool)),
            Commands { build: "make".into(), run: "python3 %f".into() }
        );

        // A lone file gets commands for its language, run from its folder's
        // fallback (the sidebar folder or its own).
        let hello = root.join("loose/hello.c");
        assert_eq!(project_root(Some(&hello), &root.join("loose")), root.join("loose"));
        assert_eq!(
            default_commands(&root.join("loose"), Some(&hello)),
            Commands { build: "cc -Wall -g -o %e %f".into(), run: "./%e".into() }
        );

        // Meson needs configuring the first time.
        assert_eq!(default_commands(&root.join("meson"), None).build, "meson setup build && meson compile -C build");
        tree.write("meson/build/build.ninja", "");
        assert_eq!(default_commands(&root.join("meson"), None).build, "meson compile -C build");

        // Nothing known: no commands.
        assert_eq!(default_commands(root, Some(&root.join("notes.txt"))), Commands::default());
    }

    #[test]
    fn resolving_paths() {
        let tree = TempTree::new(&[]);
        tree.write("ws/crates/a/src/lib.rs", "");
        let ws = tree.path().join("ws");
        assert_eq!(resolve("crates/a/src/lib.rs", &ws), Some(ws.join("crates/a/src/lib.rs")));
        // Run from the member crate, Cargo still prints workspace paths.
        assert_eq!(resolve("crates/a/src/lib.rs", &ws.join("crates/a")), Some(ws.join("crates/a/src/lib.rs")));
        assert_eq!(resolve("12", &ws), None);
        let absolute = ws.join("crates/a/src/lib.rs");
        assert_eq!(resolve(&absolute.to_string_lossy(), Path::new("/")), Some(absolute));
    }
}
