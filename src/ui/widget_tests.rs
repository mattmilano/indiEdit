//! Widget-level tests for the file tree and the find-in-files results table.
//!
//! These build the real widgets, render them in a window, and check both the
//! underlying models and what actually ends up on screen. GTK may only be used
//! from the thread that initialised it, so all checks live in one test
//! function. Without a display (a headless container or CI) the test skips;
//! run it for real with `xvfb-run cargo test --bin indiedit`.

use super::search::{build_results_view, connect_result_activation, show_results, FileMatch};
use super::sidebar::{FileNode, Sidebar};
use super::test_support::TempTree;
use crate::config::Settings;
use crate::editor::EditorView;
use gtk4::prelude::*;
use gtk4::glib;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Run the main loop for a while so windows get laid out and list items bound.
fn pump(ms: u64) {
    let context = glib::MainContext::default();
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        while context.iteration(false) {}
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Every label's text in a widget subtree, i.e. what the user can read.
fn label_texts(widget: &gtk4::Widget, out: &mut Vec<String>) {
    if let Some(label) = widget.downcast_ref::<gtk4::Label>() {
        out.push(label.text().to_string());
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        label_texts(&c, out);
        child = c.next_sibling();
    }
}

fn rendered_labels(window: &gtk4::Window) -> Vec<String> {
    let mut texts = Vec::new();
    label_texts(window.upcast_ref(), &mut texts);
    texts
}

/// The visible tree as (depth, name) pairs, in display order.
fn rows(model: &gtk4::TreeListModel) -> Vec<(u32, String)> {
    (0..model.n_items())
        .filter_map(|i| model.row(i))
        .map(|row| {
            let node = row.item().and_downcast::<FileNode>().expect("FileNode item");
            (row.depth(), node.name())
        })
        .collect()
}

fn row(depth: u32, name: &str) -> (u32, String) {
    (depth, name.to_string())
}

#[test]
fn widgets() {
    if gtk4::init().is_err() {
        eprintln!("skipping widget tests: no display (run under xvfb-run to exercise them)");
        return;
    }

    check_sidebar();
    check_results_table();
    check_goto_line_on_fresh_editor();
}

fn check_sidebar() {
    let tree = TempTree::new(&[
        "src/main.rs",
        "src/lib.rs",
        "docs/guide.md",
        "README.md",
        ".git/config",
        ".hidden",
    ]);
    let root_name = tree.path().file_name().unwrap().to_string_lossy().to_string();

    let sidebar = Sidebar::new();
    let activated: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
    {
        let activated = activated.clone();
        sidebar.connect_file_activated(move |path| *activated.borrow_mut() = Some(path));
    }
    sidebar.set_root_path(tree.path());

    let model = sidebar.tree_model().expect("tree model");
    let list_view = sidebar.list_view().expect("list view");

    // The root is expanded; directories come first; hidden entries are skipped.
    assert_eq!(
        rows(&model),
        vec![row(0, &root_name), row(1, "docs"), row(1, "src"), row(1, "README.md")]
    );

    // Expanding a folder lists its contents beneath it.
    model.row(2).unwrap().set_expanded(true);
    assert_eq!(
        rows(&model)[2..],
        [row(1, "src"), row(2, "lib.rs"), row(2, "main.rs"), row(1, "README.md")]
    );

    // Activating a file reports its full path.
    list_view.emit_by_name::<()>("activate", &[&4u32]);
    assert_eq!(activated.borrow().clone(), Some(tree.path().join("src/main.rs")));

    // Activating a folder toggles it and does not report a file.
    *activated.borrow_mut() = None;
    list_view.emit_by_name::<()>("activate", &[&2u32]);
    assert!(!model.row(2).unwrap().is_expanded());
    assert_eq!(rows(&model).len(), 4);
    assert!(activated.borrow().is_none());

    // What actually renders.
    let window = gtk4::Window::new();
    window.set_default_size(320, 480);
    window.set_child(Some(&sidebar));
    window.present();
    pump(500);
    let shown = rendered_labels(&window);
    for expected in [root_name.as_str(), "docs", "src", "README.md"] {
        assert!(shown.iter().any(|t| t == expected), "{expected:?} not rendered in {shown:?}");
    }
    assert!(!shown.iter().any(|t| t == ".hidden" || t == ".git"), "hidden entry rendered: {shown:?}");

    // Refresh picks up new files.
    tree.write("NEW.txt", "");
    sidebar.refresh();
    assert!(rows(&model).iter().any(|(_, name)| name == "NEW.txt"));
    window.close();
}

fn check_results_table() {
    let (view, store) = build_results_view();

    let columns = view.columns();
    let titles: Vec<String> = (0..columns.n_items())
        .filter_map(|i| columns.item(i).and_downcast::<gtk4::ColumnViewColumn>())
        .map(|c| c.title().map(|t| t.to_string()).unwrap_or_default())
        .collect();
    assert_eq!(titles, vec!["File", "Line", "Content"]);

    show_results(
        &store,
        &[
            FileMatch { path: "/p/a.txt".into(), file: "a.txt".into(), line: 3, text: "needle here".into() },
            FileMatch { path: "/p/src/b.rs".into(), file: "src/b.rs".into(), line: 12, text: "let needle = 1;".into() },
        ],
    );
    assert_eq!(store.n_items(), 2);

    // Activating a result (double-click or Enter) reports its file and line.
    let opened: Rc<RefCell<Option<(PathBuf, u32)>>> = Rc::new(RefCell::new(None));
    {
        let opened = opened.clone();
        connect_result_activation(&view, move |path, line| *opened.borrow_mut() = Some((path, line)));
    }
    view.emit_by_name::<()>("activate", &[&1u32]);
    assert_eq!(opened.borrow().clone(), Some((PathBuf::from("/p/src/b.rs"), 12)));

    let window = gtk4::Window::new();
    window.set_default_size(600, 300);
    window.set_child(Some(&view));
    window.present();
    pump(500);
    let shown = rendered_labels(&window);
    for expected in ["File", "Line", "Content", "a.txt", "3", "needle here", "src/b.rs", "12", "let needle = 1;"] {
        assert!(shown.iter().any(|t| t == expected), "{expected:?} not rendered in {shown:?}");
    }

    // A new search replaces the previous results rather than appending.
    show_results(&store, &[FileMatch { path: "/p/only.rs".into(), file: "only.rs".into(), line: 1, text: "x".into() }]);
    assert_eq!(store.n_items(), 1);
    show_results(&store, &[]);
    assert_eq!(store.n_items(), 0);
    window.close();
}

/// Jumping to a line in a file that was only just opened must still scroll it
/// into view. This is the state a search result's file is in: the tab is created
/// and the jump happens before GTK has laid the view out.
fn check_goto_line_on_fresh_editor() {
    let tree = TempTree::new(&[]);
    let text: String = (1..=300).map(|i| format!("line {i}\n")).collect();
    tree.write("long.txt", &text);

    let editor = EditorView::new(&Settings::default());
    editor.load_file(&tree.path().join("long.txt")).expect("load file");

    let window = gtk4::Window::new();
    window.set_default_size(500, 300);
    window.set_child(Some(&editor));
    window.present();
    editor.goto_line(250); // immediately, with no layout pass in between
    pump(600);

    assert_eq!(editor.cursor_position().0, 250, "cursor not moved to line 250");

    let view = editor.source_view().expect("source view");
    let line = view.buffer().iter_at_line(249).expect("line 250 exists");
    let (y, height) = view.line_yrange(&line);
    let visible = view.visible_rect();
    assert!(
        y >= visible.y() && y + height <= visible.y() + visible.height(),
        "line 250 at y={y} is not on screen (visible y={}..{})",
        visible.y(),
        visible.y() + visible.height()
    );
    window.close();
}
