//! Debugging a real program with GDB (when GDB 14 or later is installed):
//! a breakpoint hit, the stack and variables, stepping, evaluating, and
//! running to the end; and the same from the window, with its marks.

use super::widget_tests::{pump, pump_until};
use super::MainWindow;
use crate::config::Settings;
use crate::debug::adapters::{self, Adapter, Kind, Launch};
use crate::debug::session::{Report, Session, Status};
use crate::execution::Target;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

const PROGRAM: &str = "#include <stdio.h>

int square(int n) {
    int result = n * n;
    return result;
}

int main(void) {
    int total = 0;
    for (int i = 1; i <= 3; i++) {
        total += square(i);
    }
    printf(\"total %d\\n\", total);
    return 0;
}
";

/// A folder with the program built with debugging information, or none if
/// there is no compiler or no new enough GDB.
fn built() -> Option<(super::test_support::TempTree, PathBuf)> {
    let tree = super::test_support::TempTree::new(&[]);
    tree.write("prog.c", PROGRAM);
    let program = tree.path().join("prog");
    let compiled = std::process::Command::new("cc")
        .args(["-g", "-O0", "-o"])
        .arg(&program)
        .arg(tree.path().join("prog.c"))
        .status()
        .is_ok_and(|s| s.success());
    let gdb = adapters::for_program(&Target::Host, &program).is_ok_and(|a| a.kind == Kind::Gdb);
    if !compiled || !gdb {
        eprintln!("skipping the debugger checks: no C compiler, or no GDB 14 or later");
        return None;
    }
    Some((tree, program))
}

fn wait<T: 'static>(future: impl std::future::Future<Output = T> + 'static) -> T {
    let result: Rc<RefCell<Option<T>>> = Rc::default();
    let slot = result.clone();
    glib::MainContext::default().spawn_local(async move {
        slot.replace(Some(future.await));
    });
    assert!(pump_until(|| result.borrow().is_some(), 20_000), "timed out");
    let value = result.borrow_mut().take().unwrap();
    value
}

pub(super) fn check_debug_session() {
    let Some((tree, program)) = built() else { return };
    let source = tree.path().join("prog.c");
    let adapter = adapters::for_program(&Target::Host, &program).unwrap();
    let launch = Launch { program: program.to_string_lossy().to_string(), build_first: false, ..Default::default() };
    let output: Rc<RefCell<String>> = Rc::default();
    let heard = output.clone();
    let mut breakpoints = crate::debug::session::Breakpoints::new();
    breakpoints.insert(source.clone(), vec![4]);
    let root = tree.path().to_path_buf();
    let session = wait(async move {
        Session::start(&Target::Host, adapter, &launch, &root, &breakpoints, move |_, report| {
            if let Report::Output(_, text) = report {
                heard.borrow_mut().push_str(text);
            }
        })
        .await
    })
    .expect("started");
    let paused = |s: &Session| matches!(s.status(), Status::Paused { .. });
    assert!(pump_until(|| paused(&session), 20_000), "{:?}", session.status());
    let frames = session.frames();
    assert_eq!(frames[0].name, "square");
    assert_eq!(frames[0].line, 4);
    assert_eq!(frames[0].path.as_deref(), Some(source.as_path()));
    assert_eq!(frames[1].name, "main");
    let s = session.clone();
    let scopes = wait(async move { s.scopes(frames[0].id).await }).unwrap();
    let arguments = scopes.iter().find(|(name, _)| name.contains("Argument")).expect("arguments").1;
    let s = session.clone();
    let variables = wait(async move { s.variables(arguments).await }).unwrap();
    assert_eq!((variables[0].name.as_str(), variables[0].value.as_str()), ("n", "1"));
    // A step.
    let s = session.clone();
    wait(async move { s.step_over().await }).unwrap();
    assert!(pump_until(|| paused(&session) && session.frames().first().is_some_and(|f| f.line == 5), 20_000));
    let s = session.clone();
    let frame = session.frames()[0].id;
    let printed = wait(async move { s.evaluate("print n * 10", Some(frame)).await }).unwrap();
    assert!(printed.contains("10") || output.borrow().contains("10"), "{printed:?} / {:?}", output.borrow());
    // No breakpoints any more: to the end.
    let s = session.clone();
    let path = source.clone();
    wait(async move { s.set_breakpoints(&path, &[]).await }).unwrap();
    let s = session.clone();
    wait(async move { s.continue_().await }).unwrap();
    assert!(pump_until(|| session.status() == Status::Ended(Some(0)), 20_000), "{:?}", session.status());
    assert!(output.borrow().contains("total 14"), "{:?}", output.borrow());
    pump(400);
}

