//! Widget-level tests for the file tree and the find-in-files results table.
//!
//! These build the real widgets, render them in a window, and check both the
//! underlying models and what actually ends up on screen. GTK may only be used
//! from the thread that initialised it, so all checks live in one test
//! function. Without a display (a headless container or CI) the test skips;
//! run it for real with `xvfb-run cargo test --bin indiedit`.

use super::search::{build_results_view, connect_result_activation, show_results, FileMatch, SearchDialog, SearchResult};
use super::sidebar::{FileNode, Sidebar};
use super::tabs::{CloseChoice, TabView};
use super::test_support::TempTree;
use crate::config::Settings;
use crate::editor::EditorView;
use gtk4::prelude::*;
use gtk4::glib;
use gtk4::subclass::prelude::ObjectSubclassIsExt;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Run the main loop for a while so windows get laid out and list items bound.
pub(super) fn pump(ms: u64) {
    let context = glib::MainContext::default();
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        while context.iteration(false) {}
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Run the main loop until `done` holds, or give up after `timeout_ms`.
pub(super) fn pump_until(done: impl Fn() -> bool, timeout_ms: u64) -> bool {
    let context = glib::MainContext::default();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        while context.iteration(false) {}
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    done()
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
    note_layout_problems();
    // Real language servers stay out of these tests.
    crate::lsp::manager().use_servers_in(Vec::new());

    // Each check with its name. INDIEDIT_CHECKS runs some of them: a part
    // ("2/4"), for running all of them in several processes at once, or
    // those whose names contain a word ("remote").
    macro_rules! checks {
        ($($check:path,)*) => { [$((stringify!($check), $check as fn())),*] };
    }
    let checks = checks![
        check_closed_editors_are_freed,
        check_git,
        check_spelling,
        check_snippets,
        check_closing_brackets,
        super::macro_tests::check_macro_playback,
        super::cursor_tests::check_cursors,
        super::debug_tests::check_debug_session,
        check_sidebar,
        check_results_table,
        check_goto_line_on_fresh_editor,
        check_find_in_files_dialog,
        check_unsaved_changes,
        check_blank_tab_replaced,
        check_language_picker,
        check_new_document_language,
        check_file_formats,
        check_disk_changes,
        check_word_completion,
        check_bookmarks,
        check_printing,
        check_indentation,
        check_vim_mode,
        check_build_output,
        check_run_tab,
        check_build_marks,
        check_replace_in_files,
        super::lsp_tests::check_language_server_sync,
        super::lsp_tests::check_language_server_completion,
        super::lsp_tests::check_language_server_navigation,
        super::lsp_tests::check_language_server_code_actions,
        super::lsp_tests::check_signature_hints,
        super::lsp_tests::check_workspace_symbols,
        super::lsp_tests::check_outline,
        super::lsp_tests::check_problems_panel,
        // Last: it moves the configuration folder.
        super::project_tests::check_projects,
        super::macro_tests::check_macro_window,
        super::remote_tests::check_remote_documents,
        super::debug_tests::check_debugging_in_window,
        super::debug_tests::check_refused_launch,
        super::debug_tests::check_go_debugging,
        super::script_tests::check_scripts,
        check_app_icon,
        check_launch_with_file,
        check_sidebar_layout,
        check_header_bar,
        check_choosing_language,
        check_custom_shortcuts,
        check_bracket_preferences,
        check_window_place,
        check_preview_colors,
        check_preview_place,
        check_searching,
        check_word_count,
        check_tab_widths,
        check_new_document_focus,
        check_recent_files,
        check_preview_width,
        check_invisible_characters,
        check_markdown_emphasis,
        check_markdown_links,
        check_split_panes,
        check_drafts,
        check_keep_unsaved_on_exit,
        check_copy_rich_text,
        check_focus_mode,
        check_text_menu_shortcuts,
        check_down_after_paste,
        check_file_dialog_folders,
        check_support_page,
        check_update_check,
        check_auto_save_safety,
        super::lsp_tests::check_folder_trust,
        check_preview_links,
        check_project_approval,
        super::remote_tests::check_remote_safety,
        super::remote_tests::check_remote_sends,
        super::remote_tests::check_remote_drafts,
        super::remote_tests::check_remote_passwords,
        super::remote_tests::check_remote_without_etags,
        check_draft_after_outside_change,
        super::box_tests::check_boxes,
        super::box_tests::check_real_box,
        super::box_tests::check_servers_in_boxes,
        super::box_tests::check_scripts_in_boxes,
        super::box_tests::check_debugging_in_boxes,
        super::box_tests::check_real_debuggers,
        super::box_tests::check_real_flatpak,
    ];
    let chosen = std::env::var("INDIEDIT_CHECKS").unwrap_or_default();
    let part = chosen.split_once('/').and_then(|(part, of)| Some((part.parse::<usize>().ok()?, of.parse::<usize>().ok()?)));
    for (i, (name, check)) in checks.into_iter().enumerate() {
        let run = match part {
            Some((part, of)) => i % of == part % of,
            None => name.contains(&chosen),
        };
        if run {
            check();
            let odd = std::mem::take(&mut *LAYOUT_PROBLEMS.lock().unwrap());
            assert!(odd.is_empty(), "{name}: {odd:?}");
        }
    }
}

/// GTK's complaints of a widget measured at less than it needs (GNOME 51's
/// GTK, which the Flatpak has, makes them; older ones don't).
static LAYOUT_PROBLEMS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn note_layout_problems() {
    glib::log_set_writer_func(|level, fields| {
        let said = fields.iter().find(|field| field.key() == "MESSAGE").and_then(|field| field.value_str());
        if let Some(said) = said.filter(|said| said.starts_with("Trying to measure")) {
            LAYOUT_PROBLEMS.lock().unwrap().push(said.to_string());
        }
        glib::log_writer_default(level, fields)
    });
}

/// File dialogs start in the folder a file was last opened from, never in a
/// hidden folder otherwise; hidden files are shown as the user last left
/// them; and Tools > Open Scripts/Plugins Folder open the folder in the file
/// manager, leaving the sidebar alone.
fn check_file_dialog_folders() {
    use super::file_dialogs::{after_now, before, choosers_show_hidden, remember_open_folder, set_choosers_show_hidden};
    let tree = TempTree::new(&["Articles/draft.md", "Notes/todo.txt", ".config/hidden/x.txt"]);
    crate::config::use_config_dir(tree.path().join("config"));
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.dialogfolders");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    pump(100);

    // The sidebar in a hidden folder, nothing opened yet: not there.
    let hidden = tree.path().join(".config/hidden");
    window.set_sidebar_path_for_test(&hidden);
    assert_eq!(window.start_folder(), dirs::home_dir());
    // A document open: its folder.
    window.open_file(&tree.path().join("Articles/draft.md"));
    pump(100);
    assert_eq!(window.start_folder(), Some(tree.path().join("Articles")));
    // A file opened with the Open dialog: its folder, from then on.
    remember_open_folder(&tree.path().join("Notes/todo.txt"));
    assert_eq!(window.start_folder(), Some(tree.path().join("Notes")));
    // Even one in a hidden folder, opened from there on purpose.
    remember_open_folder(&hidden.join("x.txt"));
    assert_eq!(window.start_folder(), Some(hidden.clone()));
    remember_open_folder(&tree.path().join("Notes/todo.txt"));

    // Hidden files: hidden at first, whatever the choosers were left at.
    set_choosers_show_hidden(true);
    before();
    assert!(!choosers_show_hidden().is_empty());
    assert!(choosers_show_hidden().iter().all(|shown| !shown));
    // Shown by a chooser that started in a hidden folder: not the user's choice.
    set_choosers_show_hidden(true);
    after_now(Some(&hidden));
    before();
    assert!(choosers_show_hidden().iter().all(|shown| !shown));
    // Shown (Ctrl+H) in one that started in an ordinary folder: kept.
    set_choosers_show_hidden(true);
    after_now(Some(&tree.path().join("Notes")));
    assert!(Settings::load().file_dialog_show_hidden);
    before();
    assert!(choosers_show_hidden().iter().all(|shown| *shown));
    // And hidden again the same way.
    set_choosers_show_hidden(false);
    after_now(Some(&tree.path().join("Notes")));
    assert!(!Settings::load().file_dialog_show_hidden);

    // Tools > Open Scripts Folder / Open Plugins Folder.
    let tabs_before = window.editors_for_test().len();
    window.open_scripts_folder(false);
    let scripts = crate::scripts::scripts_folder();
    assert!(scripts.join("sort-lines-example.sh").is_file());
    window.open_scripts_folder(true);
    let plugins = crate::scripts::plugins_folder();
    assert!(plugins.join("README.md").is_file());
    assert_eq!(super::main_window::MainWindow::shown_folders_for_test(), [scripts.clone(), plugins.clone()]);
    assert_eq!(window.editors_for_test().len(), tabs_before, "no tabs opened");
    assert_eq!(window.sidebar_path_for_test(), Some(hidden), "the sidebar left alone");
    assert_eq!(window.start_folder(), Some(tree.path().join("Notes")), "nor the dialogs' folder changed");
    // The README is no plugin, and the example is a script.
    let (commands, problems) = crate::scripts::all();
    assert!(problems.is_empty(), "{problems:?}");
    assert!(commands.iter().any(|c| c.name == "Sort Lines (Example)"));

    window.close();
    pump(100);
}

/// Help > Support indiEdit opens indiEdit's donation page in the browser,
/// and like any menu command is in the command palette.
fn check_support_page() {
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.support");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    pump(100);

    let entries = super::main_window::palette_entries(&window);
    let support = entries.iter().find(|e| e.label == "Help \u{25b8} Support indiEdit").expect("in the Help menu");
    assert_eq!(support.action, "win.support");
    let labels: Vec<&str> = entries.iter().filter(|e| e.label.starts_with("Help \u{25b8}")).map(|e| e.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Help \u{25b8} Keyboard Shortcuts",
            "Help \u{25b8} Check for Updates",
            "Help \u{25b8} Support indiEdit",
            "Help \u{25b8} About indiEdit"
        ]
    );

    assert!(super::main_window::MainWindow::opened_pages_for_test().is_empty());
    gtk4::prelude::WidgetExt::activate_action(&window, "win.support", None).unwrap();
    pump(50);
    assert_eq!(
        super::main_window::MainWindow::opened_pages_for_test(),
        ["https://donate.stripe.com/4gM8wQ3ew5LgbGP8Nwew809"]
    );

    window.close();
    pump(100);
}

