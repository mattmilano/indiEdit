//! Language server tests, against a small fake server written in Python
//! (`src/lsp/testdata/fake_server.py`). They run inside the single widget
//! test, as GTK and the language server manager live on one thread.

use super::test_support::TempTree;
use super::widget_tests::pump_until;
use crate::config::Settings;
use crate::editor::EditorView;
use crate::lsp::manager;
use gtk4::prelude::*;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const FAKE_SERVER: &str = include_str!("../lsp/testdata/fake_server.py");

/// A project whose C files are served by the fake server, installed under
/// clangd's name.
pub(super) struct FakeProject {
    pub tree: TempTree,
}

impl FakeProject {
    /// None, after saying so, when there is no Python to run the server.
    pub fn new() -> Option<Self> {
        let python = std::process::Command::new("python3").arg("--version").output();
        if !python.map(|o| o.status.success()).unwrap_or(false) {
            eprintln!("skipping language server tests: python3 is not installed");
            return None;
        }
        let tree = TempTree::new(&[]);
        tree.write("bin/clangd", FAKE_SERVER);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tree.path().join("bin/clangd"), std::fs::Permissions::from_mode(0o755)).unwrap();
        tree.write("proj/compile_commands.json", "[]");
        manager().use_servers_in(vec![tree.path().join("bin")]);
        Some(FakeProject { tree })
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.tree.path().join("proj").join(name)
    }

    /// Open `name` (written with `text`) in an editor followed by the server.
    pub fn open(&self, name: &str, text: &str) -> EditorView {
        self.tree.write(&format!("proj/{name}"), text);
        let editor = EditorView::new(&Settings::default());
        editor.load_file(&self.file(name)).unwrap();
        manager().attach(&editor);
        editor
    }

    /// Everything the server has received, in order.
    pub fn log(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.tree.path().join("bin/log.jsonl")).unwrap_or_default();
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    /// The messages received with `method`.
    pub fn received(&self, method: &str) -> Vec<Value> {
        self.log().into_iter().filter(|m| m["method"] == method).collect()
    }

    /// Wait until the server has received the answer to its request `id`.
    pub fn wait_for_answer(&self, id: &str) -> Value {
        let found = RefCell::new(None);
        let arrived = pump_until(
            || {
                found.replace(self.log().into_iter().find(|m| m["id"] == id && m.get("method").is_none()));
                found.borrow().is_some()
            },
            5000,
        );
        assert!(arrived, "the server's request {id} was not answered");
        found.into_inner().unwrap()
    }

    /// Wait until the server has received a message with `method` that
    /// `check` accepts.
    pub fn wait_for(&self, method: &str, check: impl Fn(&Value) -> bool, what: &str) -> Value {
        let found = RefCell::new(None);
        let arrived = pump_until(
            || {
                let hit = self.received(method).into_iter().find(|m| check(m));
                let done = hit.is_some();
                found.replace(hit);
                done
            },
            5000,
        );
        assert!(arrived, "the server did not receive {what}; it received {:#?}", self.log());
        found.into_inner().unwrap()
    }
}

impl Drop for FakeProject {
    fn drop(&mut self) {
        manager().stop_all();
        manager().use_servers_in(Vec::new());
    }
}

fn wait(done: impl Fn() -> bool, what: &str) {
    assert!(pump_until(done, 5000), "{what}");
}

fn status(editor: &EditorView) -> String {
    manager().status(editor).unwrap_or_default()
}

/// The text the problems at `line`, character `column`, describe.
fn problems_at(editor: &EditorView, line: i32, column: i32) -> Vec<String> {
    let buffer = editor.text_buffer().unwrap();
    let iter = buffer.iter_at_line_offset(line, column).unwrap();
    editor.lsp_diagnostics_at(&iter).iter().map(|d| d.message.clone()).collect()
}

/// Wait until the server has handled everything sent to it so far: it
/// handles messages in order, so answering a request means it is done.
pub(super) fn round_trip(doc: &crate::lsp::manager::Doc) {
    let done = Rc::new(std::cell::Cell::new(false));
    let flag = done.clone();
    doc.client.request("textDocument/hover", json!({
        "textDocument": doc.identifier(), "position": { "line": 0, "character": 0 },
    }), move |_| flag.set(true));
    wait(|| done.get(), "the server did not answer");
}

