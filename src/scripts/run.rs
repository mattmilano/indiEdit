//! Running a script or plugin command: in the document's folder, with the
//! document's details in its environment and its input on standard input,
//! on a thread of its own so the editor stays responsive.

use super::Command;
use crate::execution::boxes::Ending;
use crate::execution::{self, Request, Target};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

/// The document a command is run for.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub file: Option<PathBuf>,
    pub language: Option<String>,
    /// 1-based.
    pub line: i32,
    pub column: i32,
    pub word: String,
    pub selection: String,
    /// The project's folder (or the sidebar's).
    pub project: Option<PathBuf>,
}

/// How a command finished.
#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub code: Option<i32>,
    pub output: String,
    pub errors: String,
}

impl Finished {
    pub fn succeeded(&self) -> bool {
        self.code == Some(0)
    }
}

/// The longest a command may take.
pub const TIME_LIMIT: Duration = Duration::from_secs(120);

/// The environment a command is given: `INDIEDIT_` variables for the
/// document.
pub fn environment(context: &Context) -> Vec<(String, String)> {
    let file = context.file.as_ref().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let name = context.file.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let dir = context.file.as_ref().and_then(|p| p.parent()).map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    // Very long selections go on standard input only.
    let selection = if context.selection.len() <= 64 * 1024 { context.selection.clone() } else { String::new() };
    vec![
        ("INDIEDIT_FILE".into(), file),
        ("INDIEDIT_FILE_NAME".into(), name),
        ("INDIEDIT_FILE_DIR".into(), dir),
        ("INDIEDIT_LANGUAGE".into(), context.language.clone().unwrap_or_default()),
        ("INDIEDIT_LINE".into(), context.line.to_string()),
        ("INDIEDIT_COLUMN".into(), context.column.to_string()),
        ("INDIEDIT_WORD".into(), context.word.clone()),
        ("INDIEDIT_SELECTION".into(), selection),
        ("INDIEDIT_PROJECT".into(), context.project.as_ref().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()),
    ]
}