/// A debugger that refuses to launch the program (as Delve does with one that
/// doesn't compile) says why at once, rather than after the time it has to
/// get ready.
pub(super) fn check_refused_launch() {
    let Some(python) = crate::execution::programs::which("python3") else { return };
    let tree = super::test_support::TempTree::new(&["prog.py"]);
    let refuse = r#"
import json, sys
while True:
    size = 0
    while (line := sys.stdin.buffer.readline().strip()):
        size = int(line.split(b":")[1])
    if not size:
        break
    asked = json.loads(sys.stdin.buffer.read(size))
    answer = {"seq": 1, "type": "response", "request_seq": asked["seq"], "command": asked["command"], "success": asked["command"] != "launch"}
    if asked["command"] == "launch":
        answer["body"] = {"error": {"id": 3000, "format": "Failed to launch: it does not compile"}}
    data = json.dumps(answer).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(data) + data)
    sys.stdout.flush()
"#;
    tree.write("refuse.py", refuse);
    let command = vec![python.display().to_string(), tree.path().join("refuse.py").display().to_string()];
    let adapter = Adapter { kind: Kind::Debugpy, command };
    let launch = Launch { program: "prog.py".into(), build_first: false, ..Default::default() };
    let root = tree.path().to_path_buf();
    let started = std::time::Instant::now();
    let refused = wait(async move { Session::start(&Target::Host, adapter, &launch, &root, &Default::default(), |_, _| {}).await.err() });
    assert_eq!(refused.as_deref(), Some("Failed to launch: it does not compile"));
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
}

/// A Go program with Delve, which speaks its protocol over a socket only
/// (when Go and Delve are installed).
pub(super) fn check_go_debugging() {
    let tree = super::test_support::TempTree::new(&[]);
    tree.write("go.mod", "module example\n\ngo 1.21\n");
    tree.write("main.go", "package main\n\nfunc main() {\n\tfour := 4\n\tprintln(\"four\", four)\n}\n");
    let Ok(adapter) = adapters::for_program(&Target::Host, tree.path()) else {
        eprintln!("skipping the Go debugger check: no Delve");
        return;
    };
    assert_eq!(adapter.kind, Kind::Delve);
    if crate::execution::programs::which("go").is_none() {
        eprintln!("skipping the Go debugger check: no Go");
        return;
    }
    let launch = Launch { program: ".".into(), build_first: false, ..Default::default() };
    let mut breakpoints = crate::debug::session::Breakpoints::new();
    breakpoints.insert(tree.path().join("main.go"), vec![5]);
    let output: Rc<RefCell<String>> = Rc::default();
    let heard = output.clone();
    let root = tree.path().to_path_buf();
    let session = wait(async move {
        Session::start(&Target::Host, adapter, &launch, &root, &breakpoints, move |_, report| {
            if let Report::Output(_, text) = report {
                heard.borrow_mut().push_str(text);
            }
        })
        .await
    })
    .unwrap();
    assert!(pump_until(|| matches!(session.status(), Status::Paused { .. }), 60_000), "{:?} {}", session.status(), output.borrow());
    assert_eq!(session.frames()[0].line, 5);
    let s = session.clone();
    wait(async move { s.continue_().await }).unwrap();
    // (Delve doesn't say with what exit code.)
    assert!(pump_until(|| matches!(session.status(), Status::Ended(_)), 20_000), "{:?}", session.status());
    assert!(output.borrow().contains("four 4"), "{:?}", output.borrow());
    pump(400);
}

pub(super) fn check_debugging_in_window() {
    let Some((tree, program)) = built() else { return };
    let source = tree.path().join("prog.c");
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.debugtest");
    app.set_flags(gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let window = MainWindow::new(&app, &Settings::default());
    window.present();
    pump(200);
    window.open_file(&source);
    let editor = window.current_editor().unwrap();
    // A breakpoint in square's body; kept when the file is closed and opened.
    editor.toggle_breakpoint_at(3);
    assert_eq!(editor.breakpoint_lines(), [4]);
    assert_eq!(window.all_breakpoints().get(&source), Some(&vec![4]));

    let launch = Launch { program: program.to_string_lossy().to_string(), build_first: false, ..Default::default() };
    window.launch_debugger(tree.path().to_path_buf(), launch);
    let paused = || matches!(window.debug_status_for_test(), Some(Status::Paused { .. }));
    assert!(pump_until(paused, 20_000), "{:?}", window.debug_status_for_test());
    // Shown where it is: the line marked, the stack and variables listed.
    assert_eq!(editor.execution_line(), Some(4));
    let panel = window.debug_panel_for_test();
    assert!(panel.status_text().starts_with("Paused at a breakpoint in square (prog.c:4)"), "{}", panel.status_text());
    assert!(pump_until(|| panel.shown_variables().iter().any(|(_, name, value)| name == "n" && value == "1"), 5000), "{:?}", panel.shown_variables());
    // Stepping out returns to main, with the line marked there.
    gio::prelude::ActionGroupExt::activate_action(&window, "debug-step-out", None);
    assert!(pump_until(|| paused() && editor.execution_line().is_some_and(|l| l == 11), 20_000), "{:?}", editor.execution_line());
    // Stopping ends it, and the mark goes.
    gio::prelude::ActionGroupExt::activate_action(&window, "debug-stop", None);
    assert!(pump_until(|| window.debug_status_for_test().is_none(), 20_000));
    assert_eq!(editor.execution_line(), None);
    window.destroy();
    pump(200);
}