fn uri(path: &Path) -> String {
    crate::lsp::protocol::path_to_uri(path)
}

/// Starting a server, the handshake, keeping its copy of the text up to
/// date, showing its problems, and coping when it stops.
pub(super) fn check_language_server_sync() {
    // Every built-in server's language is one GtkSourceView has (Zig only
    // in versions newer than some these tests run with).
    let unknown: Vec<_> = crate::lsp::servers::unknown_builtin_languages().into_iter().filter(|l| *l != "zig").collect();
    assert!(unknown.is_empty(), "GtkSourceView has no language {unknown:?}");

    let Some(project) = FakeProject::new() else { return };
    let main_c = project.file("main.c");
    // The emoji takes two UTF-16 code units but is one character here.
    let editor = project.open("main.c", "int x;\n// \u{1f600} bad\nmeh\n");
    assert_eq!(status(&editor), "clangd: starting\u{2026}");

    // The handshake: initialize, then initialized, then the document.
    wait(|| editor.lsp_problem_counts() == (1, 1), "the server's problems were not shown");
    let methods: Vec<String> =
        project.log().iter().filter_map(|m| m["method"].as_str().map(String::from)).collect();
    assert_eq!(methods[..3], ["initialize", "initialized", "textDocument/didOpen"]);
    let init = &project.received("initialize")[0]["params"];
    assert_eq!(init["rootUri"], uri(&project.file("")).trim_end_matches('/'));
    assert_eq!(init["capabilities"]["general"]["positionEncodings"][0], "utf-32");
    let open = &project.received("textDocument/didOpen")[0]["params"]["textDocument"];
    assert_eq!(open["uri"], uri(&main_c));
    assert_eq!(open["languageId"], "c");
    assert_eq!(open["version"], 1);
    // The server's own request was answered: one null per item asked about.
    let reply = project.wait_for_answer("ask-1");
    assert_eq!(reply["result"], json!([null, null]));

    // Problems sit where the server said, its UTF-16 positions converted.
    assert_eq!(problems_at(&editor, 1, 5), ["bad is an error"]);
    assert_eq!(problems_at(&editor, 1, 8), ["bad is an error"], "the end of the range");
    assert!(problems_at(&editor, 1, 4).is_empty(), "before the range");
    assert_eq!(problems_at(&editor, 2, 0), ["meh is a warning"]);
    assert_eq!(status(&editor), "clangd: 1 error, 1 warning");

    // Typing sends the new text once typing pauses, as one change.
    let buffer = editor.text_buffer().unwrap();
    for piece in ["b", "a", "d\n"] {
        buffer.insert(&mut buffer.end_iter(), piece);
    }
    assert!(project.received("textDocument/didChange").is_empty(), "sent before the pause");
    let change = project.wait_for("textDocument/didChange", |_| true, "the edited text");
    assert_eq!(change["params"]["textDocument"]["version"], 2);
    assert_eq!(change["params"]["contentChanges"][0]["text"], editor.text());
    wait(|| editor.lsp_problem_counts() == (2, 1), "the new problem was not shown");
    assert_eq!(status(&editor), "clangd: 2 errors, 1 warning");
    assert_eq!(project.received("textDocument/didChange").len(), 1, "one change for the burst of typing");

    // A request sends pending text first, whatever the timer.
    buffer.insert(&mut buffer.end_iter(), "meh\n");
    let doc = manager().document(&editor).expect("followed");
    project.wait_for("textDocument/didChange", |m| m["params"]["textDocument"]["version"] == 3, "version 3");

    // Requests get their answers; unknown ones get errors.
    let answers: Rc<RefCell<Vec<Result<Value, String>>>> = Rc::default();
    let log = answers.clone();
    doc.client.request("textDocument/hover", json!({
        "textDocument": doc.identifier(), "position": { "line": 0, "character": 4 },
    }), move |r| log.borrow_mut().push(r));
    let log = answers.clone();
    doc.client.request("made/up", json!({}), move |r| log.borrow_mut().push(r));
    wait(|| answers.borrow().len() == 2, "requests were not answered");
    assert_eq!(answers.borrow()[0].as_ref().unwrap()["contents"]["value"], "**x** is a word");
    assert!(answers.borrow()[1].as_ref().unwrap_err().contains("unknown method"));

    // Saving tells the server, which asked to know.
    assert!(editor.save_file(&main_c).is_ok());
    project.wait_for("textDocument/didSave", |m| m["params"]["textDocument"]["uri"] == uri(&main_c), "didSave");

    // Progress shows in the status until it ends.
    let progress = |value: Value| doc.client.notify("fake/progress", json!({ "token": "t1", "value": value }));
    progress(json!({ "kind": "begin", "title": "Indexing", "percentage": 50 }));
    wait(|| status(&editor) == "clangd: Indexing 50%", "progress was not shown");
    progress(json!({ "kind": "report", "message": "3/4 files", "percentage": 75 }));
    wait(|| status(&editor) == "clangd: Indexing \u{2013} 3/4 files 75%", "progress did not update");
    progress(json!({ "kind": "end" }));
    wait(|| status(&editor) == "clangd: 2 errors, 2 warnings", "progress did not end");

    // Problems reported for a file that is not open appear when it opens,
    // before the server has looked at it again.
    project.tree.write("proj/other.c", "bad\n");
    doc.client.notify("fake/publish", json!({ "uri": uri(&project.file("other.c")) }));
    round_trip(&doc);
    let other = EditorView::new(&Settings::default());
    other.load_file(&project.file("other.c")).unwrap();
    manager().attach(&other);
    assert_eq!(other.lsp_problem_counts(), (1, 0), "remembered problems not shown");
    // The same project's documents share one server.
    let other_doc = manager().document(&other).expect("other followed");
    assert!(Rc::ptr_eq(&other_doc.client, &doc.client));
    // Attaching again changes nothing.
    manager().attach(&other);
    round_trip(&doc);
    assert_eq!(project.received("textDocument/didOpen").len(), 2);

    // Closing a document tells the server and clears its problems.
    manager().detach(&other);
    project.wait_for("textDocument/didClose", |m| m["params"]["textDocument"]["uri"] == uri(&project.file("other.c")), "didClose");
    assert_eq!(other.lsp_problem_counts(), (0, 0));
    assert!(manager().document(&other).is_none());

    // A server that stops: waiting requests fail, the status says so.
    let failed: Rc<RefCell<Option<Result<Value, String>>>> = Rc::default();
    let log = failed.clone();
    doc.client.request("fake/never", json!({}), move |r| {
        log.replace(Some(r));
    });
    doc.client.notify("fake/crash", json!({}));
    wait(|| failed.borrow().is_some(), "the waiting request was not failed");
    assert_eq!(failed.borrow().clone().unwrap(), Err("clangd stopped".to_string()));
    wait(|| status(&editor) == "clangd stopped", "the status did not say the server stopped");
    drop(doc);
    drop(other_doc);

    // Restarting starts a fresh server and opens the document again.
    manager().restart(&editor);
    assert_eq!(status(&editor), "clangd: starting\u{2026}");
    wait(|| project.received("initialize").len() == 2, "no second server");
    wait(|| status(&editor) == "clangd: 2 errors, 2 warnings", "the restarted server's problems were not shown");

    // Turning language servers off closes everything; on follows again.
    manager().set_enabled(false);
    assert_eq!(manager().status(&editor), None);
    assert_eq!(editor.lsp_problem_counts(), (0, 0));
    project.wait_for("shutdown", |_| true, "shutdown");
    manager().set_enabled(true);
    manager().attach(&editor);
    wait(|| editor.lsp_problem_counts() == (2, 2), "problems did not come back");

    // A language with no server installed says what to install.
    let tree = TempTree::new(&[]);
    tree.write("x.py", "print(1)\n");
    let python = EditorView::new(&Settings::default());
    python.load_file(&tree.path().join("x.py")).unwrap();
    manager().attach(&python);
    let note = status(&python);
    assert!(note.starts_with("No language server (install pyright-langserver or "), "{note}");
    // Plain text has no server and nothing to say.
    tree.write("notes.txt", "hello\n");
    let text = EditorView::new(&Settings::default());
    text.load_file(&tree.path().join("notes.txt")).unwrap();
    manager().attach(&text);
    assert_eq!(manager().status(&text), None);
}