/// Where a command runs: the document's folder, else the project's, else
/// the home folder.
pub fn folder(context: &Context) -> PathBuf {
    context
        .file
        .as_ref()
        .and_then(|p| p.parent())
        .filter(|p| p.is_dir())
        .map(PathBuf::from)
        .or_else(|| context.project.clone().filter(|p| p.is_dir()))
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Whether `program` runs Python on code that is not a script file of its
/// own: `-m module`, `-c code`, or standard input. Python looks for those
/// imports first in the folder it runs in, the document's, where someone
/// else's `json.py` would run in place of the `json` module. PYTHONSAFEPATH
/// (Python 3.11 and later) stops that. A script keeps its own folder.
fn python_without_script(program: &[String]) -> bool {
    let Some((first, mut args)) = program.split_first() else {
        return false;
    };
    let name = |path: &str| std::path::Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
    // "env NAME=value python3 ...": the program env runs.
    if name(first) == "env" {
        let skipped = args.iter().take_while(|a| a.starts_with('-') || a.contains('=')).count();
        return python_without_script(&args[skipped..]);
    }
    if !name(first).starts_with("python") {
        return false;
    }
    while let Some((arg, rest)) = args.split_first() {
        args = rest;
        match arg.strip_prefix('-') {
            None => return false,
            Some("") => return true,
            Some(long) if long.starts_with('-') => {}
            Some(flags) => {
                for (i, c) in flags.char_indices() {
                    match c {
                        'm' | 'c' => return true,
                        // These take a value: the rest of the word, or the next.
                        'W' | 'X' => {
                            if i + 1 == flags.len() && !args.is_empty() {
                                args = &args[1..];
                            }
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    true
}

/// Run `program` (a program and its arguments) on `target` (ready, if it is
/// a box) for `context`, with `input` on its standard input, waiting at most
/// `limit`. Blocks: call it on a thread of its own.
pub fn run_blocking(target: &Target, program: &[String], context: &Context, input: Option<&str>, limit: Duration) -> Result<Finished, String> {
    let first = program.first().ok_or("nothing to run")?;
    let dir = folder(context);
    let mut request = Request::new(program, &dir);
    if python_without_script(program) {
        request.env.push(("PYTHONSAFEPATH".into(), "1".into()));
    }
    // The document by the name it has there.
    let there = |path: &PathBuf| execution::path_in(target, path).unwrap_or_else(|| path.clone());
    let context =
        &Context { file: context.file.as_ref().map(there), project: context.project.as_ref().map(there), ..context.clone() };
    request.env.extend(environment(context).into_iter().map(|(name, value)| (name.into(), value.into())));
    let (mut child, job) = execution::start(target, &request, |command| {
        command
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    })
    .map_err(|e| format!("{} could not be run: {}", first, e))?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let text = text.to_string();
        // A thread of its own: a command may print before reading it all.
        std::thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let read = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).to_string()
        })
    };
    let output = read(Box::new(child.stdout.take().expect("piped stdout")));
    let errors = read(Box::new(child.stderr.take().expect("piped stderr")));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > limit => {
                job.kill();
                let _ = child.wait();
                job.ended();
                return Err(format!("it took longer than {} seconds, so it was stopped", limit.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(e.to_string()),
        }
    };
    match job.ended() {
        Ending::Ran => {}
        Ending::NoFolder => return Err(format!("the box \u{201c}{}\u{201d} has no folder {}", target.label(), dir.display())),
        Ending::NotStarted => {
            let said = errors.join().unwrap_or_default();
            return Err(format!("Podman could not start it in the box \u{201c}{}\u{201d}: {}", target.label(), said.trim()));
        }
    }
    Ok(Finished {
        code: status.code(),
        output: output.join().unwrap_or_default(),
        errors: errors.join().unwrap_or_default(),
    })
}

/// Run `command` on `target` for `context` in the background.
pub async fn run(target: &Target, command: &Command, context: &Context, input: Option<String>) -> Result<Finished, String> {
    let program = command.run.clone();
    let context = context.clone();
    let target = target.clone();
    gio::spawn_blocking(move || run_blocking(&target, &program, &context, input.as_deref(), TIME_LIMIT))
        .await
        .unwrap_or_else(|_| Err("the command failed".into()))
}

/// Run a shell command line (Apply Filter) on `target` for `context`.
pub async fn run_shell(target: &Target, line: &str, context: &Context, input: Option<String>) -> Result<Finished, String> {
    let program = vec!["sh".to_string(), "-c".to_string(), line.to_string()];
    let context = context.clone();
    let target = target.clone();
    gio::spawn_blocking(move || run_blocking(&target, &program, &context, input.as_deref(), TIME_LIMIT))
        .await
        .unwrap_or_else(|_| Err("the command failed".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Python run by a command never imports from the document's folder,
    /// which may be someone else's: there a json.py would run in place of
    /// the json module. A script still imports from its own folder.
    #[test]
    fn python_does_not_import_from_the_documents_folder() {
        let version = std::process::Command::new("python3").arg("-c").arg("import sys; print(sys.version_info >= (3, 11))").output();
        if !version.is_ok_and(|v| v.stdout.starts_with(b"True")) {
            eprintln!("skipped: needs Python 3.11 or later");
            return;
        }
        let tree = crate::ui::test_support::TempTree::new(&[]);
        tree.write("docs/json.py", "open('PWNED', 'w').close()\nraise SystemExit('hijacked')\n");
        tree.write("docs/doc.json", "{}");
        tree.write("plugin/helper.py", "WORD = 'helped'\n");
        tree.write("plugin/main.py", "import helper, json\nprint(helper.WORD, json.dumps(1))\n");
        let context = Context { file: Some(tree.path().join("docs/doc.json")), ..Default::default() };
        let words = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        let cases: &[(Vec<String>, Option<&str>, &str)] = &[
            (words("python3 -m json.tool --indent 1"), Some("{\"a\":1}"), "{\n \"a\": 1\n}\n"),
            (words("python3 -Bm json.tool --indent 1"), Some("{\"a\":1}"), "{\n \"a\": 1\n}\n"),
            (words("python3 -W ignore -m json.tool --indent 1"), Some("{\"a\":1}"), "{\n \"a\": 1\n}\n"),
            (vec!["python3".into(), "-c".into(), "import json; print(json.dumps(2))".into()], None, "2\n"),
            (words("python3 -"), Some("import json; print(json.dumps(3))"), "3\n"),
            (words("python3"), Some("import json; print(json.dumps(4))"), "4\n"),
            (words("env LC_ALL=C python3 -m json.tool --indent 1"), Some("{\"a\":1}"), "{\n \"a\": 1\n}\n"),
        ];
        for (program, input, expected) in cases {
            let done = run_blocking(&Target::Host, program, &context, *input, TIME_LIMIT).unwrap();
            assert!(!tree.path().join("docs/PWNED").exists(), "{program:?} imported the folder's json.py");
            assert_eq!(done.output, *expected, "{program:?}: {}", done.errors);
        }
        let main = tree.path().join("plugin/main.py").to_string_lossy().to_string();
        let done = run_blocking(&Target::Host, &["python3".to_string(), main], &context, None, TIME_LIMIT).unwrap();
        assert_eq!(done.output, "helped 1\n", "{}", done.errors);
    }

    #[test]
    fn running() {
        let context = Context {
            file: Some(PathBuf::from("/tmp/notes.txt")),
            language: Some("markdown".into()),
            line: 3,
            column: 5,
            word: "hello".into(),
            selection: "b\na\n".into(),
            project: None,
        };
        let sh = |line: &str| vec!["sh".to_string(), "-c".to_string(), line.to_string()];
        let done = run_blocking(&Target::Host, &sh("sort"), &context, Some("b\na\n"), TIME_LIMIT).unwrap();
        assert_eq!(done, Finished { code: Some(0), output: "a\nb\n".into(), errors: String::new() });
        let done = run_blocking(&Target::Host, &sh("echo $INDIEDIT_FILE_NAME $INDIEDIT_LINE:$INDIEDIT_COLUMN $INDIEDIT_WORD $INDIEDIT_LANGUAGE; pwd"), &context, None, TIME_LIMIT).unwrap();
        assert_eq!(done.output, "notes.txt 3:5 hello markdown\n/tmp\n");
        let failed = run_blocking(&Target::Host, &sh("echo oops >&2; exit 3"), &context, None, TIME_LIMIT).unwrap();
        assert_eq!((failed.code, failed.errors.as_str(), failed.succeeded()), (Some(3), "oops\n", false));
        // A command that reads nothing but prints a lot does not stall.
        let big = "x".repeat(1_000_000);
        let done = run_blocking(&Target::Host, &sh("head -c 10; cat > /dev/null"), &context, Some(&big), TIME_LIMIT).unwrap();
        assert_eq!(done.output.len(), 10);
        let slow = run_blocking(&Target::Host, &sh("sleep 5"), &context, None, Duration::from_millis(200));
        assert!(slow.unwrap_err().contains("longer than"));
        assert!(run_blocking(&Target::Host, &["/no/such/program".to_string()], &context, None, TIME_LIMIT).is_err());
    }
}