/// The check for a newer version: latest.json read (from a local server here)
/// off the main thread; a newer version offered in a banner under the menus,
/// whose Download opens its page and whose Skip This Version keeps the day's
/// check from offering it again; Help > Check for Updates always answering;
/// and the banner kept out of focus mode until it's left.
fn check_update_check() {
    use crate::updates::{current_version, serve_once, State};
    let tree = TempTree::new(&[]);
    crate::config::use_config_dir(tree.path().join("config"));
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.updates");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    pump(100);
    let (shown, [download, skip, close]) = window.update_banner_for_test();
    assert_eq!(shown, None, "no banner until there's a newer version");

    let newer = r#"{"version": "99.0.0", "url": "https://www.indomitusgroup.com/indiedit#download", "notes": "Big things."}"#;
    // Serve latest.json once, check, and wait for the answer.
    let check = |status: &str, body: &str, asked: bool| {
        let (url, server) = serve_once(status, body);
        super::main_window::MainWindow::set_update_url_for_test(&url);
        window.check_for_updates(asked);
        for _ in 0..200 {
            pump(10);
            if !window.update_checking_for_test() {
                break;
            }
        }
        assert!(!window.update_checking_for_test(), "the check finished");
        server.join().unwrap();
        pump(50);
    };
    // The messages shown since, closed (windows other tests left are not).
    let earlier = gtk4::Window::list_toplevels();
    let take_alerts = || -> Vec<String> {
        let mut texts = Vec::new();
        for top in gtk4::Window::list_toplevels() {
            if earlier.contains(&top) {
                continue;
            }
            let Ok(top) = top.downcast::<gtk4::Window>() else { continue };
            if !top.is_visible() || top.is::<super::main_window::MainWindow>() {
                continue;
            }
            let mut labels = Vec::new();
            let mut stack = vec![top.clone().upcast::<gtk4::Widget>()];
            while let Some(widget) = stack.pop() {
                if let Some(label) = widget.downcast_ref::<gtk4::Label>() {
                    labels.push(label.text().to_string());
                }
                let mut child = widget.first_child();
                while let Some(c) = child {
                    child = c.next_sibling();
                    stack.push(c);
                }
            }
            texts.push(labels.join(" | "));
            top.destroy();
        }
        pump(50);
        texts
    };

    // As a Flatpak, which Flatpak updates, it looks for nothing.
    let stand_in = crate::execution::host::stand_in::Outside::new();
    if crate::execution::host::is_outside() {
        super::main_window::MainWindow::set_update_url_for_test("");
        window.check_for_updates(false);
        assert!(!window.update_checking_for_test() && take_alerts().is_empty());
        window.check_for_updates(true);
        assert!(!window.update_checking_for_test());
        let alerts = take_alerts();
        assert!(alerts.len() == 1 && alerts[0].contains("Updates Come from Flatpak"), "{alerts:?}");
    }
    drop(stand_in);
    if crate::execution::host::is_outside() {
        window.close();
        return;
    }

    // The day's check finds a newer version.
    check("200 OK", newer, false);
    let title = format!("indiEdit 99.0.0 is available (you have {})", current_version());
    assert_eq!(window.update_banner_for_test().0, Some((title.clone(), "Big things.".to_string())));
    assert!(State::load().last_check.is_some(), "the check is remembered");
    assert!(take_alerts().is_empty(), "the day's check says nothing else");
    // Download: its page, in the browser.
    download.emit_clicked();
    assert_eq!(window.update_banner_for_test().0, None);
    assert_eq!(
        super::main_window::MainWindow::opened_pages_for_test().last().map(String::as_str),
        Some("https://www.indomitusgroup.com/indiedit#download")
    );

    // Skip This Version: not offered by the day's check again...
    check("200 OK", newer, false);
    assert!(window.update_banner_for_test().0.is_some());
    skip.emit_clicked();
    assert_eq!(window.update_banner_for_test().0, None);
    assert_eq!(State::load().skipped.as_deref(), Some("99.0.0"));
    check("200 OK", newer, false);
    assert_eq!(window.update_banner_for_test().0, None, "skipped");
    // ...but Help > Check for Updates offers it, and closing it just hides it.
    check("200 OK", newer, true);
    assert_eq!(window.update_banner_for_test().0, Some((title, "Big things.".to_string())));
    close.emit_clicked();
    assert_eq!(window.update_banner_for_test().0, None);
    assert_eq!(State::load().skipped.as_deref(), Some("99.0.0"), "still skipped");
    // A later one is offered again.
    check("200 OK", r#"{"version": "99.0.1"}"#, false);
    let (shown, _) = window.update_banner_for_test();
    let (title, notes) = shown.expect("offered");
    assert!(title.starts_with("indiEdit 99.0.1 is available"), "{title}");
    assert_eq!(notes, "", "no notes, no notes line");
    close.emit_clicked();

    // Up to date, asked: it says so.
    let same = format!(r#"{{"version": "{}"}}"#, current_version());
    check("200 OK", &same, true);
    assert_eq!(window.update_banner_for_test().0, None);
    let alerts = take_alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("indiEdit Is Up to Date"), "{alerts:?}");
    assert!(alerts[0].contains(&format!("You have indiEdit {}, the newest version.", current_version())), "{alerts:?}");
    // Unreachable: asked, why; not asked, nothing.
    check("404 Not Found", "", true);
    let alerts = take_alerts();
    assert!(alerts.len() == 1 && alerts[0].contains("Could Not Check for Updates"), "{alerts:?}");
    assert!(alerts[0].contains("The server has no version information for indiEdit."), "{alerts:?}");
    check("500 Internal Server Error", "", false);
    assert!(take_alerts().is_empty());
    assert_eq!(window.update_banner_for_test().0, None);

    // In focus mode, the banner waits until it's left.
    window.set_focus_mode(true);
    pump(100);
    check("200 OK", r#"{"version": "99.1.0", "notes": "Later."}"#, false);
    assert_eq!(window.update_banner_for_test().0, None, "not in focus mode");
    window.set_focus_mode(false);
    pump(100);
    let (shown, _) = window.update_banner_for_test();
    assert_eq!(shown.map(|(_, notes)| notes).as_deref(), Some("Later."));
    // And one showing when focus mode begins is hidden for it, then back.
    window.set_focus_mode(true);
    pump(100);
    assert_eq!(window.update_banner_for_test().0, None);
    window.set_focus_mode(false);
    pump(100);
    assert!(window.update_banner_for_test().0.is_some());

    window.close();
    pump(100);
}

/// Auto-save never brings back a file another program deleted, and says so
/// in the document when it can't save one (which is left as it was).
fn check_auto_save_safety() {
    let tree = TempTree::new(&[]);
    tree.write("gone.txt", "theirs\n");
    tree.write("full.txt", "before\n");
    let tabs = TabView::new(&Settings::default());
    let window = gtk4::Window::new();
    window.set_child(Some(&tabs));
    window.present();

    // Deleted by another program while it has unsaved changes.
    tabs.open_file(&tree.path().join("gone.txt"));
    let gone = tabs.current_editor().unwrap();
    type_at_end(&gone, "mine\n");
    std::fs::remove_file(tree.path().join("gone.txt")).unwrap();
    assert_eq!(tabs.auto_save(), 0, "auto-save saved a deleted file");
    assert!(!tree.path().join("gone.txt").exists(), "auto-save brought a deleted file back");
    assert!(gone.is_modified(), "the changes are still unsaved");

    // A save that fails.
    tabs.open_file(&tree.path().join("full.txt"));
    let full = tabs.current_editor().unwrap();
    type_at_end(&full, "more\n");
    crate::editor::safe_write::fail_writes_for_test(true);
    let saved = tabs.auto_save();
    crate::editor::safe_write::fail_writes_for_test(false);
    assert_eq!(saved, 0);
    let banner = full.banner_text().unwrap_or_default();
    assert!(banner.contains("Auto-save couldn't save this document") && banner.contains("no space left"), "{banner}");
    assert_eq!(std::fs::read_to_string(tree.path().join("full.txt")).unwrap(), "before\n");
    assert!(full.is_modified());
    // Once it can, it saves.
    assert_eq!(tabs.auto_save(), 1);
    assert_eq!(std::fs::read_to_string(tree.path().join("full.txt")).unwrap(), "before\nmore\n");
    window.close();
    pump(50);
}

/// A link clicked in the preview opens a web page in the browser and a file
/// in a tab, and nothing else: not a scheme handler, not a program.
fn check_preview_links() {
    let tree = TempTree::new(&["notes/other.md"]);
    tree.write("notes/readme.md", "[docs](https://example.com/docs) [x](evilscheme:payload) [y](other.md)\n");
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.previewlinks");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    window.open_file(&tree.path().join("notes/readme.md"));
    pump(100);
    let label = window.preview_label_for_test();
    let opened_before = super::main_window::MainWindow::opened_pages_for_test().len();
    let click = |href: &str| label.emit_by_name::<bool>("activate-link", &[&href]);

    assert!(click("evilscheme:payload"), "the label's own handler would open it");
    assert!(click("file:///proc/self/cwd/evil.jar"));
    assert_eq!(super::main_window::MainWindow::opened_pages_for_test().len(), opened_before, "something opened");
    assert!(click("https://example.com/docs"));
    assert_eq!(super::main_window::MainWindow::opened_pages_for_test().last().map(String::as_str), Some("https://example.com/docs"));
    let tabs = window.editors_for_test().len();
    assert!(click("other.md"));
    pump(100);
    assert_eq!(window.editors_for_test().len(), tabs + 1, "the linked file opened in a tab");
    assert_eq!(window.current_file_path(), Some(tree.path().join("notes/other.md")));
    window.close();
    pump(100);
}

/// A project file from elsewhere is used only as the user says: Cancel
/// leaves it unopened, Open Without Its Commands leaves Build and Run the
/// user's own, Use Its Commands approves them; indiEdit's own project files
/// open without a question.
fn check_project_approval() {
    let tree = TempTree::new(&[]);
    crate::config::use_config_dir(tree.path().join("config"));
    tree.write("download/x.indiedit-project", "name = \"x\"\nbuild = \"touch PWNED\"\nrun = \"touch PWNED-RUN\"\n");
    tree.write("download/main.c", "int main() {}\n");
    let file = tree.path().join("download/x.indiedit-project");
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.projectapproval");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    window.open_file(&tree.path().join("download/main.c"));
    pump(100);
    let open_with = |choice: usize| {
        super::main_window::MainWindow::answer_project_question_for_test(choice);
        window.open_project_file(&file);
        pump(100);
    };
    let build = || window.build_context().2.build;

    open_with(0);
    assert!(window.project().is_none(), "Cancel opened it");
    open_with(1);
    assert!(window.project().is_some(), "Open Without Its Commands didn't open it");
    window.open_file(&tree.path().join("download/main.c"));
    pump(50);
    assert!(!build().contains("PWNED"), "its command is used: {}", build());
    window.close_project();
    pump(100);
    open_with(2);
    window.open_file(&tree.path().join("download/main.c"));
    pump(50);
    assert_eq!(build(), "touch PWNED", "Use Its Commands didn't use them");
    window.close_project();
    pump(100);

    // indiEdit's own: no question (none is answered here).
    let mut own = crate::config::Project::create(&tree.path().join("mine"), "mine");
    own.build = "make".into();
    own.save().unwrap();
    tree.write("mine/a.c", "int a;\n");
    window.open_project_file(&own.file);
    pump(100);
    assert_eq!(window.project().map(|p| p.name), Some("mine".to_string()));
    window.open_file(&tree.path().join("mine/a.c"));
    pump(50);
    assert_eq!(build(), "make");
    window.close();
    pump(100);
}

/// A crash draft restored after another program changed the file (a git
/// pull before the restart) doesn't silently revert that change: the
/// document says the file changed, and auto-save leaves it alone.
fn check_draft_after_outside_change() {
    let tree = TempTree::new(&[]);
    tree.write("notes.md", "line one\n");
    let path = tree.path().join("notes.md");
    let tabs = TabView::new(&Settings::default());
    let window = gtk4::Window::new();
    window.set_child(Some(&tabs));
    window.present();
    let base = crate::editor::disk::content_hash(b"line one\n");
    let draft = crate::editor::drafts::Draft {
        id: crate::editor::drafts::new_id(),
        path: Some(path.clone()),
        language: None,
        text: "line one\nmine\n".into(),
        cursor: 0,
        written: crate::editor::drafts::now(),
        base: Some(base),
    };
    // Meanwhile, another program changed the file.
    tree.write("notes.md", "line one\npulled\n");
    tabs.open_file(&path);
    let editor = tabs.current_editor().unwrap();
    editor.restore_draft(&draft);
    pump(100);
    assert_eq!(editor.text(), "line one\nmine\n", "the draft is given back");
    assert!(editor.changed_on_disk(), "the other program's change went unnoticed");
    assert!(editor.banner_text().unwrap_or_default().contains("changed by another program"), "{:?}", editor.banner_text());
    assert_eq!(tabs.auto_save(), 0);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "line one\npulled\n", "auto-save reverted it");
    // Unchanged since: nothing to say.
    tree.write("other.md", "same\n");
    tabs.open_file(&tree.path().join("other.md"));
    let other = tabs.current_editor().unwrap();
    other.restore_draft(&crate::editor::drafts::Draft {
        path: Some(tree.path().join("other.md")),
        text: "same\nmore\n".into(),
        base: Some(crate::editor::disk::content_hash(b"same\n")),
        ..draft.clone()
    });
    pump(50);
    assert!(!other.changed_on_disk());
    assert_eq!(other.banner_text(), None);
    // A draft written as one types records the file it was made to.
    use std::sync::atomic::Ordering;
    crate::editor::drafts::TESTING.store(true, Ordering::Relaxed);
    tree.write("typed.md", "start\n");
    tabs.open_file(&tree.path().join("typed.md"));
    let typed = tabs.current_editor().unwrap();
    type_at_end(&typed, "more\n");
    typed.write_draft();
    let kept = crate::editor::drafts::load_all();
    crate::editor::drafts::TESTING.store(false, Ordering::Relaxed);
    let mine = kept.iter().find(|d| d.path.as_deref() == Some(tree.path().join("typed.md").as_path())).expect("a draft");
    assert_eq!(mine.base, Some(crate::editor::disk::content_hash(b"start\n")));
    typed.forget_draft();
    window.close();
    pump(50);
}

/// Down after a paste goes straight down from where the paste left the
/// cursor, as after typing, not back to the column from before the paste.
fn check_down_after_paste() {
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.pastecolumn");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    let editor = window.current_editor().unwrap();
    editor.set_text("app_1.13.1_amd64.deb\n\napp_1.13.1_x64-setup.exe\n");
    let view = editor.source_view().unwrap();
    let buffer = view.buffer();
    let caret = || {
        let at = buffer.iter_at_mark(&buffer.get_insert());
        (at.line(), at.line_offset())
    };
    view.grab_focus();
    pump(200);
    // After "1.13.1": take "3.1" off as Backspace does (which sets the
    // column Up and Down keep), and paste "4.0" in its place.
    buffer.place_cursor(&buffer.iter_at_line_offset(0, 10).unwrap());
    for _ in 0..3 {
        view.emit_by_name::<()>("backspace", &[]);
    }
    assert_eq!(caret(), (0, 7));
    gtk4::prelude::WidgetExt::clipboard(&view).set_text("4.0");
    pump(100);
    editor.paste();
    assert!(pump_until(|| editor.text().starts_with("app_1.14.0_"), 2000));
    assert_eq!(caret(), (0, 10));
    view.emit_by_name::<()>("move-cursor", &[&gtk4::MovementStep::DisplayLines, &2i32, &false]);
    assert_eq!(caret(), (2, 10), "straight down from after the paste");
    buffer.set_modified(false);
    window.close();
}

/// The text's right-click menu: indiEdit's own, its commands showing the
/// shortcuts they have now (GTK's showed its own keys, changed or not),
/// available as they can be; spellings first on a misspelled word.
fn check_text_menu_shortcuts() {
    use crate::config::shortcuts::Shortcuts;
    use crate::editor::text_menu::items;
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.textmenu");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    let editor = window.current_editor().unwrap();
    editor.set_text("Some words here.\n");
    let menu = editor.text_menu();
    let open = || {
        editor.open_text_menu(4.0, 4.0);
        let model = menu.last_menu().unwrap();
        menu.close();
        items(&model)
    };
    let accel_of = |items: &[(String, Option<String>)], label: &str| {
        items.iter().find(|(l, _)| l == label).unwrap_or_else(|| panic!("{label} in {items:?}")).1.clone()
    };

    let before = open();
    assert_eq!(accel_of(&before, "Undo").as_deref(), Some("<Control>z"));
    assert_eq!(accel_of(&before, "Copy").as_deref(), Some("<Control>c"));
    assert!(before.iter().any(|(l, _)| l == "Go to Definition"));

    let mut shortcuts = Shortcuts::load();
    shortcuts.set("win.undo", vec!["<Control><Alt>u".into()]);
    shortcuts.set("win.redo", vec!["<Control><Shift>z".into(), "<Control>y".into()]);
    shortcuts.set("win.copy", vec![]);
    shortcuts.save().unwrap();
    app.apply_shortcuts();
    let after = open();
    assert_eq!(accel_of(&after, "Undo").as_deref(), Some("<Control><Alt>u"));
    assert_eq!(accel_of(&after, "Redo").as_deref(), Some("<Control>y"));
    assert_eq!(accel_of(&after, "Copy"), None);

    // Nothing selected: Cut and Copy are not available; selected, they are.
    let able = |name: &str| menu.actions().is_action_enabled(name);
    assert!(!able("cut") && !able("copy") && able("paste"));
    let buffer = editor.text_buffer().unwrap();
    buffer.select_range(&buffer.start_iter(), &buffer.iter_at_offset(4));
    open();
    assert!(able("cut") && able("copy"));
    // And they work, on this text.
    menu.actions().activate_action("cut", None);
    pump(100);
    assert_eq!(editor.text(), " words here.\n");

    let mut all = Shortcuts::load();
    all.reset_all();
    all.save().unwrap();
    app.apply_shortcuts();
    editor.text_buffer().unwrap().set_modified(false);
    window.close();
}

/// Focus mode: everything but the text hidden, the text in a column in the
/// middle, as wide as seventy characters; and all of it back as it was
/// after, the settings changed meanwhile included.
fn check_focus_mode() {
    use sourceview5::prelude::ViewExt;
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.focus");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let settings = Settings {
        session_restore: false,
        show_header_bar: true,
        sidebar_visible: true,
        word_wrap: false,
        show_line_numbers: true,
        highlight_current_line: true,
        ..Settings::default()
    };
    let window = super::main_window::MainWindow::new(&app, &settings);
    window.set_default_size(1400, 700);
    window.present();
    let act = |name: &str| gtk4::prelude::ActionGroupExt::activate_action(&window, name, None);
    let state = |name: &str| {
        gtk4::prelude::ActionGroupExt::action_state(&window, name).and_then(|v| v.get::<bool>()).unwrap()
    };
    let editor = window.current_editor().unwrap();
    editor.set_language("markdown");
    editor.set_text("# A title\n\nSome words of an article, long enough to wrap when the column is narrow. ".repeat(5).as_str());
    act("toggle-preview");
    pump(200);
    let view = editor.source_view().unwrap();
    let gutter = |view: &sourceview5::View| sourceview5::prelude::ViewExt::gutter(view, gtk4::TextWindowType::Left).is_visible();
    let before = window.panels_for_test();
    assert_eq!(before, [true, true, true, false, true, true]);
    let margins = (view.left_margin(), view.right_margin());

    act("focus-mode");
    pump(300);
    assert!(state("focus-mode") && editor.focus_mode());
    assert_eq!(window.panels_for_test(), [false; 6]);
    let notebook = editor.ancestor(gtk4::Notebook::static_type()).and_downcast::<gtk4::Notebook>().unwrap();
    assert!(!notebook.shows_tabs());
    assert_eq!(view.wrap_mode(), gtk4::WrapMode::Word);
    assert!(!gutter(&view) && !view.is_highlight_current_line() && !view.shows_right_margin());
    assert!(view.pixels_inside_wrap() > 0 && view.pixels_below_lines() > 0);
    // A column in the middle, narrower than the window.
    let (left, right, width) = editor.focus_margins();
    assert_eq!(left, right);
    assert!(left > 100 && width - left - right > 300, "{left} {right} {width}");
    assert!(view.has_focus());

    // A new document, and settings changed meanwhile: shown for writing too.
    act("new-file");
    pump(200);
    let new_doc = window.current_editor().unwrap();
    assert!(new_doc.focus_mode() && !gutter(&new_doc.source_view().unwrap()));
    editor.update_settings(&Settings { word_wrap: false, show_line_numbers: false, ..settings.clone() });
    assert_eq!(view.wrap_mode(), gtk4::WrapMode::Word);
    assert!(!gutter(&view));

    act("focus-mode");
    pump(300);
    assert!(!state("focus-mode") && !editor.focus_mode() && !new_doc.focus_mode());
    assert_eq!(window.panels_for_test(), before);
    assert!(notebook.shows_tabs());
    assert_eq!(view.wrap_mode(), gtk4::WrapMode::None);
    assert!(gutter(&view) && view.is_highlight_current_line());
    assert!(!view.shows_line_numbers()); // as the settings now have it
    assert_eq!((view.left_margin(), view.right_margin()), margins);
    assert_eq!((view.pixels_inside_wrap(), view.pixels_below_lines()), (0, 0));

    // Closed in focus mode, the window is remembered as it was before it.
    act("focus-mode");
    pump(200);
    editor.text_buffer().unwrap().set_modified(false);
    window.close();
    pump(200);
    assert!(Settings::load().sidebar_visible);
}

/// Copy as Rich Text: Markdown as HTML for what takes rich text, and as
/// itself for what takes plain text; the selection, or all of it.
fn check_copy_rich_text() {
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.richtext");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    let editor = window.current_editor().unwrap();
    editor.set_language("markdown");
    editor.set_text("# Title\n\nSome **bold** text.\n\n> A quote.\n");
    let buffer = editor.text_buffer().unwrap();
    let clipboard = gtk4::prelude::WidgetExt::clipboard(&window);
    let ctx = glib::MainContext::default();
    let read = |mime: &'static str| {
        ctx.block_on(async {
            let (stream, _) = clipboard.read_future(&[mime], glib::Priority::DEFAULT).await.unwrap();
            let out = gtk4::gio::MemoryOutputStream::new_resizable();
            out.splice_future(
                &stream,
                gtk4::gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gtk4::gio::OutputStreamSpliceFlags::CLOSE_TARGET,
                glib::Priority::DEFAULT,
            )
            .await
            .unwrap();
            String::from_utf8(out.steal_as_bytes().to_vec()).unwrap()
        })
    };
    let act = |name: &str| gtk4::prelude::ActionGroupExt::activate_action(&window, name, None);

    // Nothing selected: all of it.
    act("copy-rich-text");
    assert!(clipboard.formats().contain_mime_type("text/html"));
    assert_eq!(
        read("text/html"),
        "<meta charset=\"utf-8\"><h1>Title</h1>\n<p>Some <strong>bold</strong> text.</p>\n<blockquote>\n<p>A quote.</p>\n</blockquote>\n"
    );
    assert_eq!(ctx.block_on(clipboard.read_text_future()).unwrap().unwrap(), editor.text());
    assert!(window.status_bar_for_test().notice_text().contains("rich text"));

    // A selection: that alone.
    let line = |n: i32| buffer.iter_at_line(n).unwrap();
    buffer.select_range(&line(2), &line(3));
    act("copy-rich-text");
    assert_eq!(read("text/html"), "<meta charset=\"utf-8\"><p>Some <strong>bold</strong> text.</p>\n");
    assert_eq!(ctx.block_on(clipboard.read_text_future()).unwrap().unwrap(), "Some **bold** text.\n");
    buffer.set_modified(false);
    window.close();
}

/// Unsaved work is kept as it is typed, and comes back if indiEdit ends
/// without asking about it (a crash, say); saved, or let go, it is gone.
/// With the preference on, closing asks nothing and the next start gives the
/// unsaved documents back.
fn check_keep_unsaved_on_exit() {
    use crate::editor::drafts;
    drafts::TESTING.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = std::fs::remove_dir_all(drafts::folder());
    let before = Settings::load();
    // No files from other checks' sessions.
    let _ = std::fs::remove_file(crate::config::Session::session_file());
    let settings = Settings { session_restore: true, keep_unsaved_on_exit: true, ..Settings::default() };
    settings.save().unwrap();
    let start = |id: &str| {
        let app = crate::app::IndiEditApp::new(id);
        app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
        app.register(gtk4::gio::Cancellable::NONE).unwrap();
        let window = super::main_window::MainWindow::new(&app, &settings);
        window.present();
        (app, window)
    };

    let (_app, window) = start("com.indomitusgroup.indiedit.keep");
    type_at_end(&window.current_editor().unwrap(), "first note");
    window.new_file();
    type_at_end(&window.current_editor().unwrap(), "second note");
    // At once, before the two seconds after which a draft is written.
    window.close();
    pump(100);
    assert!(!window.is_visible(), "closed without asking");
    assert_eq!(drafts::load_all().len(), 2);

    let (app, again) = start("com.indomitusgroup.indiedit.keep2");
    let texts: Vec<(String, bool)> =
        again.editors_for_test().iter().map(|e| (e.text(), e.is_modified())).collect();
    assert_eq!(texts, [("first note".to_string(), true), ("second note".to_string(), true)]);

    // Quit keeps them too.
    app.activate_action("quit", None);
    pump(100);
    assert!(!again.is_visible(), "quit without asking");
    assert_eq!(drafts::load_all().len(), 2);

    // Off, it asks as before.
    Settings { keep_unsaved_on_exit: false, ..settings.clone() }.save().unwrap();
    let (_app, asked) = start("com.indomitusgroup.indiedit.keep3");
    asked.close();
    pump(100);
    assert!(asked.is_visible(), "asked before closing");
    asked.close_without_asking();
    pump(100);
    assert!(drafts::load_all().is_empty(), "let go, as the user said");

    before.save().unwrap();
    drafts::TESTING.store(false, std::sync::atomic::Ordering::Relaxed);
}

fn check_drafts() {
    use crate::editor::drafts;
    drafts::TESTING.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = std::fs::remove_dir_all(drafts::folder());
    let tree = TempTree::new(&[]);
    tree.write("notes.md", "Saved text.\n");
    let notes_path = tree.path().join("notes.md");
    let settings = Settings { session_restore: false, ..Settings::default() };
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.drafts");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &settings);
    window.present();
    // An article never saved, and a file with changes not saved.
    let article = window.current_editor().unwrap();
    article.set_language("markdown");
    type_at_end(&article, "# My article\n\nHalf written");
    window.open_file(&notes_path);
    let notes = window.current_editor().unwrap();
    type_at_end(&notes, "More, unsaved.\n");
    assert!(pump_until(|| drafts::load_all().len() == 2, 5000), "kept within seconds: {:?}", drafts::load_all());

    // indiEdit "ends without asking" (this window just left be): started
    // again, it gives them back, unsaved still.
    let next_app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.drafts2");
    next_app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    next_app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let again = super::main_window::MainWindow::new(&next_app, &settings);
    again.present();
    pump(100);
    assert_eq!(again.tab_titles(), ["Untitled", "notes.md"], "the article in the blank tab");
    let texts: Vec<(String, bool, Option<String>)> = again
        .editors_for_test()
        .iter()
        .map(|e| (e.text(), e.is_modified(), e.language_id()))
        .collect();
    assert_eq!(texts[0], ("# My article\n\nHalf written".to_string(), true, Some("markdown".to_string())));
    assert_eq!(texts[1], ("Saved text.\nMore, unsaved.\n".to_string(), true, Some("markdown".to_string())));
    assert!(again.status_bar_for_test().notice_text().contains("Restored 2"), "{:?}", again.status_bar_for_test().notice_text());
    // (The first window, "crashed", is left as it is: it does nothing more.)
    let _ = window;

    // Saved: its draft goes. Typing on keeps the same one.
    again.focus_file_for_test(&notes_path);
    again.save_current_as(&notes_path);
    assert_eq!(drafts::load_all().len(), 1);
    let article = again.editors_for_test()[0].clone();
    type_at_end(&article, ", now longer.");
    article.write_draft();
    let kept = drafts::load_all();
    assert_eq!(kept.len(), 1);
    assert!(kept[0].text.ends_with("now longer."));
    // Closed with "Don't Save": gone too, and nothing comes back.
    again.close_without_asking();
    pump(100);
    assert!(drafts::load_all().is_empty(), "{:?}", drafts::load_all());

    drafts::TESTING.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = std::fs::remove_dir_all(drafts::folder());
}

/// Ctrl+B and Ctrl+I in Markdown: a selection over several paragraphs, a
/// quote and a list makes each bold (or italic) on its own, and comes off
/// again; elsewhere they are HTML's.
fn check_markdown_emphasis() {
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.emphasis");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    let editor = window.current_editor().unwrap();
    editor.set_language("markdown");
    let text = "# Notes\n\nFirst paragraph.\n\n> Quoted line.\n\n- one\n- two\n";
    editor.set_text(text);
    let buffer = editor.text_buffer().unwrap();
    buffer.select_range(&buffer.iter_at_line(2).unwrap(), &buffer.end_iter());
    let act = |name: &str| gtk4::prelude::ActionGroupExt::activate_action(&window, name, None);
    act("markup-bold");
    assert_eq!(editor.text(), "# Notes\n\n**First paragraph.**\n\n> **Quoted line.**\n\n- **one**\n- **two**\n");
    // Still selected: again takes it off.
    act("markup-bold");
    assert_eq!(editor.text(), text);
    act("markup-italic");
    assert_eq!(editor.text(), "# Notes\n\n*First paragraph.*\n\n> *Quoted line.*\n\n- *one*\n- *two*\n");
    // One undo takes it all.
    buffer.undo();
    assert_eq!(editor.text(), text);
    // With nothing selected: the markers, the cursor between.
    buffer.place_cursor(&buffer.end_iter());
    act("markup-bold");
    assert!(editor.text().ends_with("****"));
    assert_eq!(buffer.cursor_position(), buffer.end_iter().offset() - 2);

    // Not Markdown: HTML's.
    editor.set_language("html");
    editor.set_text("word");
    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    act("markup-bold");
    assert_eq!(editor.text(), "<strong>word</strong>");
    buffer.set_modified(false);
    window.close();
}

