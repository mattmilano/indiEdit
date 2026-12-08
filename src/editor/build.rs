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
///
/// A file name is never allowed to become part of the command itself, as
/// a name like `$(rm -rf ~).c` would if written into the command as it is
/// (`/bin/sh` runs commands). See [`place`] for how each name is written.
pub fn expand(command: &str, document: Option<&Path>, root: &Path) -> Result<String, String> {
    let relative = document.map(|d| d.strip_prefix(root).map(Path::to_path_buf).unwrap_or_else(|_| d.to_path_buf()));
    let intricate = intricate(command);
    let mut reader = ShellReader::default();
    let mut out = String::with_capacity(command.len());
    let mut chars = command.chars();
    let emit = |out: &mut String, reader: &mut ShellReader, text: &str| {
        text.chars().for_each(|c| reader.read(c));
        out.push_str(text);
    };
    while let Some(c) = chars.next() {
        // A backslash before the percent sign makes it an ordinary one.
        if c != '%' || reader.escape {
            emit(&mut out, &mut reader, c.encode_utf8(&mut [0; 4]));
            continue;
        }
        let Some(code) = chars.next() else {
            emit(&mut out, &mut reader, "%");
            break;
        };
        let value: PathBuf = match code {
            '%' => {
                emit(&mut out, &mut reader, "%");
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
                emit(&mut out, &mut reader, &format!("%{other}"));
                continue;
            }
        };
        let name = as_argument(value.to_string_lossy().into_owned());
        let text = place(&name, code, reader.spot(), intricate)?;
        emit(&mut out, &mut reader, &text);
    }
    Ok(out)
}

/// A relative path starting with punctuation is written as `./path`, so
/// that no program takes it for an option (`-rf`), a file of options
/// (`@args`, for GCC) or a command (`+cmd`, for less and vi).
fn as_argument(path: String) -> String {
    match path.chars().next() {
        Some(c) if c.is_ascii_punctuation() && !matches!(c, '.' | '/' | '_') => format!("./{path}"),
        _ => path,
    }
}

/// How the name `name`, for placeholder `%code`, is written where it sits:
/// outside quotes it is quoted by [`shell_quote`]; inside the command's own
/// quotes or in a comment, where that quoting would not hold, only a name
/// of letters, digits, spaces and `_-./+=:,@` is written, as it is. In a
/// command the shell may read twice or in ways [`ShellReader`] does not
/// follow, a name with other characters is refused.
///
/// Names of those safe characters cannot change a command wherever they go,
/// which is what makes this hold even where the reader is wrong.
fn place(name: &str, code: char, spot: Spot, intricate: bool) -> Result<String, String> {
    let harmless = name.chars().all(|c| {
        c.is_ascii_alphanumeric() || " _-./+=:,@".contains(c) || (!c.is_ascii() && !c.is_control())
    });
    match spot {
        _ if harmless && spot != Spot::Bare => Ok(name.to_string()),
        Spot::Comment => Ok(format!("%{code}")),
        Spot::Quoted => Err(format!(
            "The command has %{code} inside quotes, where the name \u{201c}{}\u{201d} could be read as part of \
             the command. Take out the quotes around %{code}: indiEdit quotes names itself.",
            name.escape_debug()
        )),
        Spot::Bare if intricate && !harmless => Err(format!(
            "The name \u{201c}{}\u{201d} has characters this command could read as part of the command. \
             Rename the file, or simplify the command.",
            name.escape_debug()
        )),
        Spot::Bare => Ok(shell_quote(name).into_owned()),
    }
}

/// Whether `command` uses shell features [`ShellReader`] does not follow,
/// or reads its words a second time: backquotes, `${...}`, here-documents,
/// `$'...'`, arithmetic, `case`, `eval`, or a `$` just before a placeholder.
fn intricate(command: &str) -> bool {
    ["`", "${", "<<", "$'", "$\"", "$((", "$%"].iter().any(|s| command.contains(s))
        || command
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|word| word == "case" || word == "eval")
}

/// Where a placeholder sits in a shell command.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    /// Outside quotes, where indiEdit's own quoting applies.
    Bare,
    /// Inside the command's own single or double quotes.
    Quoted,
    /// In a comment.
    Comment,
}

/// What is open at a point in a command.
#[derive(Clone, Copy, PartialEq)]
enum Frame {
    Single,
    Double,
    /// `(...)` or `$(...)`, where quoting starts afresh.
    Subshell,
    Comment,
}

/// Follows a command as `/bin/sh` reads it, far enough to know whether a
/// point is quoted, in a comment, or neither.
#[derive(Default)]
struct ShellReader {
    /// Open quotes, subshells and comments, innermost last.
    open: Vec<Frame>,
    /// The next character is escaped by a backslash.
    escape: bool,
    /// The last character read; an escaped one reads as `\`.
    last: Option<char>,
}

impl ShellReader {
    fn spot(&self) -> Spot {
        match self.open.last() {
            None | Some(Frame::Subshell) => Spot::Bare,
            Some(Frame::Single | Frame::Double) => Spot::Quoted,
            Some(Frame::Comment) => Spot::Comment,
        }
    }