/// Run `future` on the main loop until it finishes.
fn run<T: 'static>(future: impl std::future::Future<Output = T> + 'static) -> T {
    let result: Rc<RefCell<Option<T>>> = Rc::default();
    let slot = result.clone();
    glib::MainContext::default().spawn_local(async move {
        slot.replace(Some(future.await));
    });
    wait(|| result.borrow().is_some(), "the request did not finish");
    let value = result.borrow_mut().take().unwrap();
    value
}

fn wait_until_ready(editor: &EditorView) {
    wait(|| manager().capabilities(editor).is_some(), "the server did not start");
}

/// Put the cursor at `line` and character `column` (from 0).
fn place_cursor(editor: &EditorView, line: i32, column: i32) {
    let buffer = editor.text_buffer().unwrap();
    buffer.place_cursor(&buffer.iter_at_line_offset(line, column).unwrap());
}

fn offset_of(editor: &EditorView, line: i32, column: i32) -> i32 {
    editor.text_buffer().unwrap().iter_at_line_offset(line, column).unwrap().offset()
}

fn labels(model: &impl IsA<gio::ListModel>) -> Vec<String> {
    use crate::lsp::completion::LspProposal;
    (0..model.n_items())
        .filter_map(|i| model.item(i).and_downcast::<LspProposal>())
        .map(|p| p.proposal().item.label.clone())
        .collect()
}