/// With the view split, Save, Undo, Close and tab switching act on the pane
/// being worked in, the second as well as the first, and still do once a
/// menu has taken the focus. A tab closed in the second pane goes from it,
/// and with the first pane empty the second's document is the current one.
fn check_split_panes() {
    let tree = TempTree::new(&[]);
    tree.write("left.txt", "left\n");
    tree.write("right.txt", "right\n");
    tree.write("third.txt", "third\n");
    let (left, right, third) = (tree.path().join("left.txt"), tree.path().join("right.txt"), tree.path().join("third.txt"));
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.split");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    let act = |name: &str| gtk4::prelude::ActionGroupExt::activate_action(&window, name, None);
    let read = |path: &std::path::Path| std::fs::read_to_string(path).unwrap();
    let tabs = window.tab_view_for_test();
    let type_at_end = |editor: &EditorView, text: &str| {
        let buffer = editor.text_buffer().unwrap();
        buffer.insert(&mut buffer.end_iter(), text);
    };
    let work_in = |editor: &EditorView| {
        editor.source_view().unwrap().grab_focus();
        pump(50);
    };

    window.open_file(&left);
    window.open_file(&right);
    let left_editor = window.open_editor_for(&left).unwrap();
    let right_editor = window.open_editor_for(&right).unwrap();
    act("split-horizontal");
    act("move-to-other-pane");
    assert_eq!(window.current_editor().as_ref(), Some(&right_editor), "the moved tab's pane is worked in");
    type_at_end(&left_editor, "L");
    type_at_end(&right_editor, "R");

    // Working in the right pane, with the focus then gone to a menu.
    work_in(&right_editor);
    gtk4::prelude::GtkWindowExt::set_focus(&window, None::<&gtk4::Widget>);
    act("save-file");
    assert_eq!(read(&right), "right\nR", "Save wrote the right pane's file");
    assert_eq!(read(&left), "left\n", "and not the left's");
    assert!(!right_editor.is_modified() && left_editor.is_modified());
    assert!(!tabs.tab_marker_for_test(&right_editor).is_visible());
    assert!(tabs.tab_marker_for_test(&left_editor).is_visible());
    act("undo");
    assert_eq!((left_editor.text(), right_editor.text()), ("left\nL".to_string(), "right\n".to_string()), "Undo too");

    // And the left pane, by its keyboard focus.
    work_in(&left_editor);
    assert_eq!(window.current_editor().as_ref(), Some(&left_editor));
    act("save-file");
    assert_eq!(read(&left), "left\nL");
    assert_eq!(read(&right), "right\nR");

    // A file opened while working in the right pane opens there; switching
    // tabs and closing stay in it.
    work_in(&right_editor);
    window.open_file(&third);
    let third_editor = window.open_editor_for(&third).unwrap();
    assert_eq!(window.current_editor().as_ref(), Some(&third_editor));
    act("next-tab");
    assert_eq!(window.current_editor().as_ref(), Some(&right_editor), "next tab, in the right pane");
    act("next-tab");
    assert_eq!(window.current_editor().as_ref(), Some(&third_editor));
    act("close-tab");
    assert!(third_editor.parent().is_none(), "closed in the right pane, it is gone from it");
    assert!(!tabs.open_files().iter().any(|(path, _)| path == &third));
    assert_eq!(window.current_editor().as_ref(), Some(&right_editor));
    assert_eq!(tabs.open_files().len(), 2, "the others are still tracked");

    // With the left pane emptied, the right one's document is current.
    work_in(&left_editor);
    act("close-tab");
    assert!(left_editor.parent().is_none());
    assert_eq!(window.current_editor().as_ref(), Some(&right_editor));
    type_at_end(&right_editor, "!");
    act("save-file");
    assert_eq!(read(&right), "right\n!", "its text since the Undo, saved");
    window.close();
}

/// Ctrl+K in Markdown: the selection becomes a link's words with the
/// cursor between the parentheses, a selected address the address, and in
/// a link it comes off; elsewhere it is HTML's.
fn check_markdown_links() {
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.links");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    let editor = window.current_editor().unwrap();
    editor.set_language("markdown");
    let buffer = editor.text_buffer().unwrap();
    let act = |name: &str| gtk4::prelude::ActionGroupExt::activate_action(&window, name, None);
    let select = |from: i32, to: i32| buffer.select_range(&buffer.iter_at_offset(from), &buffer.iter_at_offset(to));
    let cursor = || buffer.cursor_position();

    // The words, then the cursor in the parentheses, in a snippet so Tab
    // goes past the link.
    let text = "See the guide here.";
    editor.set_text(text);
    select(4, 13);
    act("markup-anchor");
    assert_eq!(editor.text(), "See [the guide]() here.");
    assert_eq!(cursor(), 16, "between the parentheses");
    assert!(!buffer.has_selection());
    assert!(crate::editor::snippet_view::in_snippet(&editor), "Tab moves on");
    buffer.insert_at_cursor("https://x.org");
    assert_eq!(editor.text(), "See [the guide](https://x.org) here.");
    buffer.undo();
    buffer.undo();
    assert_eq!(editor.text(), text, "the link was one undo");

    // In a link: it comes off, its words selected.
    editor.set_text("See [the guide](https://x.org) here.");
    buffer.place_cursor(&buffer.iter_at_offset(8));
    act("markup-anchor");
    assert_eq!(editor.text(), text);
    let (a, b) = buffer.selection_bounds().unwrap();
    assert_eq!((a.offset(), b.offset()), (4, 13));

    // A selected address: the cursor in the brackets for the words.
    editor.set_text("Visit https://x.org now");
    select(6, 19);
    act("markup-anchor");
    assert_eq!(editor.text(), "Visit [](https://x.org) now");
    assert_eq!(cursor(), 7);

    // Nothing selected: brackets and parentheses to fill, the brackets first.
    editor.set_text("A ");
    buffer.place_cursor(&buffer.end_iter());
    act("markup-anchor");
    assert_eq!(editor.text(), "A []()");
    assert_eq!(cursor(), 3);

    // A list item's marker stays outside; lines of one paragraph go in
    // whole, the cursor still in the parentheses.
    editor.set_text("- an item\n");
    select(0, 9);
    act("markup-anchor");
    assert_eq!(editor.text(), "- [an item]()\n");
    assert_eq!(cursor(), 12);
    editor.set_text("    one\n    two\n");
    select(4, 15);
    act("markup-anchor");
    assert_eq!(editor.text(), "    [one\n    two]()\n", "no extra indent");
    assert_eq!(cursor(), 18);

    // Across paragraphs: nothing, and a word why.
    let text = "One.\n\nTwo.\n";
    editor.set_text(text);
    select(0, 10);
    act("markup-anchor");
    assert_eq!(editor.text(), text);
    assert!(window.status_bar_for_test().notice_text().contains("paragraphs"));

    // Not Markdown: HTML's, the cursor in the address.
    editor.set_language("html");
    editor.set_text("word");
    select(0, 4);
    act("markup-anchor");
    assert_eq!(editor.text(), "<a href=\"\">word</a>");
    assert_eq!(cursor(), 9);
    buffer.set_modified(false);
    window.close();
}

/// Invisible characters copied with text (from an email, say) are left out
/// of the starts of pasted lines, where they would stop a "> quote" being a
/// quote; Zap Gremlins removes them all.
fn check_invisible_characters() {
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.invisible");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    pump(100);
    let editor = window.current_editor().unwrap();
    let view = editor.source_view().unwrap();
    let buffer = editor.text_buffer().unwrap();
    let copied = "\u{200c}> Hi,\n\n\u{200c}\u{200b}> Our news.\nplain\u{200c}word\n";
    let cleaned = "> Hi,\n\n> Our news.\nplain\u{200c}word\n";
    gtk4::prelude::WidgetExt::clipboard(&view).set_text(copied);

    // Edit > Paste.
    editor.paste();
    assert!(pump_until(|| !editor.text().is_empty(), 3000), "pasted");
    assert_eq!(editor.text(), cleaned, "invisible characters left out at line starts only");
    let bar = window.status_bar_for_test();
    assert!(bar.notice_text().contains("Left out 3 invisible characters"), "{:?}", bar.notice_text());
    // One undo takes the whole paste.
    buffer.undo();
    assert_eq!(editor.text(), "");

    // The text's own paste (Ctrl+V, its menu).
    view.emit_paste_clipboard();
    assert!(pump_until(|| !editor.text().is_empty(), 3000), "pasted again");
    assert_eq!(editor.text(), cleaned);
    // Typing afterwards is left alone.
    buffer.place_cursor(&buffer.start_iter());
    buffer.insert_at_cursor("\u{200b}");
    assert!(editor.text().starts_with('\u{200b}'));

    // A middle click's paste (of what is selected elsewhere).
    editor.set_text("Before\n");
    gtk4::prelude::WidgetExt::primary_clipboard(&view).set_text(copied);
    crate::editor::cursors::paste_selection_at(&editor, &buffer.end_iter());
    assert!(pump_until(|| editor.text().len() > "Before\n".len(), 3000), "pasted by the middle button");
    assert_eq!(editor.text(), format!("Before\n{cleaned}"));
    buffer.insert_at_cursor("\u{200b}x");
    assert!(editor.text().ends_with("\u{200b}x"), "and typing after it is left alone");

    // Several carets' paste, a line at each.
    editor.set_text("\n\n");
    buffer.place_cursor(&buffer.start_iter());
    crate::editor::cursors::toggle_at(&editor, &buffer.iter_at_line(1).unwrap());
    crate::editor::cursors::paste_text(&editor, "\u{200c}> one\n\u{200c}> two");
    assert_eq!(editor.text(), "> one\n> two\n");
    crate::editor::cursors::insert_each(&editor, "!");
    assert_eq!(editor.text(), "> one!\n> two!\n", "the carets aren't after what each pasted");
    crate::editor::cursors::clear(&editor);

    // Zap Gremlins: every invisible character, but an emoji's joiners.
    editor.set_text("\u{200c}> Hi\u{200b} there\nA family: 👨\u{200d}👩\u{200d}👧\n");
    gtk4::prelude::ActionGroupExt::activate_action(&window, "text-zap-gremlins", None);
    assert_eq!(editor.text(), "> Hi there\nA family: 👨\u{200d}👩\u{200d}👧\n");
    assert!(bar.notice_text().contains("Removed 2 invisible"), "{:?}", bar.notice_text());
    gtk4::prelude::ActionGroupExt::activate_action(&window, "text-zap-gremlins", None);
    assert!(bar.notice_text().contains("No invisible"), "{:?}", bar.notice_text());
    buffer.set_modified(false);
    window.close();
}

/// A document written here and saved goes into Open Recent, as one opened
/// does, and is there the next time.
fn check_recent_files() {
    let tree = TempTree::new(&[]);
    tree.write("notes.txt", "notes\n");
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.recenttest");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let settings = Settings { session_restore: false, ..Settings::default() };
    let window = super::main_window::MainWindow::new(&app, &settings);
    window.present();
    gtk4::prelude::ActionGroupExt::activate_action(&window, "clear-recent-files", None);
    assert_eq!(window.recent_file_labels(), ["No Recent Files"]);

    type_at_end(&window.current_editor().unwrap(), "An article.\n");
    window.save_current_as(&tree.path().join("article.md"));
    assert_eq!(window.recent_file_labels(), ["article.md"]);
    window.open_file(&tree.path().join("notes.txt"));
    assert_eq!(window.recent_file_labels(), ["notes.txt", "article.md"]);
    // Saved again, it is the most recent.
    let article = window.current_editor().unwrap();
    gtk4::prelude::ActionGroupExt::activate_action(&window, "prev-tab", None);
    type_at_end(&window.current_editor().unwrap(), "More.\n");
    window.save_current_as(&tree.path().join("article.md"));
    assert_eq!(window.recent_file_labels(), ["article.md", "notes.txt"]);
    let _ = article;

    // A window made afresh (as at the next start) has them.
    let next = super::main_window::MainWindow::new(&app, &settings);
    assert_eq!(next.recent_file_labels(), ["article.md", "notes.txt"]);
    next.close();
    window.close();
}

/// The preview is as wide as it was last left, from one start to the next,
/// wider than the document if it was (then it takes the whole of it).
fn check_preview_width() {
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.previewwidth");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let open = |preview_width: i32| {
        let settings = Settings { session_restore: false, preview_width, sidebar_visible: false, ..Settings::default() };
        settings.save().unwrap();
        let window = super::main_window::MainWindow::new(&app, &settings);
        window.set_default_size(1200, 500);
        window.present();
        let editor = window.current_editor().unwrap();
        editor.set_text("# Title\n\nText.\n");
        // (Nothing to save, so it closes without asking.)
        editor.text_buffer().unwrap().set_modified(false);
        gtk4::prelude::ActionGroupExt::activate_action(&window, "toggle-preview", None);
        pump(400);
        let scrolled = window.preview_label().parent().unwrap().parent().unwrap();
        let paned = scrolled.parent().and_downcast::<gtk4::Paned>().unwrap();
        (window, scrolled, paned)
    };
    let (window, scrolled, paned) = open(600);
    assert!((scrolled.width() - 600).abs() <= 2, "{} wide", scrolled.width());
    // Dragged wider, and closed: that is kept.
    paned.set_position(paned.width() - 750);
    pump(200);
    window.close();
    pump(100);
    let kept = Settings::load().preview_width;
    assert!((kept - 750).abs() <= 2, "kept {kept}");

    let (window, scrolled, _) = open(kept);
    assert!((scrolled.width() - 750).abs() <= 2, "{} wide", scrolled.width());
    window.close();
    // Wider than the document: all of it, but the text's narrowest (its
    // line numbers).
    let (window, _, paned) = open(5000);
    let (narrowest, _, _, _) = paned.start_child().unwrap().measure(gtk4::Orientation::Horizontal, -1);
    assert!(paned.position() <= narrowest.max(1), "{} for the text, which needs {narrowest}", paned.position());
    window.close();
}

/// A new document takes the keyboard focus, ready to type in, from wherever
/// it was (here the search bar).
fn check_new_document_focus() {
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.newfocus");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    pump(200);
    let act = |name: &str| gtk4::prelude::ActionGroupExt::activate_action(&window, name, None);
    act("find");
    pump(200);
    let focused_text = || {
        let editor = window.current_editor().unwrap();
        let view = editor.source_view().unwrap();
        gtk4::prelude::GtkWindowExt::focus(&window).is_some_and(|f| f == view.upcast::<gtk4::Widget>())
    };
    assert!(!focused_text(), "the search bar has it");
    let before = window.current_editor().unwrap();
    act("new-file");
    pump(200);
    assert_ne!(window.current_editor().unwrap(), before, "a new tab");
    assert!(focused_text(), "the new document's text has the focus");
    window.close();
}

/// A tab shows its whole name up to about 50 characters, then ends in "…",
/// keeping to that as the name changes.
fn check_tab_widths() {
    let tree = TempTree::new(&[]);
    let short = "Chapter 3.md";
    let long = "Draft chapter on the 2025 insurance retreat v3.md"; // 49
    let longer = format!("{}{}", "An exceedingly long working title for a chapter ", "that keeps on going and going.md"); // 80
    for name in [short, long, longer.as_str()] {
        tree.write(name, "text\n");
    }
    let tabs = TabView::new(&Settings::default());
    let window = gtk4::Window::new();
    window.set_default_size(1500, 400);
    window.set_child(Some(&tabs));
    window.present();
    let mut labels = Vec::new();
    for name in [short, long, longer.as_str()] {
        tabs.open_file(&tree.path().join(name));
        labels.push(tabs.tab_label_for_test(&tabs.current_editor().unwrap()));
    }
    pump(300);
    let ellipsized = |label: &gtk4::Label| label.layout().is_ellipsized();
    let width_of = |label: &gtk4::Label, text: &str| label.create_pango_layout(Some(text)).pixel_size().0;
    assert!(!ellipsized(&labels[0]) && !ellipsized(&labels[1]), "{} and {} wide", labels[0].width(), labels[1].width());
    assert_eq!(labels[1].width(), width_of(&labels[1], long), "as wide as its name");
    assert!(ellipsized(&labels[2]), "an 80-character name is cut short");
    let fifty: String = longer.chars().take(50).chain(['\u{2026}']).collect();
    assert_eq!(labels[2].width(), width_of(&labels[2], &fifty), "to its first 50 characters");

    // Unsaved, a name cut short still shows its marker, after the "…".
    let editor = tabs.current_editor().unwrap();
    let marker = tabs.tab_marker_for_test(&editor);
    assert!(!marker.is_visible());
    type_at_end(&editor, "more");
    pump(200);
    assert!(marker.is_visible() && marker.width() > 0, "the marker shows");
    let x = |w: &gtk4::Label| w.compute_point(&window, &gtk4::graphene::Point::new(0.0, 0.0)).unwrap().x();
    assert!(x(&marker) >= x(&labels[2]) + labels[2].width() as f32, "after the title");
    assert!(ellipsized(&labels[2]), "the title is still cut short");
    assert_eq!(tabs.tab_text(&editor), format!("{longer} \u{2022}"));

    // Renamed shorter (and so saved), the tab fits the new name.
    tabs.save_editor(&editor, &tree.path().join("Short.md")).unwrap();
    pump(200);
    assert_eq!(tabs.tab_text(&editor), "Short.md");
    assert!(!marker.is_visible());
    assert!(!ellipsized(&labels[2]) && labels[2].width() < labels[0].width(), "{} wide", labels[2].width());
    type_at_end(&editor, "more");
    pump(200);
    assert_eq!(tabs.tab_text(&editor), "Short.md \u{2022}");
    assert!(!ellipsized(&labels[2]));

    // The documents are listed (for the session) in the order of their tabs,
    // as dragged.
    let names = || tabs.open_files().iter().map(|(p, _)| p.file_name().unwrap().to_string_lossy().to_string()).collect::<Vec<_>>();
    assert_eq!(names(), [short, long, "Short.md"]);
    tabs.move_tab_for_test(&editor, 0);
    assert_eq!(names(), ["Short.md", short, long]);
    window.close();
}

/// The status bar counts the words and characters of the document in front,
/// or of the selection out of it, keeping up with typing and tab changes.
fn check_word_count() {
    let tree = TempTree::new(&[]);
    tree.write("a.txt", "one two three four\n");
    tree.write("b.txt", "The insurer\u{2014}it said\n");
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.wordcount");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.set_default_size(1000, 600);
    window.present();
    window.open_file(&tree.path().join("a.txt"));
    pump(100);
    let bar = window.status_bar_for_test();
    let counted = |want: &str| pump_until(|| bar.count_text() == want, 2000);
    assert!(counted("4 words, 18 characters"), "{}", bar.count_text());

    // At the left end of the status bar, beside the line and column.
    let mut labels = Vec::new();
    let mut child = bar.first_child();
    while let Some(c) = child {
        if let Some(label) = c.downcast_ref::<gtk4::Label>() {
            labels.push(label.clone());
        }
        child = c.next_sibling();
    }
    assert!(labels[0].text().starts_with("Ln "), "{}", labels[0].text());
    assert_eq!(labels[1].text(), "4 words, 18 characters");
    let x = labels[1].compute_point(&bar, &gtk4::graphene::Point::new(0.0, 0.0)).unwrap().x();
    assert!(x < bar.width() as f32 / 3.0, "at {x} of {}", bar.width());
    assert!(labels[1].tooltip_text().unwrap().contains("15 without spaces"));

    // Typing is counted once it pauses.
    let a = window.current_editor().unwrap();
    let buffer = a.text_buffer().unwrap();
    buffer.place_cursor(&buffer.end_iter());
    buffer.insert_at_cursor("five");
    assert!(counted("5 words, 22 characters"), "{}", bar.count_text());

    // A selection is counted out of the document.
    buffer.select_range(&buffer.iter_at_offset(4), &buffer.iter_at_offset(13));
    assert!(counted("2 of 5 words, 9 of 22 characters"), "{}", bar.count_text());
    assert!(labels[1].tooltip_text().unwrap().contains("Selected: 2 words"), "{:?}", labels[1].tooltip_text());
    buffer.place_cursor(&buffer.start_iter());
    assert!(counted("5 words, 22 characters"), "{}", bar.count_text());

    // Another tab: its own count; and back again.
    window.open_file(&tree.path().join("b.txt"));
    assert!(counted("4 words, 19 characters"), "{}", bar.count_text());
    let b = window.current_editor().unwrap();
    gtk4::prelude::ActionGroupExt::activate_action(&window, "prev-tab", None);
    assert!(counted("5 words, 22 characters"), "{}", bar.count_text());
    // A change to a document behind does not touch the count shown.
    b.text_buffer().unwrap().insert_at_cursor("more words here ");
    pump(300);
    assert_eq!(bar.count_text(), "5 words, 22 characters");
    window.close();
}