    fn read(&mut self, c: char) {
        let last = self.last.replace(c);
        if std::mem::take(&mut self.escape) {
            self.last = Some('\\');
            return;
        }
        match (self.open.last(), c) {
            (Some(Frame::Comment), '\n') | (Some(Frame::Single), '\'') | (Some(Frame::Double), '"') => {
                self.open.pop();
            }
            (Some(Frame::Comment | Frame::Single), _) => {}
            (Some(Frame::Double), '\\') => self.escape = true,
            (Some(Frame::Double), '(') if last == Some('$') => self.open.push(Frame::Subshell),
            (Some(Frame::Double), _) => {}
            // Unquoted, at the top or in a subshell.
            (_, '\\') => self.escape = true,
            (_, '\'') => self.open.push(Frame::Single),
            (_, '"') => self.open.push(Frame::Double),
            (_, '(') => self.open.push(Frame::Subshell),
            (_, ')') => {
                if self.open.last() == Some(&Frame::Subshell) {
                    self.open.pop();
                }
            }
            (_, '#') if last.map_or(true, |l| l.is_whitespace() || ";&|()<>".contains(l)) => {
                self.open.push(Frame::Comment)
            }
            _ => {}
        }
    }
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

    /// A name starting with punctuation is not taken for an option.
    #[test]
    fn names_are_not_options() {
        let root = Path::new("/p");
        let name = |n: &str| expand("cat %n", Some(&root.join(n)), root).unwrap();
        assert_eq!(name("-rf"), "cat ./-rf");
        assert_eq!(name("@args"), "cat ./@args");
        assert_eq!(name("+x"), "cat ./+x");
        assert_eq!(name("=x"), "cat ./=x");
        assert_eq!(name(".hidden"), "cat .hidden");
        assert_eq!(name("_x"), "cat _x");
        assert_eq!(name("x-y"), "cat x-y");
        assert_eq!(expand("cat %f", Some(Path::new("/elsewhere/-x")), root).unwrap(), "cat /elsewhere/-x");
    }

    /// However a file is named, the name reaches the program whole, or the
    /// command is refused: it never becomes part of the command. Measured
    /// by running each command with `/bin/sh`, as Build and Run do.
    #[test]
    fn names_stay_names() {
        let tree = TempTree::new(&[]);
        let root = tree.path();
        let names = [
            "plain.md",
            "My Article.md",
            "Café.md",
            "-rf",
            "+!touch PWNED",
            "$(touch PWNED).md",
            "`touch PWNED`.md",
            "x'$(touch PWNED)'.md",
            "x\"$(touch PWNED)\".md",
            "x' $(touch PWNED) '.md",
            "x';touch PWNED;'",
            "x\";touch PWNED;\"",
            "a\\",
            "x\n touch PWNED #",
            "\\'$(touch PWNED)",
        ];
        // Commands that print the name, except where noted.
        let commands: &[(&str, Printed)] = &[
            ("printf '%s\\n' %n", Printed::Name),
            ("printf '%s\\n' \"%n\"", Printed::Name),
            ("printf '%s\\n' '%n'", Printed::Name),
            ("printf '%s\\n' \"it's\"x%n", Printed::After("it'sx")),
            ("printf '%s\\n' 'a \"b\"'x%n", Printed::After("a \"b\"x")),
            ("(printf '%s\\n' %n)", Printed::Name),
            ("printf '%s\\n' \"$(printf '%s' %n)\"", Printed::Name),
            ("printf '%s\\n' \"$(true)\"%n", Printed::Name),
            ("printf '%s\\n' %n # %n", Printed::Name),
            ("printf '%s\\n' x # it's\nprintf '%s\\n' %n", Printed::After("x\n")),
            ("printf '%s\\n' x # \"\nprintf '%s\\n' \"%n\"", Printed::After("x\n")),
            ("printf '%s\\n' \"\\\"%n\"", Printed::After("\"")),
            ("printf '%s\\n' \"\\$(\" %n", Printed::After("$(\n")),
            ("printf '%s\\n' \\%n", Printed::Literally("%n\n")),
            ("printf '%s\\n' \\\n%n", Printed::Name),
            (": $(( 1 )) && printf '%s\\n' %n", Printed::Name),
            ("printf '%s\\n' \"${HOME:+%n}\"", Printed::Name),
            ("eval printf \"'%s\\n'\" %n", Printed::Something),
            ("cat <<END\n%n\nEND", Printed::Something),
            ("printf '%s\\n' $%n", Printed::Something),
            ("printf '%s\\n' `printf '%s' %n`", Printed::Something),
        ];
        let pwned = root.join("PWNED");
        let mut failures = Vec::new();
        for name in names {
            let document = root.join(name);
            for &(template, printed) in commands {
                let command = match expand(template, Some(&document), root) {
                    Ok(command) => command,
                    Err(why) => {
                        if name.chars().all(|c| c.is_alphanumeric() || " .".contains(c)) {
                            failures.push(format!("{template:?} refused {name:?}: {why}"));
                        }
                        continue;
                    }
                };
                let output = std::process::Command::new("/bin/sh")
                    .arg("-c")
                    .arg(&command)
                    .current_dir(root)
                    .output()
                    .unwrap();
                if pwned.exists() {
                    failures.push(format!("{template:?} with {name:?} ran a command: {command:?}"));
                    std::fs::remove_file(&pwned).unwrap();
                }
                // As the name is written: punctuation first gets "./".
                let written = match name.chars().next() {
                    Some(c) if c.is_ascii_punctuation() => format!("./{name}"),
                    _ => name.to_string(),
                };
                let expected = match printed {
                    Printed::Name => format!("{written}\n"),
                    Printed::After(before) => format!("{before}{written}\n"),
                    Printed::Literally(text) => text.to_string(),
                    Printed::Something => continue,
                };
                let got = String::from_utf8_lossy(&output.stdout);
                if got != expected {
                    failures.push(format!("{template:?} with {name:?} printed {got:?}, not {expected:?}"));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// What a command in [`names_stay_names`] prints.
    #[derive(Clone, Copy)]
    enum Printed {
        /// The name, as it was written into the command.
        Name,
        /// This text, then the name.
        After(&'static str),
        /// This, whatever the name.
        Literally(&'static str),
        /// Something; only that it runs nothing is checked.
        Something,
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