fn proposal(store: &gio::ListStore, label: &str) -> Rc<crate::lsp::completion::Proposal> {
    use crate::lsp::completion::LspProposal;
    (0..store.n_items())
        .filter_map(|i| store.item(i).and_downcast::<LspProposal>())
        .map(|p| p.proposal())
        .find(|p| p.item.label == label)
        .unwrap_or_else(|| panic!("no {label} proposal"))
}

/// Completion: asking, narrowing as more is typed, and inserting plain
/// text, snippets, and the server's own edits.
pub(super) fn check_language_server_completion() {
    use crate::lsp::completion::{ask, insert, narrowed};

    let Some(project) = FakeProject::new() else { return };
    let editor = project.open("comp.c", "int x;\n  ga\n  al\nx.\n");
    wait_until_ready(&editor);
    let buffer = editor.text_buffer().unwrap();

    // Asked at the end of "ga": the server's ranking comes first.
    let (store, incomplete) = run({
        let editor = editor.clone();
        let (begin, end) = (offset_of(&editor, 1, 2), offset_of(&editor, 1, 4));
        async move { ask(&editor, begin, end).await }
    })
    .expect("completion answered");
    assert!(!incomplete);
    assert_eq!(labels(&store), ["gamma", "alpha", "beta"]);
    let request = project.wait_for("textDocument/completion", |_| true, "the completion request");
    assert_eq!(request["params"]["position"], json!({ "line": 1, "character": 4 }));
    assert_eq!(request["params"]["context"]["triggerKind"], 1);

    // Typing narrows the list: letters in order, matches at the start first.
    assert_eq!(labels(&narrowed(&store, "ga")), ["gamma"]);
    assert_eq!(labels(&narrowed(&store, "")), ["gamma", "alpha", "beta"]);
    assert_eq!(labels(&narrowed(&store, "BT")), ["beta"]);
    assert_eq!(labels(&narrowed(&store, "a")), ["alpha", "gamma", "beta"]);

    // The server's range ends at the cursor; text typed since it was asked
    // is replaced too. Its extra edit (an include) goes in as well, and one
    // undo takes both back.
    buffer.insert(&mut buffer.iter_at_line_offset(1, 4).unwrap(), "m");
    let before = editor.text();
    let (begin, end) = (buffer.iter_at_line_offset(1, 2).unwrap(), buffer.iter_at_line_offset(1, 5).unwrap());
    insert(&editor, &proposal(&store, "gamma"), &begin, &end);
    assert_eq!(editor.text(), "#include <gamma.h>\nint x;\n  gamma_full\n  al\nx.\n");
    buffer.undo();
    assert_eq!(editor.text(), before, "one undo");

    // A snippet: Tab stops become placeholders, the first one selected.
    let (store, _) = run({
        let editor = editor.clone();
        let (begin, end) = (offset_of(&editor, 2, 2), offset_of(&editor, 2, 4));
        async move { ask(&editor, begin, end).await }
    })
    .unwrap();
    let (begin, end) = (buffer.iter_at_line_offset(2, 2).unwrap(), buffer.iter_at_line_offset(2, 4).unwrap());
    insert(&editor, &proposal(&store, "alpha"), &begin, &end);
    assert_eq!(super::widget_tests::line_text(&editor, 2), "  alpha(x)");
    let (start, stop) = buffer.selection_bounds().expect("the placeholder is selected");
    assert_eq!(buffer.text(&start, &stop, false), "x");

    // A plain item replaces the word being typed.
    let (begin, end) = (buffer.iter_at_line_offset(3, 0).unwrap(), buffer.iter_at_line_offset(3, 1).unwrap());
    insert(&editor, &proposal(&store, "beta"), &begin, &end);
    assert_eq!(super::widget_tests::line_text(&editor, 3), "beta.");

    // After a trigger character the server is told which.
    let (begin, end) = (offset_of(&editor, 3, 5), offset_of(&editor, 3, 5));
    run({
        let editor = editor.clone();
        async move { ask(&editor, begin, end).await }
    })
    .unwrap();
    project.wait_for(
        "textDocument/completion",
        |m| m["params"]["context"] == json!({ "triggerKind": 2, "triggerCharacter": "." }),
        "a trigger character completion",
    );
}