/// Searching: typing goes to the first match from the cursor; next and
/// previous go on from the match selected, round the ends; F3 (Find Next)
/// does too, in another tab and with the bar closed.
fn check_searching() {
    let tree = TempTree::new(&[]);
    tree.write("a.txt", "one two one three one\n");
    tree.write("b.txt", "none\nnone one\n");
    let editor = EditorView::new(&Settings::default());
    editor.set_text("one two one three one\n");
    let buffer = editor.text_buffer().unwrap();
    let selected = || buffer.selection_bounds().map(|(a, b)| (a.offset(), b.offset()));
    buffer.place_cursor(&buffer.iter_at_offset(5));
    editor.find_text("one", false, false, false);
    assert_eq!(selected(), Some((8, 11)), "the first after the cursor");
    editor.find_next();
    assert_eq!(selected(), Some((18, 21)));
    editor.find_next();
    assert_eq!(selected(), Some((0, 3)), "round to the first");
    editor.find_prev();
    assert_eq!(selected(), Some((18, 21)), "back round to the last");
    editor.find_prev();
    assert_eq!(selected(), Some((8, 11)));
    // As the query grows, the match selected stays if it still matches.
    editor.find_text("one ", false, false, false);
    assert_eq!(selected(), Some((8, 12)));

    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.searchtest");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    window.open_file(&tree.path().join("a.txt"));
    pump(100);
    let a = window.current_editor().unwrap();
    let a_buffer = a.text_buffer().unwrap();
    a_buffer.place_cursor(&a_buffer.start_iter());
    let act = |name: &str| gtk4::prelude::ActionGroupExt::activate_action(&window, name, None);
    // Nothing searched for yet: Find Next opens the bar.
    act("find-next");
    window.search_for("one");
    pump(250);
    let a_selected = || a_buffer.selection_bounds().map(|(x, y)| (x.offset(), y.offset()));
    assert_eq!(a_selected(), Some((0, 3)), "typing goes to the first match");
    window.press_enter_in_search();
    assert_eq!(a_selected(), Some((8, 11)), "Enter goes to the next");
    window.press_enter_in_search();
    assert_eq!(a_selected(), Some((18, 21)));
    act("find-previous");
    assert_eq!(a_selected(), Some((8, 11)), "Shift+F3 goes back");
    act("find-next");
    assert_eq!(a_selected(), Some((18, 21)), "F3 goes on");

    // In another document, F3 looks for the same thing.
    window.open_file(&tree.path().join("b.txt"));
    pump(100);
    let b = window.current_editor().unwrap();
    let b_buffer = b.text_buffer().unwrap();
    b_buffer.place_cursor(&b_buffer.start_iter());
    act("find-next");
    let b_selected = || b_buffer.selection_bounds().map(|(x, y)| (x.offset(), y.offset()));
    assert_eq!(b_selected(), Some((1, 4)), "the one in \"none\"");
    act("find-next");
    assert_eq!(b_selected(), Some((6, 9)));
    window.close();
}

/// The preview goes beside the document in front, under its tab like the
/// text, and moves with the tab brought forward.
fn check_preview_place() {
    let tree = TempTree::new(&[]);
    tree.write("a.md", "# A\n");
    tree.write("b.md", "# B\n");
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.previewplace");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.set_default_size(1000, 600);
    window.present();
    window.open_file(&tree.path().join("a.md"));
    window.open_file(&tree.path().join("b.md"));
    pump(100);
    assert_eq!(window.preview_beside(), None);
    let toggle = || gtk4::prelude::ActionGroupExt::activate_action(&window, "toggle-preview", None);

    toggle();
    pump(300);
    let b = window.current_editor().unwrap();
    assert_eq!(window.preview_beside().as_ref(), Some(&b));
    // Under the tab bar: its top is the document's, not the tabs'.
    let label = window.preview_label();
    let top = |w: &gtk4::Widget| w.compute_point(&window, &gtk4::graphene::Point::new(0.0, 0.0)).unwrap().y();
    let text = b.source_view().unwrap();
    assert!(top(label.upcast_ref()) >= top(b.upcast_ref()), "the preview starts below the tabs");
    assert!((top(b.upcast_ref()) - top(text.upcast_ref())).abs() < 2.0);
    assert!(label.text().contains('B'), "{}", label.text());
    let width = window.preview_label().parent().unwrap().parent().unwrap().width();
    assert!(width > 300, "the preview is {width} wide");

    // Another tab brought forward takes it, as wide, showing its text.
    gtk4::prelude::ActionGroupExt::activate_action(&window, "prev-tab", None);
    pump(300);
    let a = window.current_editor().unwrap();
    assert_ne!(a, b);
    assert_eq!(window.preview_beside().as_ref(), Some(&a));
    assert!(window.preview_label().text().contains('A'), "{}", window.preview_label().text());
    let moved = window.preview_label().parent().unwrap().parent().unwrap().width();
    assert!((moved - width).abs() <= 2, "{moved} wide, was {width}");

    // Hidden and shown again; and after the tab it is in is closed.
    toggle();
    assert_eq!(window.preview_beside(), None);
    toggle();
    pump(100);
    assert_eq!(window.preview_beside().as_ref(), Some(&a));
    gtk4::prelude::ActionGroupExt::activate_action(&window, "close-tab", None);
    pump(300);
    assert_eq!(window.preview_beside().as_ref(), Some(&b));
    assert!(window.preview_label().text().contains('B'));
    window.close();
}

/// Where the window was is kept on closing and given back on opening (on
/// X11, as these tests run).
fn check_window_place() {
    use crate::ui::window_place;
    Settings { session_restore: false, ..Settings::default() }.save().unwrap();
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.placetest");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings::load());
    window.present();
    pump(200);
    window_place::move_to(window.upcast_ref(), 120, 80);
    pump(200);
    assert_eq!(window_place::position(window.upcast_ref()), Some((120, 80)));
    window.close();
    pump(100);
    let saved = Settings::load();
    assert_eq!((saved.window_x, saved.window_y), (Some(120), Some(80)));

    // Opened again, it goes back there.
    let again = super::main_window::MainWindow::new(&app, &saved);
    again.present();
    pump(300);
    assert_eq!(window_place::position(again.upcast_ref()), Some((120, 80)));
    again.close();
    Settings { session_restore: false, ..Settings::default() }.save().unwrap();
}

/// The preview pane is coloured as the editor's colour scheme colours text,
/// not as the desktop theme: light under a dark theme with a light scheme.
fn check_preview_colors() {
    use super::main_window::scheme_text_colors;
    let (background, foreground) = scheme_text_colors("Adwaita");
    let luminance = |c: &gtk4::gdk::RGBA| 0.2126 * c.red() + 0.7152 * c.green() + 0.0722 * c.blue();
    let parse = |c: Option<String>| gtk4::gdk::RGBA::parse(c.expect("a colour").as_str()).unwrap();
    assert!(luminance(&parse(background)) > 0.8, "Adwaita's text background is light");
    assert!(luminance(&parse(foreground)) < 0.4, "and its text dark (#504E55)");
    assert_eq!(scheme_text_colors("no-such-scheme"), (None, None));

    let gtk_settings = gtk4::Settings::default().unwrap();
    gtk_settings.set_gtk_application_prefer_dark_theme(true);
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.previewtest");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let mut settings = Settings { session_restore: false, color_scheme: "Adwaita".into(), ..Settings::default() };
    let window = super::main_window::MainWindow::new(&app, &settings);
    window.present();
    window.current_editor().unwrap().set_text("# Notes\n\nSome *text*.\n");
    gtk4::prelude::ActionGroupExt::activate_action(&window, "toggle-preview", None);
    pump(200);
    let label = window.preview_label();
    assert!(luminance(&label.color()) < 0.4, "dark text, as the editor's: {:?}", label.color());
    // A dark scheme, a dark preview.
    settings.color_scheme = "cobalt".into();
    window.apply_settings(&settings);
    pump(100);
    assert!(luminance(&label.color()) > 0.7, "light text, as the editor's: {:?}", label.color());

    // Its text is as large as the editor's, and follows it.
    let size = |w: &gtk4::Widget| w.pango_context().font_description().unwrap().size();
    let text = || window.current_editor().unwrap().source_view().unwrap().upcast::<gtk4::Widget>();
    assert_eq!(size(label.upcast_ref()), size(&text()));
    settings.font_size = 17;
    window.apply_settings(&settings);
    pump(100);
    let seventeen = size(label.upcast_ref());
    assert_eq!(seventeen, size(&text()));
    settings.save().unwrap();
    gtk4::prelude::ActionGroupExt::activate_action(&window, "zoom-in", None);
    pump(100);
    assert!(size(label.upcast_ref()) > seventeen, "zoomed with the editor");
    assert_eq!(size(label.upcast_ref()), size(&text()));
    window.close();
    gtk_settings.set_gtk_application_prefer_dark_theme(false);
}

/// Preferences ▸ Editor ▸ Brackets and Quotes: each option sets what it
/// says, the rest wait on the first, and documents follow on closing.
fn check_bracket_preferences() {
    use crate::editor::macros::type_text;
    Settings { session_restore: false, ..Settings::default() }.save().unwrap();
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.bracketprefs");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = super::main_window::MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    window.show_preferences();
    pump(100);
    let preferences = gtk4::Window::list_toplevels()
        .into_iter()
        .filter_map(|w| w.downcast::<gtk4::Window>().ok())
        .find(|w| w.title().as_deref() == Some("Preferences") && w.is_visible())
        .expect("Preferences shows");
    let find = |name: &str| -> gtk4::CheckButton {
        let mut stack = vec![preferences.clone().upcast::<gtk4::Widget>()];
        while let Some(widget) = stack.pop() {
            if widget.widget_name() == name {
                return widget.downcast().expect("a check box");
            }
            let mut child = widget.first_child();
            while let Some(c) = child {
                child = c.next_sibling();
                stack.push(c);
            }
        }
        panic!("no {name} in Preferences");
    };

    // As the settings are: all on but quotes in prose.
    let master = find("close-brackets");
    assert!(master.is_active());
    for open in crate::editor::brackets::DEFAULT_OPENERS.chars() {
        assert!(find(&format!("close-{open}")).is_active(), "{open}");
    }
    assert!(find("close-around-selection").is_active());
    assert!(!find("close-quotes-in-prose").is_active());

    // Each one sets what it says.
    find("close-'").set_active(false);
    find("close-`").set_active(false);
    assert_eq!(Settings::load().auto_close_pairs, "([{\"");
    find("close-around-selection").set_active(false);
    assert!(!Settings::load().auto_close_surround);
    find("close-quotes-in-prose").set_active(true);
    assert!(Settings::load().auto_close_quotes_in_prose);
    // Off, the rest cannot be changed (but are kept).
    master.set_active(false);
    assert!(!Settings::load().auto_close_brackets);
    assert!(!find("close-(").is_sensitive() && !find("close-around-selection").is_sensitive());
    master.set_active(true);
    assert!(find("close-(").is_sensitive());

    // Closed, the documents type as chosen.
    preferences.close();
    pump(100);
    let editor = window.current_editor().unwrap();
    editor.choose_language(None);
    type_text(&editor, "say \"x");
    assert_eq!(editor.text(), "say \"x\"", "quotes close in prose now");
    editor.set_text("");
    type_text(&editor, "it's '");
    assert_eq!(editor.text(), "it's '", "single quotes are not chosen");

    Settings { session_restore: false, ..Settings::default() }.save().unwrap();
    window.close();
}

/// Preferences ▸ Shortcuts: finding a command, giving it a free shortcut or
/// one another command has, taking one away, and giving it back; kept for
/// next time, and shown in the shortcuts window.
fn check_custom_shortcuts() {
    use super::shortcuts_page::{read_key, Pressed, ShortcutsPage};
    use crate::config::shortcuts::Shortcuts;
    use gtk4::gdk::{Key, ModifierType as M};
    let ctrl = M::CONTROL_MASK;

    // Keys as the recorder reads them.
    assert_eq!(read_key(Key::s, ctrl, false), Pressed::Shortcut("<Control>s".into()));
    assert_eq!(read_key(Key::P, ctrl | M::SHIFT_MASK, false), Pressed::Shortcut("<Shift><Control>p".into()));
    assert_eq!(read_key(Key::F5, M::empty(), false), Pressed::Shortcut("F5".into()));
    assert_eq!(read_key(Key::Escape, M::empty(), false), Pressed::Cancel);
    assert_eq!(read_key(Key::BackSpace, M::empty(), false), Pressed::Clear);
    assert_eq!(read_key(Key::Control_L, ctrl, true), Pressed::Waiting);
    // Keys that type are refused, so typing keeps working.
    assert!(matches!(read_key(Key::a, M::empty(), false), Pressed::Refused(_)));
    assert!(matches!(read_key(Key::A, M::SHIFT_MASK, false), Pressed::Refused(_)));
    // As is Ctrl+Shift+U, which types characters by number, saying so.
    match read_key(Key::U, ctrl | M::SHIFT_MASK, false) {
        Pressed::Refused(why) => assert!(why.contains("types a character by its number"), "{why}"),
        other => panic!("Ctrl+Shift+U was taken: {other:?}"),
    }
    // Ctrl+Alt+Shift+U is fine.
    assert!(matches!(read_key(Key::U, ctrl | M::SHIFT_MASK | M::ALT_MASK, false), Pressed::Shortcut(_)));

    Shortcuts::default().save().unwrap();
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.shortcutstest");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let settings = Settings { session_restore: false, ..Settings::default() };
    let window = super::main_window::MainWindow::new(&app, &settings);
    window.present();
    let page = ShortcutsPage::new(&window);
    let preferences = gtk4::Window::new();
    preferences.set_child(Some(page.widget()));
    preferences.present();
    pump(100);
    let accels = |action: &str| app.accels_for_action(action).iter().map(|a| a.to_string()).collect::<Vec<_>>();
    let label_of = |query: &str, ending: &str| {
        page.set_query(query);
        let found = page.listed().into_iter().find(|(label, _)| label.ends_with(ending));
        found.unwrap_or_else(|| panic!("no command {ending}: {:?}", page.listed())).0
    };

    // Every menu command, and the tab ones with none.
    page.set_query("");
    let all = page.listed();
    assert!(all.len() > 200, "{} commands", all.len());
    assert!(all.iter().any(|(label, shortcut)| label.ends_with("Next Tab") && shortcut == "Ctrl+Page Down"), "{all:?}");
    assert!(!all.iter().any(|(label, _)| label.contains("No Recent")));
    // Found by name or by shortcut.
    let duplicate = label_of("duplicate line", "Duplicate Line");
    assert!(page.listed().contains(&(duplicate.clone(), "Ctrl+D".to_string())));
    page.set_query("ctrl+d");
    assert!(page.listed().iter().any(|(label, _)| *label == duplicate));
    let save = label_of("save", "\u{25b8} Save");

    // A free shortcut is given at once, and works at once.
    page.start_recording(&save);
    page.pressed(read_key(Key::F12, ctrl | M::ALT_MASK, false));
    assert_eq!(page.capture_state(), None);
    assert_eq!(accels("win.save-file"), ["<Control><Alt>F12"]);
    assert!(Shortcuts::load().is_changed("win.save-file"));
    assert!(page.listed().iter().any(|(label, shortcut)| *label == save && shortcut == "Ctrl+Alt+F12"));

    // One another command has: it says which, and moves it if asked.
    page.start_recording(&save);
    page.pressed(read_key(Key::d, ctrl, false));
    let (message, offered) = page.capture_state().expect("still asking");
    assert!(offered && message.contains("Duplicate Line"), "{message}");
    page.press_reassign();
    assert_eq!(page.capture_state(), None);
    assert_eq!(accels("win.save-file"), ["<Control>d"]);
    assert!(accels("win.duplicate-line").is_empty());
    assert_eq!(app.actions_for_accel("<Control>d").iter().map(|a| a.to_string()).collect::<Vec<_>>(), ["win.save-file"]);

    // Backspace takes one away; Escape leaves it be.
    let find = label_of("find", "\u{25b8} Find\u{2026}");
    page.start_recording(&find);
    page.pressed(read_key(Key::BackSpace, M::empty(), false));
    assert!(accels("win.find").is_empty());
    let new_file = label_of("new", "\u{25b8} New");
    page.start_recording(&new_file);
    page.pressed(read_key(Key::a, M::empty(), false));
    assert!(page.capture_state().is_some(), "a typing key is refused, and it waits");
    page.pressed(read_key(Key::Escape, M::empty(), false));
    assert_eq!(page.capture_state(), None);
    assert_eq!(accels("win.new-file"), ["<Control>n"]);

    // A command with none by default can have one.
    let utf8 = label_of("utf-8", "Encoding \u{25b8} Unicode (UTF-8)");
    page.start_recording(&utf8);
    page.pressed(read_key(Key::_8, ctrl | M::ALT_MASK, false));
    let detailed = Shortcuts::load().all().into_iter().find(|(_, a)| a == &["<Control><Alt>8"]).map(|(d, _)| d);
    assert_eq!(detailed.as_deref(), Some("win.encoding::utf-8"));
    assert_eq!(accels("win.encoding::utf-8"), ["<Control><Alt>8"]);

    // Kept for next time: a new start gives them again.
    let again = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.shortcutstest2");
    assert_eq!(again.accels_for_action("win.save-file"), ["<Control>d"]);
    assert!(again.accels_for_action("win.find").is_empty());

    // The shortcuts window shows them as they are.
    gtk4::prelude::ActionGroupExt::activate_action(&window, "show-shortcuts", None);
    pump(200);
    let overlay = window.help_overlay().expect("shortcuts window");
    let mut shown = None;
    let mut stack = vec![overlay.clone().upcast::<gtk4::Widget>()];
    while let Some(widget) = stack.pop() {
        if let Some(shortcut) = widget.downcast_ref::<gtk4::ShortcutsShortcut>() {
            if shortcut.property::<Option<String>>("action-name").as_deref() == Some("win.save-file") {
                shown = shortcut.property::<Option<String>>("accelerator");
            }
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            stack.push(c);
        }
    }
    assert_eq!(shown.as_deref(), Some("<Control>d"));
    overlay.close();

    // Several shortcuts: + adds one to those it has; both work.
    page.start_adding(&save);
    page.pressed(read_key(Key::F11, ctrl | M::ALT_MASK, false));
    assert_eq!(page.capture_state(), None);
    assert_eq!(accels("win.save-file"), ["<Control>d", "<Control><Alt>F11"]);
    let save_listed = || page.listed().into_iter().find(|(label, _)| *label == save).map(|(_, shown)| shown);
    page.set_query("save");
    assert_eq!(save_listed().as_deref(), Some("Ctrl+D, Ctrl+Alt+F11"));
    for accel in ["<Control>d", "<Control><Alt>F11"] {
        assert_eq!(app.actions_for_accel(accel).iter().map(|a| a.to_string()).collect::<Vec<_>>(), ["win.save-file"]);
    }
    // Adding one it has already changes nothing; Escape or Backspace leaves them.
    page.start_adding(&save);
    page.pressed(read_key(Key::d, ctrl, false));
    page.start_adding(&save);
    page.pressed(read_key(Key::BackSpace, M::empty(), false));
    assert_eq!(page.capture_state(), None);
    assert_eq!(accels("win.save-file"), ["<Control>d", "<Control><Alt>F11"]);
    // One another command has: reassigned, it is added.
    page.start_adding(&save);
    page.pressed(read_key(Key::D, ctrl | M::SHIFT_MASK, false));
    assert!(page.capture_state().is_some_and(|(message, offered)| offered && message.contains("Differences")));
    page.press_reassign();
    assert_eq!(accels("win.save-file"), ["<Control>d", "<Control><Alt>F11", "<Shift><Control>d"]);
    assert!(accels("win.find-differences").is_empty());
    // Clicking a shortcut takes that one away, leaving the others.
    page.click_shortcut(&save, "Ctrl+D");
    assert_eq!(accels("win.save-file"), ["<Control><Alt>F11", "<Shift><Control>d"]);
    assert!(app.actions_for_accel("<Control>d").is_empty());
    // A new one in their place, from clicking the command.
    page.start_recording(&save);
    page.pressed(read_key(Key::d, ctrl, false));
    assert_eq!(accels("win.save-file"), ["<Control>d"]);

    // Given back: one, then all.
    assert!(page.reset_command(&save));
    assert_eq!(accels("win.save-file"), ["<Control>s"]);
    assert!(!page.reset_command(&new_file), "unchanged, it offers nothing");
    let mut all = Shortcuts::load();
    all.reset_all();
    all.save().unwrap();
    app.apply_shortcuts();
    assert_eq!(accels("win.duplicate-line"), ["<Control>d"]);
    assert_eq!(accels("win.find"), ["<Control>f"]);
    assert!(accels("win.encoding::utf-8").is_empty());
    preferences.close();
    window.close();
}

