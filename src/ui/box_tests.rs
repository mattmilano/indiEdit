//! App Boxes in the window, with stand-ins for Podman and Distrobox:
//! choosing a box, building and running in it, and every way it can fail.

use super::main_window::{MainWindow, SHOWN_MESSAGES};
use super::widget_tests::{pump, pump_until};
use crate::config::{tools, BuildCommands, Settings};
use crate::editor::build::Commands;
use crate::debug::adapters::Launch;
use crate::debug::session::Status;
use crate::execution::boxes::stand_in::{RealBox, StandIn};
use crate::execution::Target;
use crate::ui::test_support::TempTree;
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use std::path::Path;

fn in_box(name: &str, id: &str) -> Target {
    Target::Box { name: name.into(), id: id.into() }
}

/// What the status bar's Tools button says, if it shows.
fn tools_shown(window: &MainWindow) -> Option<String> {
    window.update_tools_button();
    let bar = window.status_bar_for_test();
    bar.tools_button().and_then(|b| b.label()).map(|l| l.to_string())
}

fn activate(window: &MainWindow, action: &str) {
    gtk4::prelude::ActionGroupExt::activate_action(window, action, None);
}

struct Build {
    status: String,
    output: String,
}

fn build_now(window: &MainWindow) -> Build {
    let output = window.imp().build_output.borrow().clone().unwrap();
    let buffer = output.view.buffer();
    Build {
        status: output.status.text().to_string(),
        output: buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string(),
    }
}

/// Build, and wait for it to end.
fn build(window: &MainWindow) -> Build {
    activate(window, "build");
    let output = window.imp().build_output.borrow().clone().unwrap();
    assert!(pump_until(|| !output.is_running(), 15_000), "still building: {} {}", output.status.text(), question());
    build_now(window)
}

fn set_commands(folder: &Path, build: &str, run: &str) {
    let mut commands = BuildCommands::load();
    commands.set(folder, Some(Commands { build: build.into(), run: run.into() }));
    commands.save().unwrap();
}

/// The last question asked, and forget it.
fn question() -> String {
    SHOWN_MESSAGES.with(|m| m.borrow_mut().drain(..).next_back()).unwrap_or_default()
}

/// Whether a process runs that was started with the number `marker`.
fn runs(marker: &str) -> bool {
    let mut pgrep = crate::execution::host::command("pgrep", Path::new("/"), &[]);
    let found = pgrep.args(["-f", &format!("^sleep {marker}$")]).output().unwrap();
    !found.stdout.is_empty()
}

