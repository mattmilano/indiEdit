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

pub(super) const FAKE_SERVER: &str = include_str!("../lsp/testdata/fake_server.py");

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
        tree.write_program("bin/clangd", FAKE_SERVER);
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

/// Quick fixes: offered for the problems at the cursor, then made directly,
/// after asking for their edit, or by the server sending the edit back.
pub(super) fn check_language_server_code_actions() {
    use crate::lsp::actions;

    let Some(project) = FakeProject::new() else { return };
    let path = project.file("fix.c");
    let editor = project.open("fix.c", "int a = bad;\nint b = 2;\nint c = 3;\n");
    wait_until_ready(&editor);
    wait(|| editor.lsp_problem_counts() == (1, 0), "the problem was not shown");
    let offered = || {
        let editor = editor.clone();
        run(async move { actions::code_actions(&editor).await }).expect("code actions")
    };
    let titles = |list: &[crate::lsp::protocol::CodeAction]| list.iter().map(|a| a.title.clone()).collect::<Vec<_>>();
    // Makes edits in this document only.
    let apply = || {
        let (editor, path) = (editor.clone(), path.clone());
        move |changes: &actions::WorkspaceChanges| actions::apply(changes, |p| (p == path).then(|| editor.clone()))
    };

    // At the problem: its fix first, then the rest, unusable ones last.
    place_cursor(&editor, 0, 9);
    let list = offered();
    assert_eq!(titles(&list), ["Replace bad with good", "Uppercase word", "Delete line", "Extract function"]);
    // The problem went back exactly as the server sent it.
    let request = project.wait_for("textDocument/codeAction", |_| true, "the code action request");
    let sent = &request["params"]["context"]["diagnostics"];
    assert_eq!(sent.as_array().map(Vec::len), Some(1));
    assert_eq!(sent[0]["message"], "bad is an error");
    assert_eq!(sent[0]["source"], "fake");
    assert_eq!(sent[0]["range"], json!({ "start": { "line": 0, "character": 8 }, "end": { "line": 0, "character": 11 } }));
    assert_eq!(request["params"]["range"]["start"], json!({ "line": 0, "character": 9 }));
    // Elsewhere, no fix.
    place_cursor(&editor, 1, 4);
    assert_eq!(titles(&offered()), ["Uppercase word", "Delete line", "Extract function"]);

    // A fix with its edit.
    let fix = list[0].clone();
    let done = {
        let (editor, apply) = (editor.clone(), apply());
        run(async move { actions::run_code_action(&editor, &fix, apply).await })
    };
    assert_eq!(done, Ok(()));
    assert_eq!(editor.text(), "int a = good;\nint b = 2;\nint c = 3;\n");
    wait(|| editor.lsp_problem_counts() == (0, 0), "the fixed problem stayed");

    // One whose edit must be asked for.
    place_cursor(&editor, 1, 4);
    let uppercase = offered().into_iter().find(|a| a.title == "Uppercase word").unwrap();
    assert!(uppercase.edit.is_none());
    let done = {
        let (editor, apply) = (editor.clone(), apply());
        run(async move { actions::run_code_action(&editor, &uppercase, apply).await })
    };
    assert_eq!(done, Ok(()));
    project.wait_for("codeAction/resolve", |_| true, "the resolve request");
    assert_eq!(editor.text(), "int a = good;\nint B = 2;\nint c = 3;\n");

    // A command the server carries out by sending the edit to make.
    place_cursor(&editor, 2, 0);
    let delete = offered().into_iter().find(|a| a.title == "Delete line").unwrap();
    let done = {
        let (editor, apply) = (editor.clone(), apply());
        run(async move { actions::run_code_action(&editor, &delete, apply).await })
    };
    assert_eq!(done, Ok(()));
    let call = project.wait_for("workspace/executeCommand", |_| true, "the command");
    assert!(project.received("codeAction/resolve").len() == 1, "a command needs no resolving");
    assert_eq!(call["params"], json!({ "command": "fake.deleteLine", "arguments": [uri(&path), 2] }));
    assert_eq!(editor.text(), "int a = good;\nint B = 2;\n");
    assert_eq!(project.wait_for_answer("apply-1")["result"], json!({ "applied": true }));

    // One that cannot be used says why.
    let disabled = offered().into_iter().find(|a| a.title == "Extract function").unwrap();
    let refused = {
        let (editor, apply) = (editor.clone(), apply());
        run(async move { actions::run_code_action(&editor, &disabled, apply).await })
    };
    assert_eq!(refused, Err("Select an expression first".to_string()));

    // A server's edit to a file not open fails without a window to open it.
    let elsewhere = json!({ "changes": { uri(&project.file("closed.c")): [] } });
    assert!(!manager().apply_workspace_edit(crate::lsp::protocol::Encoding::Utf16, &elsewhere, &project.file("")));

    // An edit that creates a file, then writes in it (as "add a test" does).
    let new_file = project.file("tests/new_test.c");
    let creating = json!({ "documentChanges": [
        { "kind": "create", "uri": uri(&new_file) },
        { "textDocument": { "uri": uri(&new_file), "version": null }, "edits": [
            { "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } }, "newText": "int t;\n" }] },
    ] });
    let changes = actions::WorkspaceChanges::from_edit(&creating, crate::lsp::protocol::Encoding::Utf16, &project.file(""));
    let opened: Rc<RefCell<Option<EditorView>>> = Rc::default();
    let failed = actions::apply(&changes, |p| {
        let editor = EditorView::new(&Settings::default());
        editor.load_file(p).ok()?;
        opened.replace(Some(editor.clone()));
        Some(editor)
    });
    assert!(failed.is_empty() && changes.skipped == 0);
    assert_eq!(opened.borrow().as_ref().unwrap().text(), "int t;\n", "made in the editor");
    assert_eq!(std::fs::read_to_string(&new_file).unwrap(), "", "created empty, not yet saved");

    // A server asking for a file to be shown at a position.
    let shown: Rc<RefCell<Vec<(PathBuf, Option<crate::lsp::protocol::Position>)>>> = Rc::default();
    let log = shown.clone();
    manager().set_document_opener(Rc::new(move |path, position| {
        log.borrow_mut().push((path.to_path_buf(), position.map(|(p, _)| p)));
        true
    }));
    let doc = manager().document(&editor).unwrap();
    let done = {
        let client = doc.client.clone();
        let params = json!({ "command": "fake.show", "arguments": [uri(&path), 1] });
        run(async move { client.call("workspace/executeCommand", params).await })
    };
    assert_eq!(done, Ok(Value::Null));
    assert_eq!(project.wait_for_answer("show-1")["result"], json!({ "success": true }));
    assert_eq!(*shown.borrow(), [(path.clone(), Some(crate::lsp::protocol::Position { line: 1, character: 2 }))]);
}

/// Signature hints: what the server says, and the hint shown as a call is
/// typed.
pub(super) fn check_signature_hints() {
    use crate::lsp::actions::{self, SignatureTrigger};

    let Some(project) = FakeProject::new() else { return };
    let editor = project.open("sig.c", "r = max(1, 2);\ne = emoji(a, b);\n\n");
    wait_until_ready(&editor);
    let help = |line, column| {
        place_cursor(&editor, line, column);
        let editor = editor.clone();
        run(async move { actions::signature_help(&editor, SignatureTrigger::Invoked, false).await }).unwrap()
    };
    let first = help(0, 8).expect("inside max(");
    assert_eq!(first.signature().label, "max(int first, int second)");
    assert_eq!(first.signature().active_parameter, Some(0));
    assert_eq!(first.markup(), "<tt>max(<b><u>int first</u></b>, int second)</tt>\nthe first");
    assert_eq!(help(0, 11).unwrap().signature().active_parameter, Some(1));
    assert_eq!(help(0, 14), None, "after the call");
    // Offsets counted in UTF-16, past a character that takes two units.
    let emoji = help(1, 13).unwrap();
    assert_eq!(emoji.signature().parameters, [Some((6, 12)), Some((14, 19))]);
    assert_eq!(emoji.signature().active_parameter, Some(1));

    // Typing a call in a window shows the hint, follows the arguments,
    // and hides it after the call.
    let window = gtk4::Window::new();
    window.set_default_size(500, 200);
    window.set_child(Some(&editor));
    window.present();
    editor.focus_text();
    super::widget_tests::pump(200);
    let hints = editor.signature_hints().unwrap();
    let buffer = editor.text_buffer().unwrap();
    place_cursor(&editor, 2, 0);
    let type_char = |c: &str| {
        let mut end = buffer.iter_at_mark(&buffer.get_insert());
        buffer.insert(&mut end, c);
    };
    for c in ["s", "u", "m"] {
        type_char(c);
    }
    super::widget_tests::pump(200);
    assert_eq!(editor.signature_hint(), None, "no hint before the call");
    type_char("(");
    wait(|| editor.signature_hint().is_some(), "no hint after (");
    assert_eq!(editor.signature_hint().unwrap(), "sum(int first, int second)\nthe first");
    project.wait_for(
        "textDocument/signatureHelp",
        |m| m["params"]["context"]["triggerKind"] == 2 && m["params"]["context"]["triggerCharacter"] == "(",
        "a request for the ( typed",
    );
    type_char("1");
    type_char(",");
    wait(|| hints.markup().contains("<b><u>int second</u></b>"), "the hint did not move to the second argument");
    type_char(" 2");
    type_char(")");
    wait(|| editor.signature_hint().is_none(), "the hint stayed after the call");
    // Asked for again inside the call, it shows; Escape hides it.
    place_cursor(&editor, 2, 5);
    editor.show_signature_hints();
    wait(|| editor.signature_hint().is_some(), "no hint when asked for");
    hints.hide();
    assert_eq!(editor.signature_hint(), None);
    window.set_child(None::<&gtk4::Widget>);
    window.destroy();
}

/// Go to Symbol in Project: the servers' answers ranked, places found when
/// the server left them out, and the search window.
pub(super) fn check_workspace_symbols() {
    use crate::lsp::actions::{self, Place};
    use crate::ui::symbol_search::SymbolSearch;

    let Some(project) = FakeProject::new() else { return };
    project.tree.write("proj/lib/shapes.c", "def area_of_circle\ndef perimeter\n");
    project.tree.write("proj/notes.txt", "def area_in_notes\n");
    let editor = project.open("main.c", "int x;\ndef area\ndef main\n");
    wait_until_ready(&editor);
    let search = |query: &str| {
        let (editor, query) = (editor.clone(), query.to_string());
        run(async move { actions::workspace_symbols(Some(&editor), &query).await })
    };
    let names = |found: &[actions::FoundSymbol]| found.iter().map(|f| f.symbol.name.clone()).collect::<Vec<_>>();

    // An exact match first, then names starting with the query, then the rest.
    let found = search("area").unwrap();
    assert_eq!(names(&found), ["area", "area_of_circle"], "only the project's source files");
    assert_eq!(names(&search("aoc").unwrap()), ["area_of_circle"]);
    // The server lists area, main, area_of_circle; names starting "a" go first.
    assert_eq!(names(&search("a").unwrap()), ["area", "area_of_circle", "main"]);
    project.wait_for("workspace/symbol", |m| m["params"]["query"] == "aoc", "the search");

    // A symbol in an open file comes with its place; one in a closed file
    // is looked up when chosen.
    assert!(found[0].symbol.range.is_some() && found[1].symbol.range.is_none());
    let locate = |found: &actions::FoundSymbol| {
        let found = found.clone();
        run(async move { actions::locate(&found).await }).unwrap()
    };
    assert_eq!(
        locate(&found[0]),
        Place { path: project.file("main.c"), line: 1, column: 4, text: "def area".into() }
    );
    assert!(project.received("workspaceSymbol/resolve").is_empty());
    assert_eq!(
        locate(&found[1]),
        Place { path: project.file("lib/shapes.c"), line: 0, column: 4, text: "def area_of_circle".into() }
    );
    project.wait_for("workspaceSymbol/resolve", |_| true, "the resolve request");

    // From a document no server follows, the running servers still search.
    let tree = TempTree::new(&[]);
    tree.write("notes.txt", "hello\n");
    let plain = EditorView::new(&Settings::default());
    plain.load_file(&tree.path().join("notes.txt")).unwrap();
    manager().attach(&plain);
    let from_plain = run(async move { actions::workspace_symbols(Some(&plain), "perim").await }).unwrap();
    assert_eq!(names(&from_plain), ["perimeter"]);

    // The window: type, move down, choose.
    let parent = gtk4::Window::new();
    let chosen: Rc<RefCell<Vec<Place>>> = Rc::default();
    let log = chosen.clone();
    let window = SymbolSearch::new(&parent, Some(&editor), "", move |place| log.borrow_mut().push(place.clone()));
    window.present();
    // The window works without anyone else holding the search, as the
    // main window does not.
    let window = {
        let weak = Rc::downgrade(&window);
        drop(window);
        weak.upgrade().expect("kept alive by its window")
    };
    assert_eq!(window.status_text(), "Type to search the project");
    window.set_query("area");
    wait(|| window.rows().len() == 2, "no results shown");
    assert_eq!(
        window.rows(),
        ["area \u{2014} function in main.c \u{2014} main.c:2", "area_of_circle \u{2014} struct \u{2014} lib/shapes.c"]
    );
    assert_eq!(window.status_text(), "2 symbols");
    assert_eq!(window.selected(), Some(0));
    window.press(gtk4::gdk::Key::Down);
    window.press(gtk4::gdk::Key::Down);
    assert_eq!(window.selected(), Some(1), "stops at the last");
    window.open(1);
    wait(|| !chosen.borrow().is_empty(), "the symbol was not opened");
    assert_eq!(chosen.borrow()[0].path, project.file("lib/shapes.c"));
    assert!(!window.window().is_visible(), "the window closes");
    let weak = Rc::downgrade(&window);
    drop(window);
    assert!(weak.upgrade().is_none(), "and lets the search go");

    let window = SymbolSearch::new(&parent, Some(&editor), "zzz", |_| {});
    wait(|| window.status_text().starts_with("No symbols"), "no answer for zzz");
    assert_eq!(window.status_text(), "No symbols match \u{201c}zzz\u{201d}");

    // With no server running, it says what to do.
    manager().stop_all();
    let none = search("area").err();
    assert_eq!(none.unwrap(), "No language server is running: open one of the project's source files first");
    window.window().destroy();
    parent.destroy();
}

/// Go to Symbol: the server's outline, nested, starting at the cursor's
/// symbol, narrowed by typing; and indiEdit's own when there is no server.
pub(super) fn check_outline() {
    use crate::ui::outline::Outline;

    let Some(project) = FakeProject::new() else { return };
    let editor = project.open(
        "shapes.c",
        "int x;\ndef circle\n  field radius\n  \u{1f600} field count\ndef square\n  field side\n",
    );
    wait_until_ready(&editor);
    place_cursor(&editor, 3, 1);
    let parent = gtk4::Window::new();
    let opened: Rc<RefCell<Vec<(u32, u32)>>> = Rc::default();
    let log = opened.clone();
    let outline = Outline::new(&parent, &editor, move |line, column| log.borrow_mut().push((line, column)));
    outline.present();
    wait(|| outline.status_text().contains("clangd"), "the outline did not load");
    assert_eq!(
        outline.rows(),
        [
            "circle \u{2014} def \u{2014} line 2",
            "  radius \u{2014} field \u{2014} line 3",
            "  count \u{2014} field \u{2014} line 4",
            "square \u{2014} def \u{2014} line 5",
            "  side \u{2014} field \u{2014} line 6",
        ]
    );
    assert_eq!(outline.status_text(), "5 symbols from clangd");
    assert_eq!(outline.selected(), Some(2), "starts at the symbol the cursor is in");

    // Typing narrows it: names starting so first, each saying where it is.
    outline.set_query("s");
    wait(|| outline.rows().len() == 3, "the outline did not narrow");
    assert_eq!(
        outline.rows(),
        [
            "square \u{2014} def \u{2014} line 5",
            "side \u{2014} field \u{2014} in square \u{2014} line 6",
            "radius \u{2014} field \u{2014} in circle \u{2014} line 3",
        ]
    );
    assert_eq!(outline.status_text(), "3 of 5 symbols from clangd");
    outline.set_query("zz");
    wait(|| outline.rows().is_empty(), "zz matched");
    assert_eq!(outline.status_text(), "No symbols match \u{201c}zz\u{201d} from clangd");

    // Choosing one gives its name's place, its column counted in characters
    // (the server counts the emoji as two).
    outline.set_query("count");
    wait(|| outline.rows().len() == 1, "count not found");
    outline.choose_row(0);
    assert_eq!(*opened.borrow(), [(3, 10)]);
    assert!(!outline.window().is_visible());

    // Without a server, indiEdit's own scanner, saying why.
    let tree = TempTree::new(&[]);
    tree.write("x.py", "def alpha():\n    pass\n\nclass Beta:\n    pass\n");
    let python = EditorView::new(&Settings::default());
    python.load_file(&tree.path().join("x.py")).unwrap();
    manager().attach(&python);
    place_cursor(&python, 4, 0);
    let outline = Outline::new(&parent, &python, |_, _| {});
    outline.present();
    wait(|| outline.status_text().contains("indiEdit"), "the scanner's outline did not load");
    assert_eq!(outline.rows(), ["alpha \u{2014} function \u{2014} line 1", "Beta \u{2014} class \u{2014} line 4"]);
    assert!(
        outline.status_text().starts_with("2 symbols found by indiEdit \u{2014} No language server (install pyright"),
        "{}",
        outline.status_text()
    );
    assert_eq!(outline.selected(), Some(1), "the symbol above the cursor");
    outline.window().destroy();
    parent.destroy();
}

/// The Problems list: every file's problems, following edits, and stepping
/// through them from the cursor.
pub(super) fn check_problems_panel() {
    use crate::ui::problems::ProblemsPanel;

    let Some(project) = FakeProject::new() else { return };
    project.tree.write("proj/b.c", "x bad\n");
    let editor = project.open("a.c", "bad\nmeh\n");
    wait_until_ready(&editor);
    wait(|| editor.lsp_problem_counts() == (1, 1), "a.c's problems were not shown");
    let doc = manager().document(&editor).unwrap();
    doc.client.notify("fake/publish", json!({ "uri": uri(&project.file("b.c")) }));
    round_trip(&doc);
    let ok = pump_until(|| manager().problems().len() == 3, 3000);
    assert!(ok, "{:#?}", manager().problems().iter().map(|p| (p.path.clone(), p.line, p.message.clone())).collect::<Vec<_>>());

    // Edits move the problems in open documents with the text.
    let buffer = editor.text_buffer().unwrap();
    buffer.insert(&mut buffer.start_iter(), "new\n");
    let problems = manager().problems();
    let summary: Vec<(String, u32, u32, bool)> = problems
        .iter()
        .map(|p| (p.path.file_name().unwrap().to_string_lossy().to_string(), p.line, p.column, p.position.is_some()))
        .collect();
    assert_eq!(
        summary,
        [("a.c".into(), 1, 0, false), ("a.c".into(), 2, 0, false), ("b.c".into(), 0, 2, true)],
        "by file and line; b.c's place is the server's, to convert when opened"
    );

    let root = project.file("");
    let panel = ProblemsPanel::new();
    let opened: Rc<RefCell<Vec<(String, u32)>>> = Rc::default();
    let log = opened.clone();
    panel.connect_open(move |p| log.borrow_mut().push((p.path.file_name().unwrap().to_string_lossy().to_string(), p.line)));
    panel.show(problems.clone(), Some(&root));
    assert_eq!(
        panel.rows(Some(&root)),
        [
            "a.c:2:1 error: bad is an error (fake)",
            "a.c:3:1 warning: meh is a warning (fake)",
            "b.c:1:3 error: bad is an error (fake)",
        ]
    );
    assert_eq!(panel.summary_text(), "2 errors, 1 warning in 2 files");

    // From the cursor (on a.c's first problem line), the next is the warning;
    // then b.c; then round to the start. Back goes the other way.
    panel.step(true, Some((project.file("a.c"), 1, 0)));
    panel.step(true, None);
    panel.step(true, None);
    panel.step(false, None);
    assert_eq!(*opened.borrow(), [("a.c".into(), 2), ("b.c".into(), 0), ("a.c".into(), 1), ("b.c".into(), 0)]);
    // Before anything is chosen, back from the cursor is the one before it.
    let fresh = ProblemsPanel::new();
    let log = opened.clone();
    fresh.connect_open(move |p| log.borrow_mut().push((p.path.file_name().unwrap().to_string_lossy().to_string(), p.line)));
    fresh.show(problems.clone(), Some(&root));
    fresh.step(false, Some((project.file("a.c"), 2, 5)));
    assert_eq!(opened.borrow().last().unwrap(), &("a.c".to_string(), 2));

    // A refresh keeps the chosen problem chosen.
    assert_eq!(panel.selected_index(), Some(2));
    panel.show(problems, Some(&root));
    assert_eq!(panel.selected_index(), Some(2));
    panel.show(Vec::new(), None);
    assert_eq!(panel.summary_text(), "No problems found by the language servers");
    assert!(panel.is_empty());
}

/// A server that can run a project's code (here the fake server, installed
/// as rust-analyzer) waits until the user trusts the project's folder; one
/// that only reads code (clangd) doesn't.
pub(super) fn check_folder_trust() {
    let python = std::process::Command::new("python3").arg("--version").output();
    if !python.map(|o| o.status.success()).unwrap_or(false) {
        return;
    }
    let tree = TempTree::new(&[]);
    crate::config::use_config_dir(tree.path().join("config"));
    for name in ["rust-analyzer", "clangd"] {
        tree.write_program(&format!("bin/{name}"), FAKE_SERVER);
    }
    manager().use_servers_in(vec![tree.path().join("bin")]);
    tree.write("downloaded/Cargo.toml", "[package]\nname = \"x\"\n");
    tree.write("downloaded/src/main.rs", "fn main() {}\n");
    tree.write("downloaded/lib.c", "int x;\n");
    let started = || std::fs::read_to_string(tree.path().join("bin/log.jsonl")).unwrap_or_default().contains("\"initialize\"");

    let editor = EditorView::new(&Settings::default());
    editor.load_file(&tree.path().join("downloaded/src/main.rs")).unwrap();
    manager().attach(&editor);
    super::widget_tests::pump(500);
    assert!(!started(), "rust-analyzer started in a folder nobody trusted");
    let banner = editor.banner_text().unwrap_or_default();
    assert!(banner.contains("rust-analyzer isn't started for") && banner.contains("downloaded"), "{banner}");
    assert_eq!(editor.lsp_note().as_deref(), Some("rust-analyzer waits until you trust this folder"));

    // Not Now: not asked again, and still not started.
    let buttons = editor.banner_buttons();
    let label = |b: &gtk4::Button| b.label().map(|l| l.to_string()).unwrap_or_default();
    assert_eq!(buttons.iter().map(label).collect::<Vec<_>>(), ["Trust Folder", "Not Now"]);
    buttons[1].emit_clicked();
    manager().attach(&editor);
    super::widget_tests::pump(300);
    assert_eq!(editor.banner_text(), None, "asked again after Not Now");
    assert!(!started());

    // A server that only reads code starts at once, trusted or not.
    let c = EditorView::new(&Settings::default());
    c.load_file(&tree.path().join("downloaded/lib.c")).unwrap();
    manager().attach(&c);
    assert!(pump_until(started, 5000), "clangd didn't start");
    manager().detach(&c);
    manager().stop_all();
    let _ = std::fs::remove_file(tree.path().join("bin/log.jsonl"));

    // From inside a Flatpak too, but not told of a process it can't see
    // there: it would take indiEdit for closed, and end.
    if let Some(outside) = crate::execution::host::stand_in::Outside::new() {
        manager().attach(&c);
        assert!(pump_until(started, 5000), "clangd didn't start outside the Flatpak");
        let log = std::fs::read_to_string(tree.path().join("bin/log.jsonl")).unwrap();
        let hello: serde_json::Value = serde_json::from_str(log.lines().find(|l| l.contains("\"initialize\"")).unwrap()).unwrap();
        assert_eq!(hello["params"].get("processId"), Some(&serde_json::Value::Null));
        assert!(outside.log().iter().flatten().any(|word| word.ends_with("bin/clangd")), "not started outside");
        manager().detach(&c);
        manager().stop_all();
        super::widget_tests::pump(300);
        let _ = std::fs::remove_file(tree.path().join("bin/log.jsonl"));
    }

    // Trust Folder: it starts, and the folder is remembered.
    manager().detach(&editor);
    let fresh = EditorView::new(&Settings::default());
    fresh.load_file(&tree.path().join("downloaded/src/main.rs")).unwrap();
    super::widget_tests::pump(50);
    // (Asked again in a new session: forget this one's "Not Now".)
    manager().forget_declined_for_test();
    manager().attach(&fresh);
    let buttons = fresh.banner_buttons();
    buttons[0].emit_clicked();
    assert!(pump_until(started, 5000), "trusting the folder didn't start the server");
    assert!(crate::config::trust::is_trusted(&tree.path().join("downloaded")));
    assert_eq!(fresh.banner_text(), None);

    // Forget, in Preferences: the server is shut down and sees no more of
    // the document; it waits for trust again, without asking at once.
    let log = || std::fs::read_to_string(tree.path().join("bin/log.jsonl")).unwrap_or_default();
    let buffer = fresh.text_buffer().unwrap();
    buffer.insert(&mut buffer.end_iter(), "// one\n");
    assert!(pump_until(|| log().contains("didChange"), 5000), "the edit didn't reach the trusted server");
    let section = super::PreferencesDialog::trust_section_for_test();
    let mut forget = None;
    let mut widgets = vec![section.clone().upcast::<gtk4::Widget>()];
    while let Some(widget) = widgets.pop() {
        if let Some(button) = widget.downcast_ref::<gtk4::Button>().filter(|b| b.label().as_deref() == Some("Forget")) {
            forget = Some(button.clone());
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            widgets.push(c);
        }
    }
    forget.expect("a Forget button for the folder").emit_clicked();
    assert!(!crate::config::trust::is_trusted(&tree.path().join("downloaded")));
    assert!(pump_until(|| log().contains("\"exit\""), 5000), "the server wasn't stopped");
    assert_eq!(fresh.lsp_note().as_deref(), Some("rust-analyzer waits until you trust this folder"));
    assert_eq!(fresh.banner_text(), None, "asked again at once");
    let seen = log().len();
    buffer.insert(&mut buffer.end_iter(), "// two\n");
    super::widget_tests::pump(1500);
    assert_eq!(log().len(), seen, "the server still received the document");
    manager().detach(&fresh);
    manager().detach(&editor);
    manager().stop_all();
    manager().use_servers_in(Vec::new());
}