/// The status bar's language opens the list of languages, which changes the
/// document's, and can make it the one new documents start with.
fn check_choosing_language() {
    let tree = TempTree::new(&[]);
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.languagetest");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let mut settings = Settings { session_restore: false, ..Settings::default() };
    settings.save().unwrap();
    let window = super::main_window::MainWindow::new(&app, &settings);
    window.present();
    pump(100);
    assert_eq!(window.status_language(), "Plain Text");
    assert!(!window.pick_language("python"), "no list open yet");

    gtk4::prelude::ActionGroupExt::activate_action(&window, "choose-language", None);
    pump(100);
    assert!(window.pick_language("pyth"));
    pump(100);
    let editor = window.current_editor().unwrap();
    assert_eq!(editor.language_id().as_deref(), Some("python3"));
    assert_eq!(window.status_language(), editor.language_name());

    // Made the default, new documents start as Python.
    gtk4::prelude::ActionGroupExt::activate_action(&window, "choose-language", None);
    pump(100);
    window.make_language_default();
    pump(100);
    assert_eq!(Settings::load().new_document_language, "python3");
    gtk4::prelude::ActionGroupExt::activate_action(&window, "new-file", None);
    assert_eq!(window.current_editor().unwrap().language_id().as_deref(), Some("python3"));

    // Back to plain text, chosen by hand: saving keeps it.
    gtk4::prelude::ActionGroupExt::activate_action(&window, "choose-language", None);
    pump(100);
    assert!(window.pick_language("plain"));
    let plain = window.current_editor().unwrap();
    assert_eq!(plain.language_id(), None);
    assert_eq!(window.status_language(), "Plain Text");
    assert!(!plain.adopt_language_of(&tree.path().join("script.sh")));

    settings.new_document_language = String::new();
    settings.save().unwrap();
    window.close();
}

/// The language list: Plain Text first, then each section's languages;
/// typing narrows it, Enter picks the first left; its last row makes the
/// document's language new documents'.
fn check_language_picker() {
    use super::language_picker::LanguagePicker;
    let chosen: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
    let defaults: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
    let (c, d) = (chosen.clone(), defaults.clone());
    let picker = LanguagePicker::new(
        Some("rust"),
        Some("markdown"),
        move |id| c.borrow_mut().push(id),
        move |id| d.borrow_mut().push(id),
    );
    let all = picker.shown();
    assert_eq!(all[0], "Plain Text");
    assert!(all.len() > 50, "{} languages", all.len());
    assert!(all.contains(&"Rust".to_string()) && all.contains(&"Markdown".to_string()));
    // The document's language is the one selected.
    let selected = picker.list.selected_row().map(|r| all[r.index() as usize].clone());
    assert_eq!(selected.as_deref(), Some("Rust"));

    picker.search.set_text("markd");
    assert_eq!(picker.shown(), ["Markdown"]);
    picker.search.emit_activate();
    assert_eq!(*chosen.borrow(), [Some("markdown".to_string())]);
    // By id, too.
    picker.search.set_text("cpp");
    assert!(picker.shown().contains(&"C++".to_string()));
    picker.search.set_text("");
    let first = picker.list.row_at_index(0).unwrap();
    first.activate();
    assert_eq!(chosen.borrow().last(), Some(&None));

    assert_eq!(picker.default_button.label().as_deref(), Some("Start New Documents as Rust"));
    picker.default_button.emit_clicked();
    assert_eq!(*defaults.borrow(), [Some("rust".to_string())]);
    assert!(!picker.default_button.is_sensitive());

    // When it already is, the row says so.
    let same = LanguagePicker::new(Some("c"), Some("c"), |_| {}, |_| {});
    assert_eq!(same.default_button.label().as_deref(), Some("New documents start as C"));
    assert!(!same.default_button.is_sensitive());
}

/// New documents start in the language the settings give, and take the
/// language of the name they are first saved under, unless one was chosen.
fn check_new_document_language() {
    let tree = TempTree::new(&[]);
    let settings = Settings { new_document_language: "markdown".into(), ..Settings::default() };
    let tabs = TabView::new(&settings);
    let window = gtk4::Window::new();
    window.set_child(Some(&tabs));
    window.present();

    tabs.add_new_file();
    let notes = tabs.current_editor().unwrap();
    assert_eq!(notes.language_id().as_deref(), Some("markdown"));
    assert_eq!(tabs.save_as_name(&notes), "untitled.md", "Save As offers the language's extension");
    type_at_end(&notes, "print('hi')\n");
    tabs.save_editor(&notes, &tree.path().join("hello.py")).unwrap();
    assert_eq!(notes.language_id().as_deref(), Some("python3"));
    // A name that suggests nothing leaves it be.
    tabs.save_editor(&notes, &tree.path().join("README")).unwrap();
    assert_eq!(notes.language_id().as_deref(), Some("python3"));
    assert_eq!(tabs.save_as_name(&notes), "README", "a saved document keeps its name");

    tabs.add_new_file();
    let chosen = tabs.current_editor().unwrap();
    // Save As follows the language chosen.
    for (language, name) in [(Some("python3"), "untitled.py"), (None, "untitled.txt"), (Some("cmake"), "CMakeLists.txt")] {
        chosen.choose_language(language);
        assert_eq!(tabs.save_as_name(&chosen), name);
    }
    chosen.choose_language(Some("c"));
    type_at_end(&chosen, "int x;\n");
    tabs.save_editor(&chosen, &tree.path().join("x.py")).unwrap();
    assert_eq!(chosen.language_id().as_deref(), Some("c"));

    // Plain text by default.
    tabs.update_settings(&Settings::default());
    tabs.add_new_file();
    assert_eq!(tabs.current_editor().unwrap().language_id(), None);
    window.close();
}

/// The header bar can be hidden, leaving the window the desktop's own title
/// bar, and brought back, while the window shows.
fn check_header_bar() {
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.headertest");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let settings = Settings { session_restore: false, show_header_bar: false, ..Settings::default() };
    let window = super::main_window::MainWindow::new(&app, &settings);
    window.present();
    pump(100);
    assert!(window.titlebar().is_none());

    window.show_header_bar(true);
    pump(100);
    assert!(window.titlebar().is_some_and(|t| t.is::<gtk4::HeaderBar>()));
    assert!(window.is_mapped());
    // Its buttons work as before.
    let (left, _, sidebar) = window.sidebar_parts();
    left.emit_clicked();
    assert!(!sidebar.get_visible());
    assert!(!left.is_active());

    window.show_header_bar(false);
    pump(100);
    assert!(window.titlebar().is_none());
    assert!(window.is_mapped());
    window.close();
}

/// The sidebar on either side of the window, and its header bar button
/// following it however it is shown or hidden.
fn check_sidebar_layout() {
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.sidebartest");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let settings = Settings { session_restore: false, sidebar_on_right: true, terminal_visible: false, ..Settings::default() };
    let window = super::main_window::MainWindow::new(&app, &settings);
    window.set_default_size(900, 500);
    window.present();
    pump(100);
    // The editor counts in the window's least size, terminal or none.
    let least = |widget: &gtk4::Widget, orientation| widget.measure(orientation, -1).0;
    let (panes, tabs) = (window.imp().editor_terminal_paned.borrow().clone().unwrap(), window.tab_view_for_test());
    for orientation in [gtk4::Orientation::Horizontal, gtk4::Orientation::Vertical] {
        let needs = least(&window.current_editor().unwrap().parent().unwrap(), orientation);
        assert!(needs > 20);
        assert!(least(tabs.upcast_ref(), orientation) >= needs && least(panes.upcast_ref(), orientation) >= needs, "{orientation:?}");
    }

    let (left, right, sidebar) = window.sidebar_parts();
    let buttons = || [(left.is_visible(), left.is_active()), (right.is_visible(), right.is_active())];
    let ticked = || window.action_state("toggle-sidebar").and_then(|v| v.get::<bool>());

    // On the right, with its button at the right end of the header bar.
    assert!(window.sidebar_on_right());
    assert_eq!(buttons(), [(false, true), (true, true)]);
    assert_eq!(ticked(), Some(true));
    let sidebar_x = |sidebar: &crate::ui::Sidebar| {
        sidebar.compute_point(&window, &gtk4::graphene::Point::new(0.0, 0.0)).unwrap().x()
    };
    assert!(sidebar_x(&sidebar) > 450.0, "sidebar at {}", sidebar_x(&sidebar));

    // Its button hides it, and View > Show Sidebar is unticked.
    right.emit_clicked();
    assert!(!sidebar.get_visible());
    assert_eq!(buttons(), [(false, false), (true, false)]);
    assert_eq!(ticked(), Some(false));
    // Shown again some other way, the button and menu item follow.
    sidebar.set_visible(true);
    assert_eq!(buttons(), [(false, true), (true, true)]);
    assert_eq!(ticked(), Some(true));
    gtk4::prelude::ActionGroupExt::activate_action(&window, "toggle-sidebar", None);
    assert!(!sidebar.get_visible());
    gtk4::prelude::ActionGroupExt::activate_action(&window, "toggle-sidebar", None);
    assert!(sidebar.get_visible());

    // Moved to the left as the window shows, keeping its width.
    pump(100);
    let width = sidebar.width();
    window.place_sidebar(false);
    pump(100);
    assert!(!window.sidebar_on_right());
    assert_eq!(buttons(), [(true, true), (false, true)]);
    assert!(sidebar_x(&sidebar) < 1.0, "sidebar at {}", sidebar_x(&sidebar));
    assert!((sidebar.width() - width).abs() <= 2, "{} wide, was {}", sidebar.width(), width);
    window.close();
}

/// A file opened as indiEdit starts (named on the command line, say) takes
/// the place of the empty document a new window begins with.
fn check_launch_with_file() {
    let tree = TempTree::new(&[]);
    tree.write("hello.rs", "fn main() {}\n");
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.launchtest");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let settings = Settings { session_restore: false, ..Settings::default() };
    let window = super::main_window::MainWindow::new(&app, &settings);
    assert_eq!(window.tab_titles(), ["Untitled"]);
    window.open_file(&tree.path().join("hello.rs"));
    assert_eq!(window.tab_titles(), ["hello.rs"]);
    window.close();
}

/// The empty document a window starts with gives way to the first file
/// opened, but not once it has been used, nor beside other tabs.
fn check_blank_tab_replaced() {
    let tree = TempTree::new(&[]);
    tree.write("a.txt", "alpha\n");
    tree.write("b.txt", "beta\n");
    tree.write("c.txt", "gamma\n");
    let tabs = TabView::new(&Settings::default());
    let window = gtk4::Window::new();
    window.set_child(Some(&tabs));
    window.present();
    let titles = || tabs.editors().iter().map(|e| tabs.title_of(e)).collect::<Vec<_>>();

    tabs.add_new_file();
    tabs.open_file(&tree.path().join("a.txt"));
    assert_eq!(titles(), ["a.txt"]);
    // Its name is free again.
    tabs.add_new_file();
    assert_eq!(titles(), ["a.txt", "Untitled"]);
    // An empty document beside others stays.
    tabs.open_file(&tree.path().join("b.txt"));
    assert_eq!(titles(), ["a.txt", "Untitled", "b.txt"]);
    // Another untitled document beside it is numbered; once the first is
    // saved, a new one is plain "Untitled" again.
    tabs.add_new_file();
    assert_eq!(titles(), ["a.txt", "Untitled", "b.txt", "Untitled 2"]);
    let first = tabs.editors()[1].clone();
    tabs.save_editor(&first, &tree.path().join("article.md")).unwrap();
    tabs.add_new_file();
    assert_eq!(titles(), ["a.txt", "article.md", "b.txt", "Untitled 2", "Untitled"]);

    // Nor does one with text in it, alone or not.
    let lone = TabView::new(&Settings::default());
    window.set_child(Some(&lone));
    lone.add_new_file();
    type_at_end(&lone.current_editor().unwrap(), "notes\n");
    lone.open_file(&tree.path().join("c.txt"));
    assert_eq!(lone.editors().iter().map(|e| lone.title_of(e)).collect::<Vec<_>>(), ["Untitled", "c.txt"]);
    window.close();
}

/// The application's icon comes with the program: GTK finds it (and its
/// symbolic form) without its being installed, and windows carry it.
fn check_app_icon() {
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.icontest");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let theme = gtk4::IconTheme::for_display(&gtk4::gdk::Display::default().unwrap());
    for name in [crate::app::ICON_NAME, "com.indomitusgroup.indiedit-symbolic"] {
        assert!(theme.has_icon(name), "{name} is not found");
        let icon = theme.lookup_icon(name, &[], 64, 1, gtk4::TextDirection::Ltr, gtk4::IconLookupFlags::empty());
        assert_eq!(icon.icon_name().map(|p| p.to_string_lossy().to_string()).as_deref(), Some(name));
    }
    assert_eq!(gtk4::Window::default_icon_name().as_deref(), Some(crate::app::ICON_NAME));
}

/// Brackets and quotes close themselves as they are typed: in code, but not
/// as apostrophes, nor quotes in plain text and prose; only those chosen; and
/// a change of settings reaches documents already open.
fn check_closing_brackets() {
    use crate::editor::macros::type_text;
    let window = gtk4::Window::new();
    let editor = EditorView::new(&Settings::default());
    window.set_child(Some(&editor));
    window.present();
    let typing = |language: Option<&str>, text: &str| {
        editor.set_text("");
        match language {
            Some(id) => editor.set_language(id),
            None => editor.choose_language(None),
        }
        type_text(&editor, text);
        editor.text()
    };

    // Typed in full, closing ones are stepped over: the text comes out as typed.
    let code = "let s = \"hi\"; let c = 'x'; f(a[0], {b}); // don't";
    assert_eq!(typing(Some("rust"), code), code);
    // Typed as far as an opening one, its closing one follows.
    assert_eq!(typing(Some("rust"), "f("), "f()");
    assert_eq!(typing(Some("rust"), "let s = \""), "let s = \"\"");
    assert_eq!(typing(Some("rust"), "// don'"), "// don'", "an apostrophe");

    // Writing: quotes are left alone, brackets still close.
    let prose = "Don't say 'hello' (please) - it's \"fine\".";
    assert_eq!(typing(None, prose), prose);
    assert_eq!(typing(None, "say '"), "say '");
    assert_eq!(typing(Some("markdown"), "a \""), "a \"");
    assert_eq!(typing(None, "see ("), "see ()");

    // Only those chosen; and the change reaches the document now.
    let mut settings = Settings { auto_close_pairs: "([".into(), ..Settings::default() };
    editor.update_settings(&settings);
    assert_eq!(typing(Some("c"), "x = \""), "x = \"");
    assert_eq!(typing(Some("c"), "if (x) {"), "if (x) {");
    assert_eq!(typing(Some("c"), "a["), "a[]");
    // Quotes in prose too, when asked.
    settings.auto_close_pairs = crate::editor::brackets::DEFAULT_OPENERS.into();
    settings.auto_close_quotes_in_prose = true;
    editor.update_settings(&settings);
    assert_eq!(typing(None, "say '"), "say ''");
    assert_eq!(typing(None, "don'"), "don'", "still an apostrophe");
    // None at all.
    settings.auto_close_brackets = false;
    editor.update_settings(&settings);
    assert_eq!(typing(Some("rust"), "f("), "f(");

    // Typed over a selection, an opening one puts the pair around it, which
    // stays selected: another goes just around it too.
    editor.update_settings(&Settings::default());
    let buffer = editor.text_buffer().unwrap();
    let selected = || {
        let (a, b) = buffer.selection_bounds().expect("still selected");
        buffer.text(&a, &b, false).to_string()
    };
    // Selected from `from` (the end the cursor is at) to `to`.
    let select = |text: &str, from: i32, to: i32| {
        editor.set_text(text);
        buffer.select_range(&buffer.iter_at_offset(from), &buffer.iter_at_offset(to));
    };
    select("call word now", 9, 5);
    type_text(&editor, "[");
    assert_eq!(editor.text(), "call [word] now");
    assert_eq!(selected(), "word");
    type_text(&editor, "(");
    assert_eq!(editor.text(), "call [(word)] now");
    assert_eq!(selected(), "word");
    assert_eq!(buffer.cursor_position(), 11, "the cursor stays at the end");
    // Selected backwards, quotes too, in prose too; across lines.
    editor.choose_language(None);
    select("it is fine\nhere", 3, 10);
    type_text(&editor, "'");
    assert_eq!(editor.text(), "it 'is fine'\nhere");
    assert_eq!(selected(), "is fine");
    assert_eq!(buffer.cursor_position(), 4, "the cursor stays at the start");
    select("one\ntwo", 0, 7);
    type_text(&editor, "{");
    assert_eq!(editor.text(), "{one\ntwo}");
    // A closing one, or one not chosen, or with this turned off, replaces it.
    select("call word", 5, 9);
    type_text(&editor, "]");
    assert_eq!(editor.text(), "call ]");
    editor.update_settings(&Settings { auto_close_pairs: "(".into(), ..Settings::default() });
    select("call word", 5, 9);
    type_text(&editor, "[");
    assert_eq!(editor.text(), "call [");
    editor.update_settings(&Settings { auto_close_surround: false, ..Settings::default() });
    select("call word", 5, 9);
    type_text(&editor, "(");
    assert_eq!(editor.text(), "call (");
    window.close();
}