pub(super) fn check_boxes() {
    let Some(boxes) = StandIn::new() else { return };
    let tree = TempTree::new(&["one/Makefile", "two/Makefile"]);
    tree.write("one/main.c", "int main;\n");
    tree.write("two/main.c", "int main;\n");
    crate::config::use_config_dir(tree.path().join("config"));
    let (one, two) = (tree.path().join("one"), tree.path().join("two"));
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.boxes");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let open = |folder: &Path| {
        let window = MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
        window.present();
        window.open_file(&folder.join("main.c"));
        pump(100);
        window
    };
    let window = open(&one);
    question();

    // Without Podman or without Distrobox, nothing new shows.
    let hide = |name: &str| std::fs::rename(boxes.path().join(name), boxes.path().join("hidden")).unwrap();
    let unhide = |name: &str| std::fs::rename(boxes.path().join("hidden"), boxes.path().join(name)).unwrap();
    for name in ["podman", "distrobox"] {
        hide(name);
        assert_eq!(tools_shown(&window), None, "without {name}");
        unhide(name);
    }
    assert_eq!(tools_shown(&window).as_deref(), Some("Tools: This Computer"));

    // The list, and choosing from it. Neither starts a box.
    boxes.add("dev", "1a", "exited");
    boxes.add("web", "2b", "running");
    boxes.install("dev", "boxcc", "#!/bin/sh\necho compiled in $IN_BOX: \"$@\"\npwd\n");
    set_commands(&one, "boxcc -o main %f", "boxcc run; read line; echo \"got $line\"; exit 4");
    let pick = |window: &MainWindow| {
        activate(window, "choose-tools-place");
        let picker = window.imp().box_picker.borrow().clone().unwrap();
        assert!(pump_until(|| picker.is_filled(), 5000), "no list");
        picker
    };
    let picker = pick(&window);
    let shown = |a: &str, b: &str| (a.to_string(), b.to_string());
    let list = [
        shown("This Computer", "The tools installed here"),
        shown("dev", "fedora:43 \u{00b7} not running"),
        shown("web", "fedora:43 \u{00b7} running"),
    ];
    assert_eq!(picker.shown(), list);
    assert!(!picker.start_button.is_visible() && !picker.note.is_visible());
    let here = build(&window);
    assert!(here.status.starts_with("Build failed (exit code 127)"), "{}", here.status);
    picker.choose_for_test(1);
    pump(50);
    assert_eq!(tools_shown(&window).as_deref(), Some("Tools: dev"));
    assert_eq!(tools::target_for(&one.join("main.c")), in_box("dev", "1a"));
    let picker = pick(&window);
    assert!(picker.start_button.is_visible(), "offers to start the box");
    picker.popover.popdown();
    // Opening a file in it, or a window, starts nothing either.
    let other = open(&one);
    assert_eq!(tools_shown(&other).as_deref(), Some("Tools: dev"));
    other.close_without_asking();
    assert!(boxes.log().is_empty(), "started or used unasked: {:?}", boxes.log());

    // A build starts it, and uses the compiler only it has.
    let built = build(&window);
    assert!(built.status.starts_with("Build succeeded in ") && built.status.ends_with(" s in dev."), "{}", built.status);
    assert_eq!(built.output, format!("[dev] $ boxcc -o main main.c\ncompiled in dev: -o main main.c\n{}\n", one.display()));
    assert_eq!(boxes.log().iter().filter(|asked| asked[0] == "distrobox").count(), 1);
    build(&window);
    assert_eq!(boxes.log().iter().filter(|asked| asked[0] == "distrobox").count(), 1, "started twice");

    // Another project uses another place, at the same time.
    set_commands(&two, "echo \"here: ${IN_BOX-no box}\"", "");
    let second = open(&two);
    assert_eq!(tools_shown(&second).as_deref(), Some("Tools: This Computer"));
    assert!(build(&second).output.ends_with("\nhere: no box\n"));
    second.choose_tools(&two, &in_box("web", "2b"));
    let marker = format!("6{:05}.25", std::process::id() % 100_000);
    set_commands(&one, &format!("sleep {marker} & sleep {marker} & echo started in $IN_BOX; wait"), "");
    activate(&window, "build");
    assert!(pump_until(|| build_now(&window).output.contains("started in dev"), 10_000), "{}", build_now(&window).status);
    assert!(build(&second).output.ends_with("\nhere: web\n"));
    assert!(runs(&marker), "the other project's build ended it");

    // Stop ends all of it, and that is no success (nor a failure).
    activate(&window, "stop");
    let output = window.imp().build_output.borrow().clone().unwrap();
    assert!(pump_until(|| !output.is_running(), 10_000));
    assert_eq!(output.status.text(), "Build stopped in dev.");
    assert!(!output.succeeded());
    assert!(pump_until(|| !runs(&marker), 3000), "left running in the box");

    // Closing the window while it builds leaves nothing running.
    second.choose_tools(&two, &in_box("dev", "1a"));
    set_commands(&two, &format!("sleep {marker} & sleep {marker} & echo started; wait"), "");
    activate(&second, "build");
    assert!(pump_until(|| build_now(&second).output.ends_with("started\n"), 10_000));
    assert!(runs(&marker));
    second.close_without_asking();
    drop(second);
    assert!(pump_until(|| !runs(&marker), 5000), "left running in the box after closing");

    // A box that can't be used: nothing runs, here or there, until the user
    // says where.
    set_commands(&one, "touch ran-${IN_BOX-here}; echo ran", "");
    let ran = |place: &str| std::fs::remove_file(one.join(format!("ran-{place}"))).is_ok();
    boxes.remove("1a");
    MainWindow::answer_box_questions_for_test(&[0]);
    let failed = build(&window);
    assert_eq!(failed.status, "The build did not start. There is no box named \u{201c}dev\u{201d} any more.");
    assert!(question().contains("Nothing has run."));
    assert!(!ran("here") && !ran("dev"), "ran without being told where");
    MainWindow::answer_box_questions_for_test(&[1]);
    assert!(build(&window).status.ends_with(" s."), "{}", build_now(&window).status);
    assert!(ran("here") && !ran("dev"), "the user said to run it here");
    assert_eq!(tools::target_for(&one), in_box("dev", "1a"), "only this once");
    // Podman gone, or not answering.
    hide("podman");
    MainWindow::answer_box_questions_for_test(&[0]);
    assert!(build(&window).status.contains("Podman, which isn\u{2019}t installed"), "{}", build_now(&window).status);
    assert_eq!(tools_shown(&window).as_deref(), Some("Tools: dev"), "a project that uses a box still says so");
    unhide("podman");
    question();
    // Made again under the same name: used only once the user agrees.
    boxes.add("dev", "3c", "running");
    MainWindow::answer_box_questions_for_test(&[0, 2]);
    build(&window);
    assert!(question().contains("isn\u{2019}t the one you chose"));
    assert!(!ran("dev"), "ran in a box the user hadn't chosen");
    build(&window);
    assert!(ran("dev") && !ran("here"));
    assert_eq!(tools::target_for(&one), in_box("dev", "3c"));
    question();
    // Try Again, after it has come right; and Stop, while it starts.
    boxes.add("dev", "3c", "broken");
    MainWindow::answer_box_questions_for_test(&[2, 2, 0]);
    assert!(build(&window).status.contains("could not be used: it would not start"), "{}", build_now(&window).status);
    assert_eq!(SHOWN_MESSAGES.with(|m| m.borrow().len()), 3, "asked each time");
    question();
    boxes.add_slow("dev", "3c", "exited", 30.0);
    activate(&window, "build");
    pump(700);
    assert_eq!(build_now(&window).status, "Getting the box \u{201c}dev\u{201d} ready\u{2026}");
    assert!(window.status_bar_for_test().notice_text().starts_with("Starting \u{201c}dev\u{201d}"));
    activate(&window, "stop");
    assert!(pump_until(|| build_now(&window).status == "Build stopped.", 5000), "{}", build_now(&window).status);
    assert!(!ran("dev") && !ran("here"));

    // Run, in the Run tab, typed to; and a terminal, with the box's shell.
    boxes.add("dev", "3c", "running");
    set_commands(&one, "", "boxcc run; read line; echo \"got $line\"; exit 4");
    let panel = window.imp().terminal.borrow().clone().unwrap();
    activate(&window, "run");
    assert!(pump_until(|| panel.program_running(), 10_000), "did not run");
    assert!(panel.titles().contains(&"Run (dev)".to_string()), "{:?}", panel.titles());
    let run = panel.run_terminal().unwrap();
    assert!(pump_until(|| terminal_text(&run).contains("compiled in dev: run"), 5000), "{}", terminal_text(&run));
    vte4::prelude::TerminalExt::feed_child(&run, b"hello\n");
    assert!(pump_until(|| terminal_text(&run).contains("[Exited with code 4.]"), 5000), "{}", terminal_text(&run));
    assert!(terminal_text(&run).contains("got hello"));
    set_commands(&one, "", &format!("sleep {marker}"));
    activate(&window, "run");
    assert!(pump_until(|| runs(&marker), 10_000));
    activate(&window, "stop");
    let run = panel.run_terminal().unwrap();
    assert!(pump_until(|| terminal_text(&run).contains("[Stopped.]"), 5000), "{}", terminal_text(&run));
    assert!(!runs(&marker));

    assert_eq!(panel.titles()[0], "Terminal");
    window.new_terminal();
    assert!(pump_until(|| panel.has_terminal(&in_box("dev", "3c")), 10_000));
    assert!(panel.titles().contains(&"Terminal (dev)".to_string()), "{:?}", panel.titles());
    assert!(!panel.titles().contains(&"Terminal".to_string()), "the unused one here went: {:?}", panel.titles());
    let shell = panel.last_terminal_for_test();
    pump(300);
    vte4::prelude::TerminalExt::feed_child(&shell, b"echo in $IN_BOX at $PWD\n");
    let expected = format!("in dev at {}", one.display());
    // The path may be wrapped.
    assert!(pump_until(|| terminal_text(&shell).replace('\n', "").contains(&expected), 5000), "{}", terminal_text(&shell));
    vte4::prelude::TerminalExt::feed_child(&shell, format!("sleep {marker}\n").as_bytes());
    assert!(pump_until(|| runs(&marker), 5000));
    window.close_without_asking();
    assert!(pump_until(|| !runs(&marker), 5000), "left running after its terminal closed");
    assert!(question().is_empty());
}

