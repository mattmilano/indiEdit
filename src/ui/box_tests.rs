//! App Boxes in the window, with stand-ins for Podman and Distrobox:
//! choosing a box, building and running in it, and every way it can fail.

use super::main_window::{MainWindow, SHOWN_MESSAGES};
use super::widget_tests::{pump, pump_until};
use crate::config::{tools, BuildCommands, Settings};
use crate::editor::build::Commands;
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
    assert!(pump_until(|| !output.is_running(), 15_000), "still building: {}", output.status.text());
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
    let found = std::process::Command::new("pgrep").args(["-f", &format!("^sleep {marker}$")]).output().unwrap();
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
    type_in("clear; echo at $PWD; echo $TERM $(tput colors) on $CONTAINER_ID$(uname -n | cut -c1-3)\n");
    assert!(shows(&format!("at {}", project.display())), "{}", terminal_text(&shell));
    assert!(shows("xterm-256color 256 on"), "{}", terminal_text(&shell));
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