/// Snippets: a trigger and Tab, places to type, the selection kept, the
/// Insert Snippet list, new snippets, and the snippets file put to use when
/// saved.
fn check_snippets() {
    use crate::editor::snippet_view;
    use crate::ui::snippet_picker::SnippetPicker;
    let tree = TempTree::new(&[]);
    let file = tree.path().join("snippets.toml");
    snippet_view::use_library_path(file.clone());
    let window = gtk4::Window::new();
    window.set_default_size(700, 400);
    let editor = EditorView::new(&Settings::default());
    window.set_child(Some(&editor));
    window.present();
    let buffer = editor.text_buffer().unwrap();
    let selected = || {
        buffer.selection_bounds().map(|(a, b)| buffer.text(&a, &b, false).to_string()).unwrap_or_default()
    };
    let type_at_end = |text: &str| {
        buffer.insert(&mut buffer.end_iter(), text);
        buffer.place_cursor(&buffer.end_iter());
    };

    // A trigger, then Tab: the snippet, indented like its line, with its first
    // place to type selected.
    editor.set_text("int main() {\n");
    editor.set_language("c");
    type_at_end("    for");
    assert!(snippet_view::tab(&editor));
    assert_eq!(editor.text(), "int main() {\n    for (int i = 0; i < n; i++) {\n        \n    }");
    assert_eq!(selected(), "int i = 0");
    assert!(snippet_view::in_snippet(&editor));
    // While one is being filled in, Tab goes to its next place instead.
    buffer.delete_selection(true, true);
    buffer.insert_at_cursor("if");
    assert!(!snippet_view::tab(&editor));
    // Finished once the cursor leaves it.
    buffer.place_cursor(&buffer.start_iter());
    assert!(!snippet_view::in_snippet(&editor));
    // Not a trigger, or not this language's: Tab is left alone.
    editor.set_text("");
    type_at_end("forx");
    assert!(!snippet_view::tab(&editor));
    type_at_end(" def");
    assert!(!snippet_view::tab(&editor), "a Python trigger in C");
    // Every language's own.
    editor.set_text("");
    type_at_end("lorem");
    assert!(snippet_view::tab(&editor));
    assert!(editor.text().starts_with("Lorem ipsum"));

    // A place repeated elsewhere follows what is typed; a dollar sign that
    // is text stays.
    editor.set_text("");
    let mut at = buffer.end_iter();
    snippet_view::push(&editor, "<${1:div} class=\"\\$5\">$0</$1>", "", &mut at);
    assert_eq!(editor.text(), "<div class=\"$5\"></div>");
    assert_eq!(selected(), "div");
    buffer.delete_selection(true, true);
    buffer.insert_at_cursor("span");
    assert!(pump_until(|| editor.text() == "<span class=\"$5\"></span>", 2000), "{:?}", editor.text());
    buffer.place_cursor(&buffer.start_iter());

    // Completion offers the triggers that start with the word typed.
    let triggers = |language, word| -> Vec<String> {
        snippet_view::matching(Some(language), word).into_iter().map(|s| s.trigger).collect()
    };
    assert_eq!(triggers("rust", "te"), ["test", "tests"]);
    assert!(triggers("python", "d").contains(&"def".to_string()));
    assert!(triggers("c", "d").contains(&"date".to_string()));
    assert!(!triggers("c", "d").contains(&"def".to_string()));

    // The selection goes where the snippet says.
    editor.set_text("see the page");
    editor.set_language("html");
    let (mut start, end) = (buffer.start_iter(), buffer.end_iter());
    start.forward_chars(4);
    buffer.select_range(&start, &end);
    let picker = SnippetPicker::new(&window, &editor);
    picker.set_query("a");
    assert_eq!(picker.rows().first().map(String::as_str), Some("Link (a)"));
    picker.set_query("zzz");
    assert!(picker.rows().is_empty());
    picker.set_query("link");
    picker.choose(0);
    assert_eq!(editor.text(), "see <a href=\"https://\">the page</a>");
    assert_eq!(selected(), "https://");
    assert!(!picker.window().is_visible(), "the list closes once one is chosen");

    // A new snippet from text, taken literally (no places to type in "$x").
    snippet_view::add(snippet_view::from_text("Greeting", "hi", Some("sh"), "echo \"${USER:-you} costs $5\"\n"))
        .unwrap();
    assert!(std::fs::read_to_string(&file).unwrap().contains("Greeting"));
    let sh = EditorView::new(&Settings::default());
    sh.set_text("");
    sh.set_language("sh");
    let sh_buffer = sh.text_buffer().unwrap();
    sh_buffer.insert_at_cursor("hi");
    assert!(snippet_view::tab(&sh));
    assert_eq!(sh.text(), "echo \"${USER:-you} costs $5\"\n");

    // The snippets file: edited and saved, put to use; broken, reported, and
    // the snippets in use stay.
    let snippets_file = EditorView::new(&Settings::default());
    snippets_file.load_file(&file).unwrap();
    snippets_file.set_text(
        "[[snippet]]\nname = \"Signature\"\ntrigger = \"sig\"\nbody = \"-- \\n${1:Matt}\"\n",
    );
    snippets_file.save_file(&file).unwrap();
    assert_eq!(snippets_file.banner_text(), None);
    assert_eq!(snippet_view::library().snippets.len(), 1);
    editor.set_text("");
    type_at_end("sig");
    assert!(snippet_view::tab(&editor));
    assert_eq!(editor.text(), "-- \nMatt");
    snippets_file.set_text("[[snippet]\nname = ");
    snippets_file.save_file(&file).unwrap();
    assert!(snippets_file.banner_text().unwrap_or_default().contains("not put to use"));
    assert_eq!(snippet_view::library().snippets.len(), 1);

    // Turned off: Tab is just Tab.
    let mut settings = Settings::default();
    settings.snippets = false;
    editor.update_settings(&settings);
    editor.set_text("");
    type_at_end("sig");
    assert!(!snippet_view::tab(&editor));
    // So is it in Vim's Normal mode.
    editor.update_settings(&Settings::default());
    editor.set_vim_mode(true);
    assert!(!snippet_view::tab(&editor));
    editor.set_vim_mode(false);
    assert!(snippet_view::tab(&editor));
    window.destroy();
}

/// Spell checking: prose everywhere, code only in comments and strings,
/// never code spans; spellings to choose from, and words to add or ignore.
fn check_spelling() {
    use crate::editor::spell_view;
    if spell_view::installed().iter().all(|d| !d.language.starts_with("en")) {
        eprintln!("skipping the spelling checks: no English Hunspell dictionary installed");
        return;
    }
    let tree = TempTree::new(&[]);
    spell_view::use_personal_path(tree.path().join("dictionary.txt"));
    let mut settings = Settings::default();
    settings.spell_language = "en_US".into();
    let window = gtk4::Window::new();
    window.set_default_size(700, 400);
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    window.set_child(Some(&column));
    let open = |text: &str, language: Option<&str>| {
        let editor = EditorView::new(&settings);
        editor.set_vexpand(true);
        column.append(&editor);
        editor.set_text(text);
        if let Some(language) = language {
            editor.set_language(language);
        }
        let buffer = editor.text_buffer().unwrap();
        buffer.place_cursor(&buffer.end_iter());
        editor
    };
    let words = |editor: &EditorView| editor.spell_view().unwrap().misspelled();
    // A line far longer than any paragraph (data, minified code) isn't
    // checked: its hundreds of thousands of "words" froze the window.
    let huge = format!("Short lne.\n{}\n", "qwrtz ".repeat(50_000));
    let started = std::time::Instant::now();
    let long = open(&huge, None);
    pump(300);
    long.spell_view().unwrap().recheck();
    pump_until(|| !words(&long).is_empty(), 5000);
    assert!(started.elapsed() < Duration::from_secs(20), "checking a huge line took {:?}", started.elapsed());
    assert_eq!(words(&long), ["lne"], "the huge line was checked, or the short one wasn't");
    column.remove(&long);
    let prose = open("This sentense has a mistake.\nAnother lne here, see https://exmaple.org.\n", None);
    let code = open("// a commnet here\nint badnamee = 0; /* anothr */ char *s = \"strng\";\n", Some("c"));
    let markdown = open("Some wrods with `codde` inline.\n\n```\nblokc of code\n```\n", Some("markdown"));
    window.present();
    assert!(pump_until(|| words(&prose) == ["sentense", "lne"], 5000), "prose: {:?}", words(&prose));
    assert!(pump_until(|| words(&code) == ["commnet", "anothr", "strng"], 5000), "code: {:?}", words(&code));
    assert!(pump_until(|| words(&markdown) == ["wrods"], 5000), "markdown: {:?}", words(&markdown));

    // Right-click a misspelling: spellings to choose from.
    let spelling = prose.spell_view().unwrap();
    assert_eq!(spelling.right_click(7).as_deref(), Some("sentense"));
    assert!(spelling.suggestions("sentense").contains(&"sentence".to_string()));
    spelling.choose("replace", Some("sentence"));
    assert!(prose.text().starts_with("This sentence has"));
    assert!(pump_until(|| words(&prose) == ["lne"], 3000));
    assert_eq!(spelling.right_click(2), None, "not on a misspelling");

    // Ignore a word, everywhere, until indiEdit quits.
    let lne = prose.text().find("lne").unwrap() as i32 + 1;
    assert_eq!(spelling.right_click(lne).as_deref(), Some("lne"));
    spelling.choose("ignore", None);
    assert!(words(&prose).is_empty());
    assert!(!std::fs::read_to_string(tree.path().join("dictionary.txt")).unwrap_or_default().contains("lne"));
    // Add one to the dictionary file.
    let code_spelling = code.spell_view().unwrap();
    assert_eq!(code_spelling.right_click(6).as_deref(), Some("commnet"));
    code_spelling.choose("add", None);
    assert!(std::fs::read_to_string(tree.path().join("dictionary.txt")).unwrap().contains("commnet"));
    assert_eq!(words(&code), ["anothr", "strng"]);

    // As typing goes on, without a pause: a word is underlined as soon as
    // it is finished, and the word being typed only then.
    let buffer = prose.text_buffer().unwrap();
    buffer.place_cursor(&buffer.end_iter());
    let typed = |text: &str| {
        for c in text.chars() {
            buffer.insert_at_cursor(&c.to_string());
        }
    };
    let has = |word: &str| words(&prose).contains(&word.to_string());
    typed(" Thsi");
    assert!(!has("Thsi"), "still being typed");
    typed(" is");
    assert!(has("Thsi"), "underlined with the space after it: {:?}", words(&prose));
    typed(" wrnog");
    assert!(!has("wrnog"));
    // Moving off it underlines it at once too.
    let end = buffer.end_iter().offset();
    buffer.place_cursor(&buffer.start_iter());
    assert!(has("wrnog"), "underlined on moving off: {:?}", words(&prose));
    // Put right, its underline goes as it is.
    buffer.place_cursor(&buffer.end_iter());
    buffer.delete(&mut buffer.iter_at_offset(end - 3), &mut buffer.end_iter());
    typed("ong.");
    assert!(!has("wrnog") && !has("wrong"), "{:?}", words(&prose));
    // (As it was before.)
    buffer.delete(&mut buffer.iter_at_offset(end - " Thsi is wrnog".len() as i32), &mut buffer.end_iter());
    assert!(!has("Thsi"));

    // The word being typed is left alone until the cursor moves on.
    buffer.insert(&mut buffer.end_iter(), "typng");
    pump(700);
    assert!(!words(&prose).contains(&"typng".to_string()));
    buffer.place_cursor(&buffer.start_iter());
    assert!(pump_until(|| words(&prose).contains(&"typng".to_string()), 3000));

    // A word the cursor is only put in (as a click does) stays underlined.
    let typng = prose.text().find("typng").unwrap() as i32;
    buffer.place_cursor(&buffer.iter_at_offset(typng + 2));
    pump(700);
    assert!(words(&prose).contains(&"typng".to_string()), "{:?}", words(&prose));

    // The menu's spellings act on the word they were offered for, whatever
    // has happened since it opened.
    let view = prose.source_view().unwrap();
    let choices = spelling.menu_at(typng + 2);
    let (label, target) = choices.first().cloned().expect("spellings offered");
    assert_eq!(label, spelling.suggestions("typng")[0]);
    spelling.right_click(2);
    pump(700);
    view.activate_action("spell.replace", Some(&target)).unwrap();
    assert!(prose.text().ends_with(&label), "{:?}", prose.text());
    // Ignore, from the menu, carries its word too.
    buffer.insert(&mut buffer.end_iter(), " zorbl.");
    buffer.place_cursor(&buffer.start_iter());
    assert!(pump_until(|| words(&prose).contains(&"zorbl".to_string()), 3000));
    view.activate_action("spell.ignore", Some(&"zorbl".to_variant())).unwrap();
    assert!(pump_until(|| !words(&prose).contains(&"zorbl".to_string()), 3000));

    // Turned off, nothing is underlined.
    prose.set_spell_check(false);
    assert!(words(&prose).is_empty());
    assert!(!prose.spell_check());
    window.destroy();
}

/// Git: change bars that follow typing, going between changes, putting one
/// back, blame, and the sidebar's file status.
fn check_git() {
    use crate::editor::git;
    if std::process::Command::new("git").arg("--version").output().is_err() {
        eprintln!("skipping the Git checks: git is not installed");
        return;
    }
    let tree = TempTree::new(&[]);
    let root = tree.path().to_path_buf();
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&root)
            .args(["-c", "user.name=Tester", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
    };
    run(&["init", "-q", "-b", "main"]);
    tree.write("a.txt", "1\n2\n3\n4\n5\n6\n7\n8\n");
    tree.write("b.txt", "b\n");
    run(&["add", "."]);
    run(&["commit", "-q", "-m", "First"]);
    tree.write("b.txt", "b changed\n");
    tree.write("c.txt", "new\n");

    let window = gtk4::Window::new();
    let editor = EditorView::new(&Settings::default());
    window.set_child(Some(&editor));
    window.present();
    editor.load_file(&root.join("a.txt")).unwrap();
    let git_view = editor.git_view().unwrap();
    assert!(pump_until(|| git_view.bars_visible(), 5000), "the change bars did not appear");
    assert_eq!(git_view.bar_marks(), "         ", "nothing changed yet");
    assert_eq!(editor.git_committed_text().as_deref(), Some("1\n2\n3\n4\n5\n6\n7\n8\n"));
    let buffer = editor.text_buffer().unwrap();
    let replace_line = |line: i32, text: &str| {
        let mut start = buffer.iter_at_line(line).unwrap();
        let mut end = buffer.iter_at_line(line + 1).unwrap();
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut buffer.iter_at_line(line).unwrap(), text);
    };

    // The comparison runs on a thread of its own: the window doesn't wait
    // for a slow one, and one that finishes after the text changed again
    // (here, back as it was) is dropped.
    use crate::editor::git_view::DIFF_DELAY_MS;
    use std::sync::atomic::Ordering::Relaxed;
    DIFF_DELAY_MS.store(400, Relaxed);
    replace_line(2, "three\n");
    let started = std::time::Instant::now();
    git_view.recompute();
    assert!(started.elapsed() < std::time::Duration::from_millis(200), "the window waited for the comparison");
    DIFF_DELAY_MS.store(0, Relaxed);
    replace_line(2, "3\n");
    pump(900);
    assert_eq!(git_view.bar_marks(), "         ", "a late answer for the text before was shown");

    // A changed line, a removed one, and an added one, as typed.
    replace_line(1, "two\n");
    replace_line(4, "");
    buffer.insert(&mut buffer.end_iter(), "9\n");
    assert!(pump_until(|| git_view.bar_marks() == " ~  -  + ", 3000), "bars: {:?}", git_view.bar_marks());
    assert_eq!(editor.git_changes().len(), 3);

    // Next and previous change go round.
    let line = || editor.cursor_position().0 - 1;
    buffer.place_cursor(&buffer.start_iter());
    let mut visited = Vec::new();
    for _ in 0..4 {
        assert!(editor.git_step(true));
        visited.push(line());
    }
    assert_eq!(visited, [1, 4, 7, 1]);
    assert!(editor.git_step(false));
    assert_eq!(line(), 7, "back from the first goes round to the last");

    // Putting the removed line back, in one undoable step.
    buffer.place_cursor(&buffer.iter_at_line(4).unwrap());
    assert!(editor.git_revert_at_cursor());
    assert_eq!(editor.text(), "1\ntwo\n3\n4\n5\n6\n7\n8\n9\n");
    assert!(pump_until(|| git_view.bar_marks() == " ~      + ", 3000), "bars: {:?}", git_view.bar_marks());
    buffer.undo();
    assert_eq!(editor.text(), "1\ntwo\n3\n4\n6\n7\n8\n9\n");
    buffer.place_cursor(&buffer.iter_at_line(0).unwrap());
    assert!(!editor.git_revert_at_cursor(), "not on a change");
    // Reverting a line typed a moment ago, before the bars catch up, finds
    // it: the change is compared afresh, not taken from the bars.
    replace_line(5, "seven\n");
    buffer.place_cursor(&buffer.iter_at_line(5).unwrap());
    assert!(editor.git_revert_at_cursor(), "the change just typed was not found");
    assert_eq!(editor.text(), "1\ntwo\n3\n4\n6\n7\n8\n9\n");

    // Blame, of the text as it is now.
    editor.set_git_blame(true);
    assert!(pump_until(|| git_view.blame_lines().len() == 8, 5000), "no blame");
    let blame = git_view.blame_lines();
    assert_eq!((blame[0].author.as_str(), blame[0].summary.as_str()), ("Tester", "First"));
    assert!(blame[0].committed() && !blame[1].committed() && !blame[7].committed());
    editor.set_git_blame(false);
    assert!(git_view.blame_lines().is_empty());

    // Turned off in Preferences, the bars go.
    let mut settings = Settings::default();
    settings.git_changes = false;
    editor.update_settings(&settings);
    assert!(pump_until(|| !git_view.bars_visible(), 3000));
    settings.git_changes = true;
    editor.update_settings(&settings);
    assert!(pump_until(|| git_view.bars_visible(), 3000));

    // A file outside any checkout has no bars.
    let outside = TempTree::new(&[]);
    outside.write("x.txt", "x\n");
    if git::repo_root(outside.path()).is_none() {
        let other = EditorView::new(&Settings::default());
        other.load_file(&outside.path().join("x.txt")).unwrap();
        pump(300);
        assert!(other.git_committed_text().is_none());
        assert!(!other.git_view().unwrap().bars_visible());
    }

    // The sidebar marks changed and new files.
    let sidebar = Sidebar::new();
    window.set_child(Some(&sidebar));
    sidebar.set_root_path(&root);
    pump(300);
    sidebar.set_git_status(git::status(&root));
    assert_eq!(sidebar.shown_status(&root.join("b.txt")), Some(("M".into(), true)));
    assert_eq!(sidebar.shown_status(&root.join("c.txt")), Some(("U".into(), true)));
    assert_eq!(sidebar.shown_status(&root.join("a.txt")), Some(("".into(), false)), "unchanged on disk");
    sidebar.set_git_status(None);
    assert_eq!(sidebar.shown_status(&root.join("b.txt")), Some(("".into(), false)));
    window.destroy();
}

/// An editor is freed once nothing holds it, as when its tab closes, so a
/// closed document's text does not stay in memory.
fn check_closed_editors_are_freed() {
    let tree = TempTree::new(&[]);
    tree.write("a.txt", "alpha\n");
    let editor = EditorView::new(&Settings::default());
    editor.load_file(&tree.path().join("a.txt")).unwrap();
    let weak = editor.downgrade();
    drop(editor);
    pump(50);
    assert!(weak.upgrade().is_none(), "an editor no one holds is not freed");

    let tabs = TabView::new(&Settings::default());
    let window = gtk4::Window::new();
    window.set_child(Some(&tabs));
    window.present();
    tabs.open_file(&tree.path().join("a.txt"));
    let weak = tabs.current_editor().unwrap().downgrade();
    pump(100);
    tabs.close_editor(&weak.upgrade().unwrap(), true);
    pump(100);
    assert!(weak.upgrade().is_none(), "a closed tab's editor is not freed");
    window.destroy();
}