/// All that a terminal shows.
fn terminal_text(terminal: &vte4::Terminal) -> String {
    use vte4::prelude::TerminalExt;
    terminal.select_all();
    terminal.copy_clipboard_format(vte4::Format::Text);
    let clipboard = gtk4::prelude::WidgetExt::clipboard(terminal);
    let text = glib::MainContext::default().block_on(clipboard.read_text_future());
    text.ok().flatten().map(|t| t.to_string()).unwrap_or_default()
}

/// The messages a fake language server in `folder` has received.
fn received(folder: &Path) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(folder.join("log.jsonl")).unwrap_or_default();
    text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

fn count(folder: &Path, method: &str) -> usize {
    received(folder).iter().filter(|m| m["method"] == method).count()
}

/// Language servers in a box: found and started there, never by opening a
/// file in a box that isn't running, and told apart from those here.
pub(super) fn check_servers_in_boxes() {
    use super::lsp_tests::FAKE_SERVER;
    let Some(boxes) = StandIn::new() else { return };
    let tree = TempTree::new(&["srv/lib.h"]);
    crate::config::use_config_dir(tree.path().join("config"));
    let servers = crate::lsp::manager();
    let install_here = |name: &str| {
        use std::os::unix::fs::PermissionsExt;
        tree.write(&format!("bin/{name}"), FAKE_SERVER);
        std::fs::set_permissions(tree.path().join(format!("bin/{name}")), std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    install_here("clangd");
    install_here("rust-analyzer");
    servers.use_servers_in(vec![tree.path().join("bin")]);
    // This one says one more thing after it is told to stop.
    let slow_to_stop = FAKE_SERVER.replace(
        "    if method == \"shutdown\":\n",
        "    if method == \"shutdown\":\n        for uri in docs:\n            docs[uri] = \"bad\\nbad\\nbad\\nbad\"\n            publish(uri)\n",
    );
    assert_ne!(slow_to_stop, FAKE_SERVER);
    boxes.add("dev", "1a", "exited");
    boxes.install("dev", "clangd", &slow_to_stop);
    boxes.install("dev", "rust-analyzer", FAKE_SERVER);
    let (here, there) = (tree.path().join("bin"), boxes.path().join("dev/bin"));

    // As on Fedora Atomic: home is a link to var/home, and the box has the
    // home folder under its real name only.
    tree.write("var/home/me/app/compile_commands.json", "[]");
    tree.write("var/home/me/app/main.c", "bad\nint x;\ndef local\nlocal\nsee other.c\nelsewhere\nsee /usr/include/box-only.h\nboxed\n");
    tree.write("var/home/me/app/other.c", "def elsewhere\n");
    tree.write("var/home/me/app/tool.py", "x = 1\n");
    tree.write("var/home/me/app/Cargo.toml", "[package]\nname = \"x\"\n");
    tree.write("var/home/me/app/src/main.rs", "fn main() {}\n");
    std::os::unix::fs::symlink("var/home", tree.path().join("home")).unwrap();
    let (linked, real) = (tree.path().join("home/me/app"), tree.path().join("var/home/me/app"));

    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.boxservers");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    tools::choose(&linked, &in_box("dev", "1a")).unwrap();
    window.open_file(&linked.join("main.c"));
    let editor = window.current_editor().unwrap();
    let note = |editor: &crate::editor::EditorView| servers.status(editor).unwrap_or_default();
    // Opening it starts neither the box, nor a server here instead.
    assert!(pump_until(|| note(&editor) == "Language servers wait for the box dev to be started", 5000), "{}", note(&editor));
    assert!(!boxes.log().iter().any(|asked| asked[0] == "distrobox"), "opening a file started the box");
    pump(200);
    assert!(received(&here).is_empty(), "a server ran here instead");

    // Once something starts the box, its server follows the document, by
    // the name the file has there.
    boxes.add_with("dev", "1a", &[tree.path().join("var/home/me"), boxes.path().to_path_buf()]);
    set_commands(&linked, "true", "");
    set_commands(&real, "true", "");
    build(&window);
    assert!(pump_until(|| note(&editor).contains("1 error"), 5000), "{}", note(&editor));
    let hello = received(&there).into_iter().find(|m| m["method"] == "initialize").unwrap();
    assert!(hello["params"]["processId"].is_null(), "a process the server may not see");
    assert_eq!(hello["params"]["rootPath"], real.to_str().unwrap());
    let opened = received(&there).into_iter().find(|m| m["method"] == "textDocument/didOpen").unwrap();
    assert_eq!(opened["params"]["textDocument"]["uri"], crate::lsp::protocol::path_to_uri(&real.join("main.c")));
    assert_eq!(count(&there, "initialize"), 1);
    assert!(received(&here).is_empty());

    // A problem in it opens the tab it is open in already, by either name;
    // so does a definition in it, and one elsewhere opens that file.
    assert_eq!(window.open_paths(), [linked.join("main.c")]);
    for name in [&linked, &real] {
        window.open_file(&name.join("main.c"));
        assert_eq!(window.open_paths(), [linked.join("main.c")], "a second tab for the same file");
    }
    let go = |line: i32| {
        let buffer = editor.text_buffer().unwrap();
        buffer.place_cursor(&buffer.iter_at_line(line).unwrap());
        activate(&window, "go-to-definition");
    };
    go(3);
    assert!(pump_until(|| editor.cursor_position().0 == 3, 5000), "no definition: {:?}", editor.cursor_position());
    assert_eq!(window.open_paths().len(), 1);
    go(5);
    assert!(pump_until(|| window.open_paths().len() == 2, 5000), "{}", window.status_bar_for_test().notice_text());
    window.open_file(&linked.join("main.c"));
    // One only the box has isn't looked for here.
    boxes.install("dev", "clangd", &slow_to_stop.replace("open(path_of(uri), encoding", "open(path_of(uri).replace('/usr/include/', HERE + '/'), encoding"));
    boxes.install("dev", "box-only.h", "def boxed\n");
    activate(&window, "restart-language-server");
    assert!(pump_until(|| note(&editor).contains("1 error"), 5000), "{}", note(&editor));
    go(7);
    let said = || window.status_bar_for_test().notice_text();
    assert!(pump_until(|| said().contains("box-only.h"), 5000), "{}", said());
    assert_eq!(said(), "That is in the box \u{201c}dev\u{201d}, at /usr/include/box-only.h:1");

    // Another place: the box's server is stopped, and what it says after
    // that is ignored; one here takes over, and can watch this process.
    let before = received(&here).len();
    window.choose_tools(&linked, &Target::Host);
    assert!(pump_until(|| count(&there, "exit") >= 1 && note(&editor).contains("1 error"), 5000), "{}", note(&editor));
    pump(600);
    assert_eq!(note(&editor), "clangd: 1 error", "a stopped server was listened to");
    let hello = received(&here)[before..].iter().find(|m| m["method"] == "initialize").cloned().unwrap();
    assert_eq!(hello["params"]["processId"], std::process::id());
    assert_eq!(hello["params"]["rootPath"], linked.to_str().unwrap());
    let seen = received(&there).len();
    let buffer = editor.text_buffer().unwrap();
    buffer.insert(&mut buffer.end_iter(), "more\n");
    assert!(pump_until(|| count(&here, "textDocument/didChange") > 0, 5000));
    assert_eq!(received(&there).len(), seen, "the box's server still hears of the document");
    buffer.undo();

    // A folder nobody trusts runs no server that can run its code, there
    // either.
    window.choose_tools(&linked, &in_box("dev", "1a"));
    let _ = std::fs::remove_file(there.join("log.jsonl"));
    window.open_file(&linked.join("src/main.rs"));
    let rust = window.current_editor().unwrap();
    assert!(pump_until(|| note(&rust).contains("trust"), 5000), "{}", note(&rust));
    pump(400);
    assert_eq!(note(&rust), "rust-analyzer waits until you trust this folder");
    assert!(!received(&there).iter().any(|m| m.to_string().contains("rust")), "started in a folder nobody trusts");
    servers.trust_folder(&linked);
    assert!(pump_until(|| received(&there).iter().any(|m| m.to_string().contains("main.rs")), 5000), "{}", note(&rust));

    // None installed there: that is said, and a terminal offered.
    window.open_file(&linked.join("tool.py"));
    let python = window.current_editor().unwrap();
    assert!(pump_until(|| note(&python).starts_with("No language server in dev (install pyright-langserver or "), 5000), "{}", note(&python));
    question();
    MainWindow::answer_box_questions_for_test(&[1]);
    window.show_server_status();
    assert!(question().starts_with("No Language Server in \u{201c}dev\u{201d}: None of these is installed there: pyright-langserver, "));
    let panel = window.imp().terminal.borrow().clone().unwrap();
    assert!(pump_until(|| panel.has_terminal(&in_box("dev", "1a")), 5000));
    // Once it is installed, it is found when the document is next shown.
    boxes.install("dev", "pylsp", FAKE_SERVER);
    pump(5100);
    window.open_file(&linked.join("main.c"));
    window.open_file(&linked.join("tool.py"));
    servers.trust_folder(&linked);
    assert!(pump_until(|| note(&python).starts_with("pylsp"), 5000), "{}", note(&python));

    // The box stopped and started again: its servers are started again.
    boxes.add("dev", "1a", "exited");
    window.open_file(&linked.join("main.c"));
    let client = servers.client_of(&editor).unwrap();
    client.notify("fake/crash", serde_json::json!({}));
    assert!(pump_until(|| note(&editor).contains("stopped"), 5000), "{}", note(&editor));
    build(&window);
    assert!(pump_until(|| note(&editor).contains("1 error"), 5000), "{}", note(&editor));

    // The box gone: said, and nothing runs here instead.
    let before = received(&here).len();
    boxes.remove("1a");
    activate(&window, "restart-language-server");
    assert!(pump_until(|| note(&editor).contains("no box named"), 5000), "{}", note(&editor));
    pump(200);
    assert_eq!(received(&here).len(), before, "a server ran here instead");
    window.close_without_asking();
    servers.stop_all();
    servers.use_servers_in(Vec::new());
    question();
}

/// Scripts and filters run where the project's tools do. One the user asks
/// for starts the box; one that runs on saving doesn't.
pub(super) fn check_scripts_in_boxes() {
    use std::os::unix::fs::PermissionsExt;
    let Some(boxes) = StandIn::new() else { return };
    let tree = TempTree::new(&[]);
    crate::config::use_config_dir(tree.path().join("config"));
    let project = tree.path().join("app");
    tree.write("app/notes.txt", "b\na\n");
    let scripts = crate::scripts::scripts_folder();
    std::fs::create_dir_all(&scripts).unwrap();
    for (name, text) in [
        ("where.sh", "#!/bin/sh\n# indiedit-name: Where\n# indiedit-input: none\n# indiedit-output: insert\nprintf 'in %s for %s ' \"${IN_BOX-here}\" \"$INDIEDIT_FILE\"\n"),
        ("saved.sh", "#!/bin/sh\n# indiedit-name: On Save\n# indiedit-on: save\n# indiedit-output: nothing\necho saved >> \"$INDIEDIT_FILE_DIR/saved-${IN_BOX-here}\"\n"),
    ] {
        std::fs::write(scripts.join(name), text).unwrap();
        std::fs::set_permissions(scripts.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    boxes.add("dev", "1a", "exited");
    tools::choose(&project, &in_box("dev", "1a")).unwrap();
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.boxscripts");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    window.open_file(&project.join("notes.txt"));
    pump(100);
    let editor = window.current_editor().unwrap();
    let saved = |place: &str| std::fs::remove_file(project.join(format!("saved-{place}"))).is_ok();
    question();

    activate(&window, "save-file");
    let said = || window.status_bar_for_test().notice_text();
    assert!(pump_until(|| said().contains("did not run"), 5000), "{}", said());
    assert_eq!(said(), "On Save did not run: The box \u{201c}dev\u{201d} isn\u{2019}t running.");
    assert!(!saved("here") && !saved("dev"));
    assert!(!boxes.log().iter().any(|asked| asked[0] == "distrobox"), "saving started the box");

    window.run_script("Where");
    let expected = format!("in dev for {} ", project.join("notes.txt").display());
    assert!(pump_until(|| editor.text().contains(&expected), 10_000), "{:?} {}", editor.text(), said());
    window.apply_filter("cat > /dev/null; echo filtered in ${IN_BOX-here}");
    assert!(pump_until(|| editor.text() == "filtered in dev\n", 10_000), "{:?} {}", editor.text(), said());
    activate(&window, "save-file");
    assert!(pump_until(|| saved("dev"), 5000), "{}", said());
    assert!(!saved("here"));

    // Taking too long: ended there too.
    let marker = format!("7{:05}.25", std::process::id() % 100_000);
    let context = crate::scripts::run::Context { file: Some(project.join("notes.txt")), ..Default::default() };
    let command = ["sh", "-c", &format!("sleep {marker} & sleep {marker}; wait")].map(String::from);
    let limit = std::time::Duration::from_millis(500);
    let slow = crate::scripts::run::run_blocking(&in_box("dev", "1a"), &command, &context, None, limit);
    assert!(slow.unwrap_err().contains("longer than"));
    assert!(pump_until(|| !runs(&marker), 3000), "left running in the box");

    // The box gone: asked about, and nothing has run.
    boxes.remove("1a");
    MainWindow::answer_box_questions_for_test(&[0]);
    window.apply_filter("cat > /dev/null; echo filtered in ${IN_BOX-here}, again");
    assert!(pump_until(|| SHOWN_MESSAGES.with(|m| !m.borrow().is_empty()), 5000));
    assert!(question().contains("There is no box named"));
    pump(200);
    assert_eq!(editor.text(), "filtered in dev\n");
    window.close_without_asking();
}

fn status_is(window: &MainWindow, check: impl Fn(Option<&Status>) -> bool, what: &str) {
    let seen = || window.debug_status_for_test();
    let done = pump_until(|| check(seen().as_ref()), 25_000);
    assert!(done, "{what}: {:?}, {}\n{}", seen(), window.debug_panel_for_test().status_text(), window.debug_panel_for_test().output_text());
}

fn paused(status: Option<&Status>) -> bool {
    matches!(status, Some(Status::Paused { .. }))
}

/// A program is debugged by its project's box's debugger, which is stopped
/// there; an unusable one is said to be the box's.
pub(super) fn check_debugging_in_boxes() {
    let gdb = std::process::Command::new("gdb").arg("--version").output();
    let Some(boxes) = StandIn::new() else { return };
    let tree = TempTree::new(&[]);
    tree.write("var/app/main.c", "int main(void) {\n  int four = 4;\n  return four - 4;\n}\n");
    std::os::unix::fs::symlink("var", tree.path().join("link")).unwrap();
    let project = tree.path().join("link/app");
    let compiled = std::process::Command::new("cc").args(["-g", "-O0", "-o", "main", "main.c"]).current_dir(&project).status();
    if gdb.is_err() || !compiled.is_ok_and(|s| s.success()) {
        eprintln!("skipping debugging in boxes: no C compiler, or no GDB");
        return;
    }
    crate::config::use_config_dir(tree.path().join("config"));
    boxes.add_with("dev", "1a", &[tree.path().join("var"), boxes.path().to_path_buf()]);
    boxes.install("dev", "gdb", "#!/bin/sh\necho \"$IN_BOX $1\" >> \"$(dirname \"$0\")/used\"\nexport PATH=/usr/bin:/bin:/usr/local/bin\ncase $1 in --version) exec gdb \"$@\" ;; esac\ntee \"$(dirname \"$0\")/input\" | gdb \"$@\"\n");
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.boxdebug");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    tools::choose(&project, &in_box("dev", "1a")).unwrap();
    window.open_file(&project.join("main.c"));
    let editor = window.current_editor().unwrap();
    editor.toggle_breakpoint_at(2);
    question();
    let launch = Launch { program: "main".into(), build_first: false, ..Default::default() };
    window.launch_debugger(project.clone(), launch.clone());
    status_is(&window, paused, "not paused at the breakpoint");
    let used = std::fs::read_to_string(boxes.path().join("dev/bin/used")).unwrap();
    assert_eq!(used, "dev --version\ndev --interpreter=dap\n");
    // GDB was told of the files by the names they have there.
    let told = std::fs::read_to_string(boxes.path().join("dev/bin/input")).unwrap();
    let real = project.canonicalize().unwrap();
    for file in ["main.c", "main"] {
        assert!(told.contains(&format!("\"{}\"", real.join(file).display())), "{file}: {told}");
    }
    assert!(!told.contains("/link/"), "a name the box doesn't have: {told}");
    // Shown in the tab it is open in, though GDB calls the file by another
    // name.
    assert_eq!(editor.execution_line(), Some(3));
    assert_eq!(window.open_paths(), [project.join("main.c")]);
    activate(&window, "debug-stop");
    status_is(&window, |s| s.is_none(), "not stopped");
    let program = project.canonicalize().unwrap().join("main").display().to_string();
    let left = || !std::process::Command::new("pgrep").args(["-f", &format!("^{program}")]).output().unwrap().stdout.is_empty();
    assert!(pump_until(|| !left(), 3000), "the program is left running");

    // Closing the window while it is paused leaves nothing either. The file,
    // closed by now, is opened by the user's name for it.
    activate(&window, "close-tab");
    assert!(pump_until(|| window.open_paths().is_empty(), 3000));
    window.launch_debugger(project.clone(), launch.clone());
    status_is(&window, paused, "not paused the second time");
    assert_eq!(window.open_paths(), [project.join("main.c")]);
    assert!(left());
    // Too old there: said, whatever is here, and a terminal offered.
    boxes.install("dev", "gdb", "#!/bin/sh\necho 'GNU gdb (Fedora 9.1-1) 9.1'\n");
    let second = MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    second.present();
    second.open_file(&project.join("main.c"));
    MainWindow::answer_box_questions_for_test(&[0]);
    second.launch_debugger(project.clone(), launch.clone());
    assert!(pump_until(|| SHOWN_MESSAGES.with(|m| !m.borrow().is_empty()), 10_000));
    assert!(question().starts_with("No Debugger in \u{201c}dev\u{201d}: GDB 9 is too old"));
    // The box gone: asked about, and nothing is debugged here instead.
    boxes.remove("1a");
    MainWindow::answer_box_questions_for_test(&[0]);
    second.launch_debugger(project.clone(), launch);
    assert!(pump_until(|| second.debug_panel_for_test().status_text().starts_with("Debugging did not start. There is no box"), 10_000));
    assert!(question().contains("Nothing has run."));
    assert_eq!(second.debug_status_for_test(), None);
    second.close_without_asking();
    boxes.add_with("dev", "1a", &[tree.path().join("var"), boxes.path().to_path_buf()]);
    window.close_without_asking();
    assert!(pump_until(|| !left(), 5000), "left running after the window closed");
}

/// GDB, debugpy and Delve in a real box, those of them that it has.
pub(super) fn check_real_debuggers() {
    let Some(real) = RealBox::new() else { return };
    let tree = TempTree::new(&[]);
    crate::config::use_config_dir(tree.path().join("config"));
    let target = in_box(&real.name, &real.id);
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.realdebug");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let cases = [
        ("c", "main.c", "#include <stdio.h>\nint twice(int n) {\n  int m = n * 2;\n  return m;\n}\nint main(void) {\n  printf(\"said %d\\n\", twice(21));\n  return 0;\n}\n", 4, "main", "GDB"),
        ("py", "main.py", "def twice(n):\n    m = n * 2\n    return m\n\n\nprint(\"said\", twice(21))\n", 3, "main.py", "debugpy"),
        ("go", "main.go", "package main\n\nimport \"fmt\"\n\nfunc twice(n int) int {\n\tm := n * 2\n\treturn m\n}\n\nfunc main() {\n\tfmt.Println(\"said\", twice(21))\n}\n", 7, ".", "Delve"),
    ];
    tree.write("go/go.mod", "module example\n\ngo 1.21\n");
    for (folder, file, text, line, program, debugger) in cases {
        tree.write(&format!("{folder}/{file}"), text);
        let project = tree.path().join(folder);
        tools::choose(&project, &target).unwrap();
        let window = MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
        window.present();
        window.open_file(&project.join(file));
        let editor = window.current_editor().unwrap();
        editor.toggle_breakpoint_at(line - 1);
        question();
        if folder == "c" {
            set_commands(&project, "gcc -g -O0 -o main main.c", "");
            assert!(build(&window).status.starts_with("Build succeeded"));
        }
        MainWindow::answer_box_questions_for_test(&[0]);
        let launch = Launch { program: program.into(), build_first: false, ..Default::default() };
        let started = std::time::Instant::now();
        window.launch_debugger(project.clone(), launch);
        let asked = || SHOWN_MESSAGES.with(|m| m.borrow().last().cloned()).unwrap_or_default();
        assert!(pump_until(|| paused(window.debug_status_for_test().as_ref()) || !asked().is_empty(), 60_000), "{debugger}");
        if asked().starts_with("No Debugger in ") {
            println!("{debugger}: not in {}: {}", real.name, question());
            window.close_without_asking();
            continue;
        }
        assert!(asked().is_empty(), "{debugger}: {}", asked());
        println!("{debugger}: paused after {:?}", started.elapsed());
        MainWindow::forget_answers_for_test();
        let panel = window.debug_panel_for_test();
        assert!(panel.status_text().contains(&format!("twice ({file}:{line})")) || panel.status_text().contains(&format!("({file}:{line})")), "{}", panel.status_text());
        assert_eq!(editor.execution_line(), Some(line as u32));
        assert!(pump_until(|| panel.shown_variables().iter().any(|(_, name, value)| name == "m" && value == "42"), 10_000), "{debugger}: {:?}", panel.shown_variables());
        activate(&window, "debug-start");
        assert!(pump_until(|| window.debug_status_for_test().is_none(), 20_000), "{debugger}: {:?}", window.debug_status_for_test());
        assert!(pump_until(|| panel.output_text().contains("said 42"), 5000), "{debugger}: {}", panel.output_text());
        // Again, and closed while it is paused: nothing stays behind.
        let launch = Launch { program: program.into(), build_first: false, ..Default::default() };
        window.launch_debugger(project.clone(), launch);
        status_is(&window, paused, debugger);
        window.close_without_asking();
        // (Language servers are the application's, not the window's.)
        crate::lsp::manager().stop_all();
        let id = real.id.clone();
        let there = move || {
            let looked = ["exec", &id, "/bin/sh", "-c", "ls -l /proc/[0-9]*/exe /proc/[0-9]*/cwd 2>/dev/null"].map(String::from);
            let said = std::process::Command::new("podman").args(looked).output().unwrap();
            String::from_utf8_lossy(&said.stdout).lines().filter(|l| l.contains("indiedit-test")).map(String::from).collect::<Vec<_>>()
        };
        assert!(pump_until(|| there().is_empty(), 10_000), "{debugger}: left behind: {:?}", there());
    }
}

/// The same with a real box, when there is one to test with (see
/// [`RealBox`]): what the stand-ins can't show.
pub(super) fn check_real_box() {
    use vte4::prelude::TerminalExt;
    let Some(real) = RealBox::new() else { return };
    let tree = TempTree::new(&[]);
    let project = tree.path().join("a b $x 'q' é");
    tree.write("a b $x 'q' é/ma in.c", "#include <stdio.h>\nint main(void) {\n  puts(\"hello\");\n  return 0;\n}\n");
    crate::config::use_config_dir(tree.path().join("config"));
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.realbox");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.set_default_size(1100, 760);
    window.present();
    window.open_file(&project.join("ma in.c"));
    pump(200);
    question();
    assert_eq!(tools_shown(&window).as_deref(), Some("Tools: This Computer"));
    set_commands(&project, "tcc -run %f && id -un && touch made && command -v tcc", "");
    if std::process::Command::new("tcc").arg("-v").output().is_err() {
        assert!(build(&window).status.starts_with("Build failed (exit code 127)"), "tcc is in the box only");
    }
    activate(&window, "choose-tools-place");
    let picker = window.imp().box_picker.borrow().clone().unwrap();
    assert!(pump_until(|| picker.is_filled(), 10_000));
    let row = picker.shown().iter().position(|(title, _)| *title == real.name).expect("the box is listed");
    picker.choose_for_test(row as i32);
    pump(50);
    let started = std::time::Instant::now();
    let built = build(&window);
    let user = glib::user_name().to_string_lossy().to_string();
    assert!(built.output.ends_with(&format!("\nhello\n{user}\n/usr/bin/tcc\n")), "{}\n{}", built.status, built.output);
    assert!(built.status.ends_with(&format!(" in {}.", real.name)), "{}", built.status);
    let own = |p: &Path| std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(p).unwrap());
    assert_eq!(own(&project.join("made")), own(&project), "what a build makes is the user's");
    println!("built in {:?}", started.elapsed());

    // Its clangd, on the same file: a mistake is found, a definition in the
    // file is gone to, and one in the box's own headers isn't looked for
    // here. A filter runs there too.
    let editor = window.current_editor().unwrap();
    let note = || crate::lsp::manager().status(&editor).unwrap_or_default();
    assert!(pump_until(|| note() == "clangd", 20_000), "{}", note());
    let buffer = editor.text_buffer().unwrap();
    buffer.insert(&mut buffer.end_iter(), "int four(void) { return main() + nowhere; }\n");
    assert!(pump_until(|| note() == "clangd: 1 error", 20_000), "{}", note());
    let go = |line: i32, column: i32| {
        buffer.place_cursor(&buffer.iter_at_line_offset(line, column).unwrap());
        activate(&window, "go-to-definition");
    };
    go(5, 26);
    assert!(pump_until(|| editor.cursor_position().0 == 2, 10_000), "{:?}", editor.cursor_position());
    go(2, 4);
    let said = || window.status_bar_for_test().notice_text();
    assert!(pump_until(|| said().starts_with(&format!("That is in the box \u{201c}{}\u{201d}, at /usr/include/stdio.h:", real.name)), 10_000), "{}", said());
    buffer.undo();
    window.apply_filter("cat; echo \"// by $(id -un) in $CONTAINER_ID for $INDIEDIT_FILE_NAME\"");
    let filtered = format!("// by {user} in {} for ma in.c\n", real.name);
    assert!(pump_until(|| editor.text().ends_with(&filtered), 10_000), "{:?} {}", editor.text(), said());
    buffer.undo();

    let marker = format!("6{:05}.75", std::process::id() % 100_000);
    set_commands(&project, &format!("sleep {marker} & sleep {marker} & echo started; wait"), "");
    activate(&window, "build");
    assert!(pump_until(|| build_now(&window).output.ends_with("started\n"), 10_000), "{}", build_now(&window).status);
    let started = std::time::Instant::now();
    activate(&window, "stop");
    let output = window.imp().build_output.borrow().clone().unwrap();
    assert!(pump_until(|| !output.is_running(), 10_000));
    println!("stopped in {:?}", started.elapsed());
    assert_eq!(output.status.text(), format!("Build stopped in {}.", real.name));
    assert!(pump_until(|| !runs(&marker), 3000), "left running in the box");

    // A terminal: the folder, colours, resizing, Ctrl-C, and Ctrl-P, which
    // Podman would keep for itself.
    window.new_terminal();
    let panel = window.imp().terminal.borrow().clone().unwrap();
    let target = in_box(&real.name, &real.id);
    assert!(pump_until(|| panel.has_terminal(&target), 10_000));
    let shell = panel.last_terminal_for_test();
    let type_in = |text: &str| shell.feed_child(text.as_bytes());
    let shows = |text: &str| pump_until(|| terminal_text(&shell).replace('\n', "").contains(text), 5000);
    pump(500);
    type_in("clear; echo at $PWD; echo $TERM $(tput colors) on $CONTAINER_ID\n");
    assert!(shows(&format!("at {}", project.display())), "{}", terminal_text(&shell));
    assert!(shows(&format!("xterm-256color 256 on {}", real.name)), "{}", terminal_text(&shell));
    for (width, height) in [(1100, 900), (800, 700)] {
        window.set_default_size(width, height);
        pump(400);
        type_in("clear; echo size $(stty size)\n");
        let size = format!("size {} {}", shell.row_count(), shell.column_count());
        assert!(shows(&size), "not {size}: {}", terminal_text(&shell));
    }
    type_in("clear; sleep 300\n");
    pump(400);
    type_in("\x03");
    pump(200);
    type_in("echo ended with $?\n");
    assert!(shows("ended with 130"), "{}", terminal_text(&shell));
    type_in("clear\n");
    pump(300);
    type_in("\x10\x10");
    assert!(shows("echo ended with $?"), "Ctrl-P twice: {}", terminal_text(&shell));
    type_in("\x03");
    // Ctrl-C throws away what is typed right after it.
    pump(300);
    type_in(&format!("sleep {marker}\n"));
    assert!(pump_until(|| runs(&marker), 5000));

    // A build, a program and a terminal, all running when the window closes.
    set_commands(&project, &format!("sleep {marker} & sleep {marker} & echo started; wait"), &format!("sleep {marker}"));
    activate(&window, "build");
    assert!(pump_until(|| build_now(&window).output.ends_with("started\n"), 10_000));
    activate(&window, "run");
    assert!(pump_until(|| panel.program_running(), 10_000));
    pump(300);
    window.close_without_asking();
    assert!(pump_until(|| !runs(&marker), 5000), "left running in the box after closing");
    assert!(question().is_empty());
}

/// The window in a real Flatpak, when the tests run in one: this computer's
/// compiler, shell, Git, language server, debugger and dictionaries, none of
/// which the Flatpak has.
pub(super) fn check_real_flatpak() {
    use crate::execution::host;
    use vte4::prelude::TerminalExt;
    if !host::is_outside() {
        return;
    }
    let tree = TempTree::new(&[]);
    crate::config::use_config_dir(tree.path().join("config"));
    let outside = |line: &str| {
        let said = host::command("sh", tree.path(), &[]).args(["-c", line]).output().unwrap();
        assert!(said.status.success(), "{line}: {}", String::from_utf8_lossy(&said.stderr));
        String::from_utf8_lossy(&said.stdout).trim().to_string()
    };
    for program in ["gcc", "git", "clangd", "gdb"] {
        assert!(!Path::new("/usr/bin").join(program).exists(), "the Flatpak has its own {program}");
        println!("{program}: {:?}", crate::execution::programs::which(program));
    }
    let dictionaries = crate::editor::spelling::dictionary_folders();
    println!("dictionaries in {:?}", crate::editor::spelling::installed_in(&dictionaries).first().map(|d| d.aff.clone()));
    assert_eq!(host::user_folder("XDG_CONFIG_HOME", ".config"), Some(dirs::home_dir().unwrap().join(".config")));

    let text = "#include <stdio.h>\nint twice(int n) {\n  int m = n * 2;\n  return m;\n}\nint main(void) {\n  printf(\"said %d\\n\", twice(21));\n  return 0;\n}\n";
    tree.write("app/main.c", text);
    tree.write("app/compile_flags.txt", "-Wall\n");
    let project = tree.path().join("app");
    outside("cd app && git init -q -b trunk && git add . && git -c user.name=T -c user.email=t@example.com commit -qm one");
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.realflatpak");
    app.set_flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk4::gio::Cancellable::NONE).unwrap();
    let window = MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.set_default_size(1100, 760);
    window.present();
    crate::lsp::manager().use_servers_in(crate::execution::programs::search_path());
    window.open_file(&project.join("main.c"));
    let editor = window.current_editor().unwrap();
    question();
    let note = || crate::lsp::manager().status(&editor).unwrap_or_default();
    assert!(pump_until(|| note() == "clangd", 20_000), "{}", note());
    assert_eq!(crate::editor::git::branch(&project).as_deref(), Some("trunk"));

    // Go to Definition into this computer's headers.
    let buffer = editor.text_buffer().unwrap();
    buffer.place_cursor(&buffer.iter_at_line_offset(6, 4).unwrap());
    activate(&window, "go-to-definition");
    let header = Path::new("/run/host/usr/include/stdio.h").to_path_buf();
    assert!(pump_until(|| window.open_paths().contains(&header), 10_000), "{:?} {}", window.open_paths(), window.status_bar_for_test().notice_text());
    // So is a system file.
    window.open_file(Path::new("/etc/passwd"));
    assert_eq!(window.current_editor().unwrap().text().trim(), outside("cat /etc/passwd"));
    window.open_file(&project.join("main.c"));

    set_commands(&project, "gcc -g -o main %f && ./main && echo $SHELL $container", "");
    let started = std::time::Instant::now();
    let built = build(&window);
    println!("built in {:?}: {}", started.elapsed(), built.status);
    assert!(built.output.ends_with(&format!("\nsaid 42\n{}\n", outside("echo $SHELL"))), "{}\n{}", built.status, built.output);
    set_commands(&project, "gcc -c missing.c", "");
    assert!(build(&window).status.starts_with("Build failed (exit code 1)"), "{}", build_now(&window).status);
    let marker = format!("6{:05}.35", std::process::id() * 1000 % 90_000 + (started.elapsed().subsec_micros() % 1000));
    set_commands(&project, &format!("sleep {marker} & sleep {marker} & echo started; wait"), &format!("echo running; sleep {marker}"));
    activate(&window, "build");
    assert!(pump_until(|| build_now(&window).output.ends_with("started\n"), 10_000));
    assert!(runs(&marker));
    activate(&window, "stop");
    let output = window.imp().build_output.borrow().clone().unwrap();
    assert!(pump_until(|| !output.is_running(), 10_000));
    assert_eq!(output.status.text(), "Build stopped.");
    assert!(pump_until(|| !runs(&marker), 3000), "left running outside");
    window.apply_filter("cat > /dev/null; echo \"$INDIEDIT_FILE_NAME $(command -v gcc)\"");
    assert!(pump_until(|| editor.text() == "main.c /usr/bin/gcc\n", 10_000), "{:?}", editor.text());
    buffer.undo();
    assert_eq!(editor.text(), text);

    // GDB, on the breakpoint, with the program left when it is stopped.
    editor.toggle_breakpoint_at(3);
    let launch = Launch { program: "main".into(), build_first: false, ..Default::default() };
    window.launch_debugger(project.clone(), launch.clone());
    status_is(&window, paused, "not paused");
    assert_eq!(editor.execution_line(), Some(4));
    activate(&window, "debug-stop");
    status_is(&window, |s| s.is_none(), "not stopped");

    // The terminal the panel starts with is a full one.
    let panel = window.imp().terminal.borrow().clone().unwrap();
    panel.set_visible(true);
    pump(300);
    window.new_terminal();
    pump(800);
    let shell = panel.last_terminal_for_test();
    let type_in = |text: &str| shell.feed_child(text.as_bytes());
    let shows = |text: &str| pump_until(|| terminal_text(&shell).replace('\n', "").contains(text), 5000);
    let expect = |text: &str| assert!(shows(text), "not {text:?}: {}", terminal_text(&shell));
    type_in("clear; echo $TERM $(tput colors) $0 at $PWD; echo to-tty > /dev/tty; echo jobs $-\n");
    expect("xterm-256color 256");
    expect(&format!("at {}", dirs::home_dir().unwrap().display()));
    expect("to-tty");
    window.set_default_size(900, 700);
    pump(400);
    type_in("clear; echo size $(stty size)\n");
    expect(&format!("size {} {}", shell.row_count(), shell.column_count()));
    type_in("clear; sleep 300\n");
    pump(400);
    type_in("\x03");
    pump(300);
    type_in("echo ended with $?\n");
    expect("ended with 130");
    type_in("clear; sleep 301\n");
    pump(400);
    type_in("\x1a");
    expect("Stopped");
    type_in("kill -9 %1; clear\n");
    pump(300);
    type_in(&format!("sleep {marker}\n"));
    assert!(pump_until(|| runs(&marker), 5000));

    // All of it going when the window closes.
    activate(&window, "build");
    assert!(pump_until(|| build_now(&window).output.ends_with("started\n"), 10_000));
    activate(&window, "run");
    assert!(pump_until(|| panel.program_running(), 10_000));
    let run = panel.run_terminal().unwrap();
    assert!(pump_until(|| terminal_text(&run).contains("running"), 5000), "{}", terminal_text(&run));
    window.launch_debugger(project.clone(), launch);
    status_is(&window, paused, "not paused the second time");
    window.close_without_asking();
    drop((window, panel, shell, run));
    assert!(pump_until(|| !runs(&marker), 5000), "left running outside after closing");
    crate::lsp::manager().stop_all();
    let program = project.join("main").display().to_string();
    let left = || !host::command("pgrep", Path::new("/"), &[]).args(["-f", &format!("^{program}")]).output().unwrap().stdout.is_empty();
    assert!(pump_until(|| !left(), 5000), "the debugged program is left running");
    assert_eq!(question(), "");
}