/// Hover, Go to Definition, Find References, Rename, and Format.
pub(super) fn check_language_server_navigation() {
    use crate::lsp::actions::{self, word_at_cursor, Place};
    use crate::lsp::hover::hover_at;

    let Some(project) = FakeProject::new() else { return };
    project.tree.write("proj/other.c", "def shared\nint total = shared + helper;\n");
    let nav = project.file("nav.c");
    let other = project.file("other.c");
    let editor = project.open("nav.c", "see other.c\ndef helper\nint x = helper + shared;   \n\u{1f600} helper bad\n");
    wait_until_ready(&editor);
    let place = |path: &Path, line: u32, column: u32, text: &str| Place {
        path: path.to_path_buf(),
        line,
        column,
        text: text.to_string(),
    };

    // The word at the cursor, which may be just after it.
    place_cursor(&editor, 2, 10);
    assert_eq!(word_at_cursor(&editor).as_deref(), Some("helper"));
    place_cursor(&editor, 2, 14);
    assert_eq!(word_at_cursor(&editor).as_deref(), Some("helper"));
    place_cursor(&editor, 2, 15);
    assert_eq!(word_at_cursor(&editor), None);

    // Hover: the server's text, and any problems there.
    let hover = |line, column| {
        let editor = editor.clone();
        let offset = offset_of(&editor, line, column);
        run(async move { hover_at(&editor, offset).await })
    };
    let (problems, text) = hover(2, 9);
    assert!(problems.is_empty());
    assert_eq!(text.as_deref(), Some("<b>helper</b> is a word"));
    let (problems, text) = hover(3, 10);
    assert_eq!(problems.iter().map(|p| p.message.as_str()).collect::<Vec<_>>(), ["bad is an error"]);
    assert_eq!(text.as_deref(), Some("<b>bad</b> is a word"));

    // Definitions, in this file and in one not open.
    let definition = || {
        let editor = editor.clone();
        run(async move { actions::definition(&editor).await })
    };
    place_cursor(&editor, 2, 9);
    assert_eq!(definition().unwrap(), [place(&nav, 1, 4, "def helper")]);
    place_cursor(&editor, 2, 19);
    assert_eq!(definition().unwrap(), [place(&other, 0, 4, "def shared")]);
    place_cursor(&editor, 2, 4);
    assert_eq!(definition().unwrap(), []);

    // References, in order, with columns in characters (after the emoji,
    // which the server counts as two).
    place_cursor(&editor, 2, 9);
    let found = {
        let editor = editor.clone();
        run(async move { actions::references(&editor).await })
    }
    .unwrap();
    assert_eq!(
        found,
        [
            place(&nav, 1, 4, "def helper"),
            place(&nav, 2, 8, "int x = helper + shared;   "),
            place(&nav, 3, 2, "\u{1f600} helper bad"),
            place(&other, 1, 21, "int total = shared + helper;"),
        ]
    );

    // The References tab lists them and opens the one chosen.
    let panel = super::references::ReferencesPanel::new();
    let opened: Rc<RefCell<Vec<(PathBuf, u32, u32)>>> = Rc::default();
    let log = opened.clone();
    panel.connect_open(move |path, line, column| log.borrow_mut().push((path.to_path_buf(), line, column)));
    panel.show("4 references", found, Some(&project.file("")));
    assert_eq!(panel.title(), "4 references");
    assert_eq!(panel.rows()[2], ("nav.c".to_string(), 4, "\u{1f600} helper bad".to_string()));
    assert_eq!(panel.rows()[3].0, "other.c");
    panel.activate(2);
    assert_eq!(*opened.borrow(), [(nav.clone(), 4, 3)], "lines and columns from 1");

    // Rename: every file's changes go into an editor, opening files not
    // open, and nothing is saved.
    let changes = {
        let editor = editor.clone();
        run(async move { actions::rename(&editor, "assist").await })
    }
    .unwrap();
    assert_eq!(changes.edit_count(), 4);
    let other_editor: Rc<RefCell<Option<EditorView>>> = Rc::default();
    let failed = actions::apply(&changes, |path| {
        if path == nav {
            return Some(editor.clone());
        }
        let opened = EditorView::new(&Settings::default());
        opened.load_file(path).ok()?;
        other_editor.replace(Some(opened.clone()));
        Some(opened)
    });
    assert!(failed.is_empty());
    assert_eq!(editor.text(), "see other.c\ndef assist\nint x = assist + shared;   \n\u{1f600} assist bad\n");
    let other_editor = other_editor.borrow().clone().expect("other.c opened");
    assert_eq!(other_editor.text(), "def shared\nint total = shared + assist;\n");
    assert!(other_editor.is_modified());
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "def shared\nint total = shared + helper;\n");

    // The server's refusal is passed on.
    place_cursor(&editor, 2, 15);
    let refused = {
        let editor = editor.clone();
        run(async move { actions::rename(&editor, "y").await })
    };
    assert_eq!(refused.unwrap_err(), "There is nothing to rename here");

    // Format: only what differs changes, and the cursor keeps its line.
    place_cursor(&editor, 2, 5);
    let format = || {
        let editor = editor.clone();
        run(async move { actions::format(&editor).await })
    };
    assert_eq!(format(), Ok(1));
    assert_eq!(super::widget_tests::line_text(&editor, 2), "int x = assist + shared;");
    assert_eq!(editor.cursor_position(), (3, 6));
    let request = project.wait_for("textDocument/formatting", |_| true, "the formatting request");
    assert_eq!(request["params"]["options"], json!({ "tabSize": 4, "insertSpaces": true }));
    assert_eq!(format(), Ok(0), "nothing left to do");

    // Without a server, the actions say why.
    let tree = TempTree::new(&[]);
    tree.write("notes.txt", "hello\n");
    let text = EditorView::new(&Settings::default());
    text.load_file(&tree.path().join("notes.txt")).unwrap();
    manager().attach(&text);
    let none = run(async move { actions::definition(&text).await });
    assert_eq!(none.unwrap_err(), "No language server is following this document");
}