/// Replace All changes closed files on disk (keeping their line endings),
/// open documents in the editor (undoably, leaving their files alone), and
/// leaves alone files it could not write back exactly.
fn check_replace_in_files() {
    let tree = TempTree::new(&[]);
    tree.write("closed.txt", "old one\nkeep\nold two old\n");
    std::fs::write(tree.path().join("crlf.txt"), b"old\r\nx\r\n").unwrap();
    std::fs::write(tree.path().join("mixed.txt"), b"old\r\nold\n").unwrap();
    tree.write("open.txt", "old in editor\n");
    let open_path = tree.path().join("open.txt");

    let editor = EditorView::new(&Settings::default());
    editor.load_file(&open_path).unwrap();
    type_at_end(&editor, "unsaved old\n");

    let root = tree.path().to_path_buf();
    let (open_editor, open_file) = (editor.clone(), open_path.clone());
    let dialog = SearchDialog::new(
        &gtk4::Box::new(gtk4::Orientation::Vertical, 0),
        move || root.clone(),
        |_, _| {},
        move |path| (path == open_file).then(|| open_editor.clone()),
    );
    let ui = dialog.ui();
    dialog.present();
    let search = |query: &str| {
        ui.search_entry.set_text(query);
        ui.search_btn.emit_clicked();
        assert!(pump_until(|| !ui.is_searching(), 5000), "search did not finish");
        // The search field reports its text a moment after it is set, here
        // after the search for that text: that doesn't make it stale.
        pump(400);
        assert!(ui.store.n_items() == 0 || ui.replace_btn.is_sensitive(), "a finished search was taken for stale");
    };

    // Replace All needs a finished search, and one matching the settings.
    assert!(!ui.replace_btn.is_sensitive());
    search("old");
    assert!(ui.replace_btn.is_sensitive());
    // Searching again, the same: the last results don't stand meanwhile.
    ui.search_btn.emit_clicked();
    assert!(!ui.replace_btn.is_sensitive(), "the last search's results stood while the next ran");
    assert!(pump_until(|| !ui.is_searching(), 5000));
    assert!(ui.replace_btn.is_sensitive());
    ui.search_entry.set_text("older");
    pump(400); // the search field reports changes after a pause
    assert!(!ui.replace_btn.is_sensitive(), "a changed search should disable Replace All");
    // The filter changed while a search ran: when it finishes, its results
    // (found before the change) don't enable Replace All.
    ui.search_entry.set_text("old");
    ui.search_btn.emit_clicked();
    ui.filter_entry.set_text("*.rs");
    assert!(pump_until(|| !ui.is_searching(), 5000), "search did not finish");
    assert!(ui.store.n_items() > 0, "its results still show");
    assert!(!ui.replace_btn.is_sensitive(), "a search from before the change enabled Replace All");
    ui.replace_all();
    pump(200);
    assert!(!ui.is_replacing());
    assert_eq!(read(&tree.path().join("closed.txt")), "old one\nkeep\nold two old\n", "the filter leaves it out");
    ui.filter_entry.set_text("");
    search("old");

    ui.replace_entry.set_text("new");
    ui.replace_all();
    assert!(pump_until(|| !ui.is_replacing(), 5000), "replacing did not finish");

    assert_eq!(read(&tree.path().join("closed.txt")), "new one\nkeep\nnew two new\n");
    assert_eq!(read_bytes(&tree.path().join("crlf.txt")), b"new\r\nx\r\n");
    assert_eq!(read_bytes(&tree.path().join("mixed.txt")), b"old\r\nold\n", "mixed file was changed");
    // The open document changed in the editor; its file did not.
    assert_eq!(editor.text(), "new in editor\nunsaved new\n");
    assert_eq!(read(&open_path), "old in editor\n");
    let status = ui.status_label.text();
    assert_eq!(status, "Replaced 6 matches in 3 files. Left 1 file alone: mixed.txt.");
    assert!(ui.status_label.tooltip_text().unwrap().contains("mixes line endings"));
    assert_eq!(ui.store.n_items(), 0, "stale results should be cleared");
    assert!(!ui.replace_btn.is_sensitive());
    editor.undo();
    assert_eq!(editor.text(), "old in editor\nunsaved old\n", "Undo should reverse it in one step");

    // In a regular-expression search, the replacement can use groups.
    tree.write("emails.txt", "ada@example\n");
    ui.regex_check.set_active(true);
    search(r"(\w+)@(\w+)");
    ui.replace_entry.set_text("$2: $1");
    ui.replace_all();
    assert!(pump_until(|| !ui.is_replacing(), 5000));
    assert_eq!(read(&tree.path().join("emails.txt")), "example: ada\n");
    ui.regex_check.set_active(false);
    dialog.window().close();
}

/// The Build tab runs a command, finds the problems in its output that name
/// real files, opens them in turn, and can be stopped.
fn check_build_output() {
    use super::build_panel::BuildOutput;
    use crate::editor::build::Severity;

    let tree = TempTree::new(&[]);
    tree.write("src/a.c", "int main(void) {\n    return y;\n}\n");
    let output = BuildOutput::new();
    let opened: Rc<RefCell<Vec<(PathBuf, u32, Option<u32>)>>> = Rc::default();
    let log = opened.clone();
    output.connect_open(move |path, line, column| log.borrow_mut().push((path.to_path_buf(), line, column)));
    let finished = Rc::new(std::cell::Cell::new(0));
    let count = finished.clone();
    output.connect_finished(move || count.set(count.get() + 1));

    // Output naming one real file and one that does not exist.
    let command = "echo 'src/a.c:2:12: error: y undeclared'; \
                   echo 'gone.c:1:1: error: not here'; \
                   echo 'src/a.c:1:5: warning: odd' >&2; exit 2";
    output.start(&crate::execution::Target::Host, command, tree.path()).unwrap();
    assert!(output.is_running());
    assert!(pump_until(|| !output.is_running(), 5000), "build did not finish");
    assert_eq!(finished.get(), 1);
    let found = output.found();
    assert_eq!(found.len(), 2, "the missing file's line is not a link");
    assert_eq!(found[0].diagnostic.severity, Severity::Error);
    assert_eq!(found[0].file, tree.path().join("src/a.c"));
    let status = output.status.text();
    assert!(status.starts_with("Build failed (exit code 2) after "), "{status}");
    assert!(status.ends_with(" s: 1 error, 1 warning. Click one to open it, or press F8."), "{status}");

    // Next and previous step through them, wrapping, opening each.
    assert!(output.step(true));
    assert!(output.step(true));
    assert!(output.step(true));
    assert!(output.step(false));
    let lines: Vec<u32> = opened.borrow().iter().map(|(_, line, _)| *line).collect();
    assert_eq!(lines, vec![2, 1, 2, 1]);
    assert_eq!(opened.borrow()[0], (tree.path().join("src/a.c"), 2, Some(12)));
    assert!(output.status.text().starts_with("Warning 2 of 2"), "{}", output.status.text());

    // A new build replaces the output; Stop ends a long one.
    output.start(&crate::execution::Target::Host, "echo working; sleep 30", tree.path()).unwrap();
    assert!(output.found().is_empty());
    pump(200);
    output.stop();
    assert!(pump_until(|| !output.is_running(), 3000), "stopped build did not end");
    assert_eq!(output.status.text(), "Build stopped.");
    assert!(!output.stop_button.is_sensitive());
}

/// Run opens a terminal tab for the program and notices when it ends.
fn check_run_tab() {
    let tree = TempTree::new(&[]);
    let panel = super::terminal::TerminalPanel::new();
    let window = gtk4::Window::new();
    window.set_default_size(600, 300);
    window.set_child(Some(&panel));
    window.present();

    panel.run_program(&crate::execution::Target::Host, "printf 'ready\\n'; read line; exit 4", tree.path());
    assert!(pump_until(|| panel.program_running(), 3000), "program did not start");
    let terminal = panel.run_terminal().expect("run terminal");
    // It waits for input typed into the tab.
    pump(200);
    assert!(panel.program_running());
    vte4::prelude::TerminalExt::feed_child(&terminal, b"go\n");
    assert!(pump_until(|| !panel.program_running(), 3000), "program did not finish");

    // Running again replaces the tab's program; Stop ends it.
    panel.run_program(&crate::execution::Target::Host, "sleep 30", tree.path());
    assert!(pump_until(|| panel.program_running(), 3000));
    panel.stop_program();
    assert!(!panel.program_running());

    // Commands run with /bin/sh, whose quoting indiEdit writes, whatever
    // the user's own shell. The command shown above the output cannot
    // erase itself: its control characters are shown, not obeyed.
    let sh = crate::execution::host::command("readlink", std::path::Path::new("/"), &[]).args(["-f", "/bin/sh"]).output().unwrap();
    let sh = String::from_utf8(sh.stdout).unwrap().trim().to_string();
    panel.run_program(&crate::execution::Target::Host, "readlink /proc/$$/exe # \x1b[2K\rFAKE", tree.path());
    assert!(pump_until(|| !panel.program_running(), 3000), "program did not finish");
    let terminal = panel.run_terminal().expect("run terminal");
    let clipboard = gtk4::prelude::WidgetExt::clipboard(&terminal);
    let shown = std::cell::RefCell::new(String::new());
    pump_until(
        || {
            vte4::prelude::TerminalExt::select_all(&terminal);
            vte4::prelude::TerminalExt::copy_clipboard_format(&terminal, vte4::Format::Text);
            let text = glib::MainContext::default().block_on(clipboard.read_text_future()).unwrap().unwrap();
            shown.replace(text.to_string()).contains("Finished.") || text.contains("Finished.")
        },
        3000,
    );
    let shown = shown.into_inner();
    assert!(shown.contains("$ readlink /proc/$$/exe # ^[[2K^MFAKE"), "{shown:?}");
    assert!(shown.contains(&format!("\n{sh}\n")), "not run by {sh}: {shown:?}");
    window.close();
}

/// Build problems appear as gutter marks with their messages, follow edits,
/// and are cleared when the file is reloaded.
fn check_build_marks() {
    use crate::editor::build::Severity;

    let tree = TempTree::new(&[]);
    tree.write("m.c", "a\nb\nc\nd\n");
    let editor = EditorView::new(&Settings::default());
    editor.load_file(&tree.path().join("m.c")).unwrap();
    editor.show_build_problems(&[
        (2, Severity::Error, "bad b".into()),
        (4, Severity::Warning, "odd d".into()),
        (99, Severity::Note, "past the end".into()),
    ]);
    assert_eq!(
        editor.build_problem_lines(),
        vec![(2, "bad b".into()), (4, "odd d".into()), (5, "past the end".into())]
    );
    // Marks move with the text.
    let buffer = editor.source_view().unwrap().buffer();
    buffer.insert(&mut buffer.start_iter(), "new\n");
    assert_eq!(editor.build_problem_lines()[0], (3, "bad b".into()));
    // Going to a problem places the cursor at its column, within the line.
    editor.goto_position(3, Some(2));
    assert_eq!(editor.cursor_position(), (3, 2));
    editor.goto_position(3, Some(80));
    assert_eq!(editor.cursor_position(), (3, 2), "clamped to the end of the line");
    // A reload clears them: they described the old text.
    editor.reload().unwrap();
    assert!(editor.build_problem_lines().is_empty());
}

/// Vi mode attaches GtkSourceView's Vim emulation with its command bar,
/// passes file commands such as `:wq` to the application, and has Vim's Ctrl
/// keys take priority over menu shortcuts only while it is on.
fn check_vim_mode() {
    use crate::editor::vim::VimCommand;
    use gtk4::prelude::GtkApplicationExt;

    let mut settings = Settings::default();
    settings.vim_mode = true;
    let editor = EditorView::new(&settings);
    assert!(editor.vim_mode());
    assert!(editor.vim_bar_text().is_some(), "the Vim bar should show");

    let received: Rc<RefCell<Vec<VimCommand>>> = Rc::default();
    let log = received.clone();
    editor.connect_vim_command(move |_, command| {
        log.borrow_mut().push(command);
        true
    });
    assert!(editor.run_vim_command(":wq"));
    assert!(editor.run_vim_command(":e! notes.txt"));
    // Editing commands stay with the Vim emulation.
    assert!(!editor.run_vim_command(":s/a/b/"));
    assert_eq!(
        *received.borrow(),
        vec![VimCommand::WriteQuit, VimCommand::Edit { path: Some("notes.txt".into()), force: true }]
    );

    settings.vim_mode = false;
    editor.update_settings(&settings);
    assert!(!editor.vim_mode());
    assert_eq!(editor.vim_bar_text(), None);
    assert!(!editor.run_vim_command(":wq"));

    // While vi mode is on, menu shortcuts on Vim's Ctrl keys are suspended.
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.widgettest");
    let accels = |action: &str| app.accels_for_action(action).iter().map(|a| a.to_string()).collect::<Vec<_>>();
    assert_eq!(accels("win.duplicate-line"), vec!["<Control>d"]);
    app.set_vim_keys(true);
    for action in ["win.duplicate-line", "win.find", "win.paste", "win.open-file", "win.unindent"] {
        assert!(accels(action).is_empty(), "{action} should give its key to Vim");
    }
    assert_eq!(accels("win.save-file"), vec!["<Control>s"], "other shortcuts stay");
    assert_eq!(accels("win.zoom-in").len(), 2);
    app.set_vim_keys(false);
    assert_eq!(accels("win.duplicate-line"), vec!["<Control>d"]);
    assert_eq!(accels("win.unindent"), vec!["<Control>bracketleft"]);
}

pub(super) fn line_text(editor: &EditorView, line: i32) -> String {
    let buffer = editor.source_view().unwrap().buffer();
    let start = buffer.iter_at_line(line).unwrap();
    let mut end = start;
    end.forward_to_line_end();
    buffer.text(&start, &end, true).to_string()
}

/// Each file is indented the way it already is, `.editorconfig` settings win
/// over that, and a choice in the Document menu wins over both.
fn check_indentation() {
    use sourceview5::prelude::*;

    let tree = TempTree::new(&[]);
    // Keep the search for .editorconfig files inside the test directory.
    tree.write(".editorconfig", "root = true\n");
    let open = |name: &str, content: &str, settings: &Settings| {
        tree.write(name, content);
        let editor = EditorView::new(settings);
        editor.load_file(&tree.path().join(name)).unwrap();
        editor
    };
    let mut settings = Settings::default(); // four spaces

    // A file indented by two spaces is edited with two, not the preferred four.
    let js = open("two.js", "function f() {\n  return 1;\n}\n", &settings);
    assert_eq!(js.indentation(), (false, 2));
    js.goto_line(2);
    js.indent();
    assert_eq!(line_text(&js, 1), "    return 1;");
    let status = super::statusbar::StatusBar::new();
    status.update_from_editor(&js);
    assert_eq!(status.indent_text(), "Spaces: 2");

    // A file indented with tabs keeps tabs.
    let make = open("Makefile", "all:\n\tcc main.c\n", &settings);
    assert_eq!(make.indentation(), (true, 4));
    make.goto_line(2);
    make.unindent();
    assert_eq!(line_text(&make, 1), "cc main.c");

    // Changing preferences leaves a file's own indentation alone, but the
    // tab width preference still sets how wide its tabs show.
    settings.tab_width = 8;
    js.update_settings(&settings);
    make.update_settings(&settings);
    assert_eq!(js.indentation(), (false, 2));
    assert_eq!(make.indentation(), (true, 8));
    // With detection turned off, the preferences apply.
    settings.detect_indentation = false;
    js.update_settings(&settings);
    assert_eq!(js.indentation(), (false, 8));
    settings = Settings::default();
    js.update_settings(&settings);

    // A choice from the Document menu wins, and outlasts preference changes.
    js.choose_indent_style(true);
    js.choose_indent_columns(3);
    assert_eq!(js.indentation(), (true, 3));
    js.update_settings(&settings);
    assert_eq!(js.indentation(), (true, 3));

    // .editorconfig settings beat what the file's content suggests.
    tree.write(
        "proj/.editorconfig",
        "root = true\n[*]\nindent_style = tab\ntab_width = 3\nmax_line_length = 72\n\
         trim_trailing_whitespace = true\ninsert_final_newline = true\n[*.bat]\nend_of_line = crlf\n",
    );
    let py = open("proj/spaces.py", "def f():\n    pass\n", &settings);
    assert_eq!(py.indentation(), (true, 3));
    let view = py.source_view().unwrap();
    assert!(view.shows_right_margin());
    assert_eq!(view.right_margin_position(), 72);

    // Saving trims trailing whitespace and ends the file with a line break,
    // as asked, in one undoable step.
    py.set_text("keep  \nthis\t\nend");
    py.save_file(&tree.path().join("proj/spaces.py")).unwrap();
    assert_eq!(read(&tree.path().join("proj/spaces.py")), "keep\nthis\nend\n");
    py.undo();
    assert_eq!(py.text(), "keep  \nthis\t\nend");

    // A new document saved there takes the line ending it asks for...
    let draft = EditorView::new(&settings);
    draft.set_text("echo hi\nexit\n");
    draft.save_file(&tree.path().join("proj/run.bat")).unwrap();
    assert_eq!(read_bytes(&tree.path().join("proj/run.bat")), b"echo hi\r\nexit\r\n");
    // ...as does an empty file, but an existing file keeps its own.
    let empty = open("proj/empty.bat", "", &settings);
    assert_eq!(empty.format().line_ending, crate::editor::codec::LineEnding::CrLf);
    let unix = open("proj/unix.bat", "echo hi\n", &settings);
    assert_eq!(unix.format().line_ending, crate::editor::codec::LineEnding::Lf);

    // Turning .editorconfig support off restores the file's own indentation.
    let mut no_ec = Settings::default();
    no_ec.use_editorconfig = false;
    py.update_settings(&no_ec);
    let reopened = open("proj/four.py", "def f():\n    pass\n", &no_ec);
    assert_eq!(reopened.indentation(), (false, 4));
}

/// Export `editor` to a PDF in `dir`, returning how many pages were drawn.
fn print_to_pdf(editor: &EditorView, dir: &std::path::Path, title: &str) -> i32 {
    let pdf = dir.join(format!("{title}.pdf"));
    let operation = editor.print_operation(title, &Settings::default());
    operation.set_export_filename(&pdf);
    let pages = Rc::new(std::cell::Cell::new(0));
    let counter = pages.clone();
    operation.connect_draw_page(move |_, _, _| counter.set(counter.get() + 1));
    let result = operation
        .run(gtk4::PrintOperationAction::Export, None::<&gtk4::Window>)
        .expect("export to PDF");
    assert_eq!(result, gtk4::PrintOperationResult::Apply);
    assert!(read_bytes(&pdf).starts_with(b"%PDF"), "no PDF written");
    pages.get()
}

/// Printing wraps long lines onto further pages instead of cutting them off.
/// (The old printer sliced long lines by bytes, which also crashed on a
/// line whose cut fell inside a character such as "é".)
fn check_printing() {
    let tree = TempTree::new(&[]);
    let long_line = format!("let menu = \"{}\";\n", "caf\u{e9} cr\u{e8}me ".repeat(1500));
    tree.write("menu.rs", &format!("fn main() {{\n{long_line}}}\n"));
    let editor = EditorView::new(&Settings::default());
    editor.load_file(&tree.path().join("menu.rs")).unwrap();

    let pages = print_to_pdf(&editor, tree.path(), "menu");
    assert!(pages > 1, "a 16,000-character line should wrap across pages, got {pages} page(s)");

    // A short document is a single page.
    let short = EditorView::new(&Settings::default());
    short.set_text("one line\n");
    assert_eq!(print_to_pdf(&short, tree.path(), "short"), 1);
}

/// Bookmarks toggle, follow their lines through edits, wrap around when
/// navigating, and survive whole-document rewrites and reloads.
fn check_bookmarks() {
    use sourceview5::prelude::*;

    let tree = TempTree::new(&[]);
    let text: String = (1..=10).map(|i| format!("line {i}\n")).collect();
    tree.write("marks.txt", &text);
    let path = tree.path().join("marks.txt");
    let editor = EditorView::new(&Settings::default());
    editor.load_file(&path).unwrap();
    let window = gtk4::Window::new();
    window.set_default_size(500, 300);
    window.set_child(Some(&editor));
    window.present();
    pump(200);
    let view = editor.source_view().unwrap();
    let buffer = view.buffer();
    assert!(view.shows_line_marks(), "the gutter should show bookmarks");

    // Toggling adds a bookmark on the cursor's line, and removes it again.
    editor.goto_line(3);
    editor.toggle_bookmark();
    editor.goto_line(7);
    editor.toggle_bookmark();
    assert_eq!(editor.bookmarked_lines(), vec![2, 6]);
    editor.toggle_bookmark();
    assert_eq!(editor.bookmarked_lines(), vec![2]);
    editor.toggle_bookmark();

    // Clicking the gutter toggles too.
    let line9 = buffer.iter_at_line(8).unwrap();
    view.emit_by_name::<()>(
        "line-mark-activated",
        &[&line9, &1u32, &gtk4::gdk::ModifierType::empty(), &1i32],
    );
    assert_eq!(editor.bookmarked_lines(), vec![2, 6, 8]);

    // Next and previous wrap around the document.
    editor.goto_line(1);
    let mut visited = Vec::new();
    for _ in 0..4 {
        assert!(editor.goto_bookmark(true));
        visited.push(editor.cursor_position().0);
    }
    assert_eq!(visited, vec![3, 7, 9, 3]);
    assert!(editor.goto_bookmark(false));
    assert_eq!(editor.cursor_position().0, 9, "previous from the first wraps to the last");

    // A bookmark stays with its text: a line inserted above, or a new line
    // started at the very beginning of the bookmarked line, pushes it down.
    buffer.insert(&mut buffer.start_iter(), "new first line\n");
    assert_eq!(editor.bookmarked_lines(), vec![3, 7, 9]);
    let mut start_of_line4 = buffer.iter_at_line(3).unwrap();
    buffer.insert(&mut start_of_line4, "\n");
    assert_eq!(editor.bookmarked_lines(), vec![4, 8, 10]);
    let line5 = buffer.iter_at_line(4).unwrap();
    let mut end5 = line5;
    end5.forward_to_line_end();
    assert_eq!(buffer.text(&line5, &end5, false), "line 3");

    // Rewriting the whole document (a Text menu command) keeps line numbers.
    editor.apply_transform(true, |t| t.to_uppercase());
    assert_eq!(editor.bookmarked_lines(), vec![4, 8, 10]);

    // So does reloading the file; bookmarks past its new end move to the
    // last line.
    editor.reload().unwrap();
    assert_eq!(editor.bookmarked_lines(), vec![4, 8, 10]);
    tree.write("marks.txt", "a\nb\nc\nd\ne\n");
    editor.reload().unwrap();
    assert_eq!(editor.bookmarked_lines(), vec![4, 5]);

    editor.clear_bookmarks();
    assert!(editor.bookmarked_lines().is_empty());
    assert!(!editor.goto_bookmark(true));
    window.close();
}

/// Word completion is on by default, and the preference attaches and detaches
/// the provider exactly once each way. (That the provider then completes
/// words across documents was checked by hand: GtkSourceView indexes words
/// five seconds after a change, too slow for this suite.)
fn check_word_completion() {
    use sourceview5::prelude::*;

    let editor = EditorView::new(&Settings::default());
    let completion = editor.source_view().unwrap().completion();
    let attached = Rc::new(std::cell::Cell::new(1)); // attached at construction
    let counter = attached.clone();
    completion.connect_provider_added(move |_, _| counter.set(counter.get() + 1));
    let counter = attached.clone();
    completion.connect_provider_removed(move |_, _| counter.set(counter.get() - 1));

    editor.set_word_completion(false);
    editor.set_word_completion(false);
    assert_eq!(attached.get(), 0);
    editor.set_word_completion(true);
    editor.set_word_completion(true);
    assert_eq!(attached.get(), 1);

    let mut settings = Settings::default();
    settings.word_completion = false;
    editor.update_settings(&settings);
    assert_eq!(attached.get(), 0, "turning the preference off should detach the provider");
}

/// Press the notice button labelled `label`.
fn press(editor: &EditorView, label: &str) {
    let buttons = editor.banner_buttons();
    let button = buttons
        .iter()
        .find(|b| b.label().as_deref() == Some(label))
        .unwrap_or_else(|| panic!("no {label:?} button in the notice"));
    button.emit_clicked();
}

/// Other programs change, delete, and restore an open file. Documents without
/// unsaved changes follow along; ones with them are never overwritten unasked.
fn check_disk_changes() {
    use crate::editor::codec::LineEnding;

    let tree = TempTree::new(&[]);
    tree.write("watched.txt", "first\n");
    let path = tree.path().join("watched.txt");

    let tabs = TabView::new(&Settings::default());
    let window = gtk4::Window::new();
    window.set_default_size(600, 400);
    window.set_child(Some(&tabs));
    window.present();
    tabs.open_file(&path);
    let editor = tabs.current_editor().expect("watched.txt open");
    let wait = |done: &dyn Fn() -> bool, what: &str| assert!(pump_until(done, 3000), "{what}");
    let notice = || editor.banner_text().unwrap_or_default();

    // Another program rewrites the file: a document without unsaved changes
    // shows the new version straight away.
    tree.write("watched.txt", "second version\n");
    wait(&|| editor.text() == "second version\n", "unmodified document did not reload");
    assert!(!editor.is_modified());
    assert_eq!(editor.banner_text(), None);

    // A new timestamp on the same contents (touch) is not a change.
    type_at_end(&editor, "mine\n");
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(10))
        .unwrap();
    pump(400);
    assert_eq!(editor.banner_text(), None);
    assert!(!editor.changed_on_disk());

    // With unsaved changes, the document is left alone and the user is told.
    tree.write("watched.txt", "third version, theirs\n");
    wait(&|| notice().contains("changed by another program"), "no notice of the outside change");
    assert_eq!(editor.text(), "second version\nmine\n");
    assert!(editor.changed_on_disk());
    // Auto-save does not overwrite the other program's change.
    assert_eq!(tabs.auto_save(), 0);
    assert_eq!(read(&path), "third version, theirs\n");

    // Keep Mine: the next save overwrites without asking.
    press(&editor, "Keep Mine");
    assert_eq!(editor.banner_text(), None);
    assert!(!editor.changed_on_disk());
    assert_eq!(tabs.auto_save(), 1);
    assert_eq!(read(&path), "second version\nmine\n");
    // The editor's own save is not mistaken for an outside change.
    pump(400);
    assert_eq!(editor.banner_text(), None);
    assert!(!editor.is_modified());

    // Reload shows their version, line endings and all; Undo brings ours back.
    type_at_end(&editor, "more mine\n");
    tree.write("watched.txt", "fourth, from elsewhere\r\n");
    wait(&|| notice().contains("changed by another program"), "no notice of the second change");
    press(&editor, "Reload");
    assert_eq!(editor.text(), "fourth, from elsewhere\n");
    assert_eq!(editor.format().line_ending, LineEnding::CrLf);
    assert!(!editor.is_modified());
    assert_eq!(editor.banner_text(), None);
    editor.undo();
    assert_eq!(editor.text(), "second version\nmine\nmore mine\n");
    assert!(editor.is_modified());
    editor.reload().unwrap();
    assert!(!editor.is_modified());

    // A deleted file leaves the document unsaved, so closing asks about it.
    // When the file comes back unchanged, all is as before.
    std::fs::remove_file(&path).unwrap();
    wait(&|| notice().contains("deleted or moved"), "no notice of the deletion");
    assert!(editor.is_modified());
    assert_eq!(tabs.unsaved_editors(), vec![editor.clone()]);
    std::fs::write(&path, "fourth, from elsewhere\r\n").unwrap();
    wait(&|| editor.banner_text().is_none(), "notice stayed after the file came back");
    assert!(!editor.is_modified());

    // Deleted, then back with new contents (a branch switch, say): reloads.
    std::fs::remove_file(&path).unwrap();
    wait(&|| notice().contains("deleted or moved"), "no notice of the second deletion");
    tree.write("watched.txt", "fifth, on another branch\n");
    wait(&|| editor.text() == "fifth, on another branch\n", "did not reload the recreated file");
    assert!(!editor.is_modified());
    assert_eq!(editor.banner_text(), None);

    // A check needs no monitor event, as when the window regains focus.
    tree.write("watched.txt", "sixth, checked directly\n");
    editor.check_disk();
    assert_eq!(editor.text(), "sixth, checked directly\n");
    window.close();
}

fn read_bytes(path: &std::path::Path) -> Vec<u8> {
    std::fs::read(path).expect("read file")
}

/// Files keep their encoding and line endings through an edit and a save, and
/// files that cannot be kept exactly say so before anything is overwritten.
fn check_file_formats() {
    use crate::editor::codec::{encoding_choice, LineEnding};
    use std::os::unix::fs::PermissionsExt;

    let tree = TempTree::new(&[]);
    let open = |name: &str, bytes: &[u8]| {
        let path = tree.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let editor = EditorView::new(&Settings::default());
        editor.load_file(&path).map(|()| (editor, path))
    };

    // A Latin-1 file opens (it used to fail as invalid UTF-8), and saving an
    // edit writes Latin-1 again.
    let (latin, path) = open("latin.txt", b"Caf\xe9\n").expect("Latin-1 file opens");
    assert_eq!(latin.text(), "Caf\u{e9}\n");
    assert_eq!(latin.format().encoding_label(), "Windows-1252");
    assert_eq!(latin.banner_text(), None);
    type_at_end(&latin, "cr\u{e8}me\n");
    latin.save_file(&path).unwrap();
    assert_eq!(read_bytes(&path), b"Caf\xe9\ncr\xe8me\n");

    // The status bar reports the real encoding and line ending.
    let status = super::statusbar::StatusBar::new();
    let (windows, path) = open("windows.txt", b"one\r\ntwo\r\n").unwrap();
    status.update_from_editor(&windows);
    assert_eq!(status.format_text(), ("UTF-8".to_string(), "CRLF".to_string()));

    // Lines typed into a CRLF file are saved as CRLF, not LF.
    type_at_end(&windows, "three\n");
    windows.save_file(&path).unwrap();
    assert_eq!(read_bytes(&path), b"one\r\ntwo\r\nthree\r\n");

    // Choosing a different line ending is an unsaved change, saved as chosen.
    windows.set_line_ending(LineEnding::Lf);
    assert!(windows.is_modified());
    windows.save_file(&path).unwrap();
    assert_eq!(read_bytes(&path), b"one\ntwo\nthree\n");

    // An encoding that cannot hold the text is refused, naming the culprit.
    type_at_end(&windows, "\u{65e5}\n");
    let err = windows.set_encoding(encoding_choice("windows-1252").unwrap()).unwrap_err();
    assert_eq!((err.character, err.line), ('\u{65e5}', 4));
    assert_eq!(windows.format().encoding_label(), "UTF-8");
    windows.set_encoding(encoding_choice("utf-16le").unwrap()).unwrap();
    windows.save_file(&path).unwrap();
    assert_eq!(&read_bytes(&path)[..6], b"\xFF\xFEo\x00n\x00");
    let (reopened, _) = open("windows.txt", &read_bytes(&path)).unwrap();
    assert_eq!(reopened.text(), "one\ntwo\nthree\n\u{65e5}\n");

    // Mixed line endings: a notice says what saving will do; OK dismisses it.
    let (mixed, _) = open("mixed.txt", b"a\r\nb\r\nc\n").unwrap();
    let notice = mixed.banner_text().expect("mixed line endings notice");
    assert!(notice.contains("mixes line endings") && notice.contains("CRLF"), "{notice}");
    assert!(mixed.save_risk().is_none(), "line endings alone need no confirmation");
    mixed.banner_buttons()[0].emit_clicked();
    assert_eq!(mixed.banner_text(), None);

    // Reopening with the wrong encoding shows U+FFFD where bytes could not be
    // read; saving then needs the user's go-ahead, so auto-save skips it.
    let tabs = TabView::new(&Settings::default());
    let latin_path = tree.path().join("latin.txt");
    tabs.open_file(&latin_path);
    let latin = tabs.current_editor().unwrap();
    latin.reload_with_encoding(encoding_rs::UTF_8).unwrap();
    assert_eq!(latin.text(), "Caf\u{FFFD}\ncr\u{FFFD}me\n");
    assert!(latin.banner_text().expect("invalid bytes notice").contains("Reopen with Encoding"));
    assert!(latin.save_risk().is_some());
    type_at_end(&latin, "x");
    assert_eq!(tabs.auto_save(), 0);
    assert_eq!(read_bytes(&latin_path), b"Caf\xe9\ncr\xe8me\n");
    // Reopening with the right encoding restores the text and clears the risk.
    latin.reload_with_encoding(encoding_rs::WINDOWS_1252).unwrap();
    assert_eq!(latin.text(), "Caf\u{e9}\ncr\u{e8}me\n");
    assert!(latin.save_risk().is_none() && !latin.is_modified());

    // Binary files are refused instead of opened half-empty.
    let err = open("program.bin", b"\x7fELF\x02\x01\x00\x00").err().expect("binary refused");
    assert!(err.to_string().contains("binary"), "{err}");

    // Saving replaces the file in one step, through a symbolic link if that
    // is what was opened, keeping the file's permissions.
    let target = tree.path().join("target.txt");
    std::fs::write(&target, "linked\n").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
    let link = tree.path().join("link.txt");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let linked = EditorView::new(&Settings::default());
    linked.load_file(&link).unwrap();
    type_at_end(&linked, "edited\n");
    linked.save_file(&link).unwrap();
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "link replaced by a file");
    assert_eq!(read(&target), "linked\nedited\n");
    assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o640);
}

/// Type `text` at the end of a document, as the user would.
fn type_at_end(editor: &EditorView, text: &str) {
    let buffer = editor.source_view().expect("source view").buffer();
    buffer.insert(&mut buffer.end_iter(), text);
}

fn read(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).expect("read file")
}

/// Unsaved changes are tracked per document, offered for saving before a
/// close, and saved to the right file by both Save and auto-save.
fn check_unsaved_changes() {
    let tree = TempTree::new(&[]);
    tree.write("a.txt", "alpha\n");
    tree.write("b.txt", "beta\n");
    let a_path = tree.path().join("a.txt");
    let b_path = tree.path().join("b.txt");

    let tabs = TabView::new(&Settings::default());
    let window = gtk4::Window::new();
    window.set_default_size(600, 400);
    window.set_child(Some(&tabs));
    window.present();

    tabs.open_file(&a_path);
    let a = tabs.current_editor().expect("a.txt open");
    tabs.open_file(&b_path);
    let b = tabs.current_editor().expect("b.txt open");

    // A file that was only just opened has nothing to save.
    assert!(tabs.unsaved_editors().is_empty(), "freshly opened files count as unsaved");
    assert_eq!(tabs.tab_text(&a), "a.txt");

    // Editing a background tab marks that tab, not the one in front.
    type_at_end(&a, "more a\n");
    assert_eq!(tabs.unsaved_editors(), vec![a.clone()]);
    assert_eq!(tabs.tab_text(&a), "a.txt \u{2022}");
    assert_eq!(tabs.tab_text(&b), "b.txt");
    assert_eq!(tabs.title_of(&a), "a.txt");

    // Answering a close prompt with Save writes each document to its own file.
    type_at_end(&b, "more b\n");
    let outcome: Rc<std::cell::Cell<Option<bool>>> = Rc::default();
    let answer = |choice| {
        outcome.set(None);
        let report = outcome.clone();
        tabs.resolve_close(tabs.unsaved_editors(), choice, move |close| report.set(Some(close)));
        outcome.get()
    };
    assert_eq!(answer(CloseChoice::Save), Some(true));
    assert_eq!(read(&a_path), "alpha\nmore a\n");
    assert_eq!(read(&b_path), "beta\nmore b\n");
    assert!(tabs.unsaved_editors().is_empty(), "saved documents still count as unsaved");
    assert_eq!(tabs.tab_text(&a), "a.txt");
    assert_eq!(tabs.tab_text(&b), "b.txt");

    // Cancel keeps the documents open; Discard lets them close untouched.
    type_at_end(&a, "unsaved\n");
    assert_eq!(answer(CloseChoice::Cancel), Some(false));
    assert_eq!(answer(CloseChoice::Discard), Some(true));
    assert_eq!(read(&a_path), "alpha\nmore a\n");

    // Auto-save writes each document to its own file, whichever tab is in front.
    type_at_end(&b, "auto b\n");
    assert_eq!(tabs.auto_save(), 2);
    assert_eq!(read(&a_path), "alpha\nmore a\nunsaved\n");
    assert_eq!(read(&b_path), "beta\nmore b\nauto b\n");
    assert!(tabs.unsaved_editors().is_empty());

    // An untitled document counts as unsaved, and auto-save leaves it alone.
    tabs.add_new_file();
    let draft = tabs.current_editor().expect("untitled document");
    type_at_end(&draft, "draft\n");
    assert_eq!(tabs.unsaved_editors(), vec![draft.clone()]);
    assert_eq!(tabs.title_of(&draft), "Untitled");
    assert_eq!(tabs.auto_save(), 0);

    // A save that fails leaves the document unsaved and where it was.
    type_at_end(&a, "again\n");
    assert!(tabs.save_editor(&a, &tree.path().join("missing/dir/a.txt")).is_err());
    assert!(a.is_modified());
    assert_eq!(tabs.path_of(&a), Some(a_path.clone()));
    assert_eq!(tabs.tab_text(&a), "a.txt \u{2022}");

    // Saving to a new file renames the tab.
    let draft_path = tree.path().join("draft.txt");
    tabs.save_editor(&draft, &draft_path).expect("save draft");
    assert_eq!(read(&draft_path), "draft\n");
    assert_eq!(tabs.path_of(&draft), Some(draft_path));
    assert_eq!(tabs.tab_text(&draft), "draft.txt");
    window.close();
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

/// Drive the real Find in Files dialog: searches run in the background, a new
/// search replaces a running one, Stop and Enter work, a bad pattern is
/// reported, and closing mid-search leaves nothing running.
fn check_find_in_files_dialog() {
    let tree = TempTree::new(&[]);
    tree.write("one.txt", "alpha 1\nbeta 1\n");
    tree.write("two.txt", "alpha 2\nalpha 3\n");
    tree.write("sub/three.txt", "beta 2\n");

    let root = tree.path().to_path_buf();
    let dialog = SearchDialog::new(
        &gtk4::Box::new(gtk4::Orientation::Vertical, 0),
        move || root.clone(),
        |_, _| {},
        |_| None,
    );
    let ui = dialog.ui();
    dialog.present();

    let shown = || -> Vec<String> {
        (0..ui.store.n_items())
            .filter_map(|i| ui.store.item(i).and_downcast::<SearchResult>())
            .map(|r| r.text())
            .collect()
    };
    let idle = || !ui.is_searching();

    // The click returns straight away with the search still running: it is
    // happening off the main thread, and Stop is available meanwhile.
    ui.search_entry.set_text("alpha");
    ui.search_btn.emit_clicked();
    assert!(ui.is_searching(), "search should still be running after the click returns");
    assert!(ui.stop_btn.is_sensitive());
    assert!(pump_until(idle, 5000), "search did not finish");
    assert_eq!(shown(), vec!["alpha 1", "alpha 2", "alpha 3"]);
    assert_eq!(ui.status_label.text(), "Found 3 matches in 3 files. Double-click one to open it.");
    assert!(!ui.stop_btn.is_sensitive());

    // Starting a new search while one runs replaces it; results never mix.
    ui.search_entry.set_text("alpha");
    ui.search_btn.emit_clicked();
    ui.search_entry.set_text("beta");
    ui.search_btn.emit_clicked();
    assert!(pump_until(idle, 5000), "replacement search did not finish");
    assert_eq!(shown(), vec!["beta 1", "beta 2"]);

    // Enter in the search field searches too.
    ui.search_entry.set_text("alpha 3");
    ui.search_entry.emit_by_name::<()>("activate", &[]);
    assert!(pump_until(idle, 5000), "Enter did not start a search");
    assert_eq!(shown(), vec!["alpha 3"]);

    // Stop takes effect at once in the UI. The search then ends stopped, or
    // finished if this tiny tree was done before the request arrived.
    ui.search_entry.set_text("alpha");
    ui.search_btn.emit_clicked();
    ui.stop_btn.emit_clicked();
    assert!(!ui.stop_btn.is_sensitive());
    assert_eq!(ui.status_label.text(), "Stopping\u{2026}");
    assert!(pump_until(idle, 5000), "stopped search did not wind down");
    let status = ui.status_label.text();
    assert!(status.starts_with("Stopped.") || status.starts_with("Found"), "status: {status}");

    // An invalid regular expression is reported and nothing starts.
    ui.regex_check.set_active(true);
    ui.search_entry.set_text("(");
    ui.search_btn.emit_clicked();
    assert!(!ui.is_searching());
    assert!(ui.status_label.text().starts_with("Invalid pattern"));
    ui.regex_check.set_active(false);

    // Closing the window mid-search abandons the search cleanly.
    ui.search_entry.set_text("alpha");
    ui.search_btn.emit_clicked();
    dialog.window().close();
    pump(100);
    assert!(!ui.is_searching(), "closing the window should abandon the search");
}



