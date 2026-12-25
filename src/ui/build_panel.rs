//! The Build tab of the bottom panel. It runs a build command in the
//! background, shows the output as it arrives, and turns the errors and
//! warnings in it into links to the source.

use crate::editor::build::{self, Diagnostic, Severity};
use crate::execution::boxes::Ending;
use crate::execution::{self, Job, Request, Target};
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::io::{self, BufRead, BufReader};
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// How often the panel collects new output.
const POLL_INTERVAL: Duration = Duration::from_millis(40);
/// Lines shown per poll, so a flood of output cannot stall the window.
const LINES_PER_POLL: usize = 2_000;

pub enum ProcessEvent {
    Line(String),
    /// The exit code, or `None` if a signal ended the process.
    Exited(Option<i32>),
    /// The command never ran, for this reason.
    NotStarted(String),
}

/// Start `command` with `sh` in `dir`, on `target`, in a process group of its own so that
/// stopping it also stops whatever it started. Its output and error output
/// arrive merged, in the order written, as [`ProcessEvent`]s.
pub fn spawn_command(target: &Target, command: &str, dir: &Path) -> io::Result<(Job, mpsc::Receiver<ProcessEvent>)> {
    // One pipe for both outputs keeps them in order.
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let (reader, writer) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    let errors = writer.try_clone()?;
    // This process's copies of the write end are closed once the command has
    // started, so the reader sees end-of-file when it finishes.
    let (mut child, job) = execution::start(target, &Request::new(["/bin/sh", "-c", command], dir), |cmd| {
        cmd.stdin(Stdio::null()).stdout(Stdio::from(writer)).stderr(Stdio::from(errors));
    })?;

    let (sender, receiver) = mpsc::channel();
    let started = job.clone();
    let place = target.label().to_string();
    let folder = dir.to_path_buf();
    std::thread::Builder::new().name("build".into()).spawn(move || {
        let mut reader = BufReader::new(std::fs::File::from(reader));
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf).trim_end_matches(['\n', '\r']).to_string();
                    // Keep reading if the panel has gone, so the command is not
                    // blocked writing to a full pipe.
                    let _ = sender.send(ProcessEvent::Line(line));
                }
            }
        }
        let code = child.wait().ok().and_then(|status| status.code());
        let _ = sender.send(match started.ended() {
            Ending::Ran => ProcessEvent::Exited(code),
            Ending::NoFolder => ProcessEvent::NotStarted(format!("the box \u{201c}{place}\u{201d} has no folder {}", folder.display())),
            Ending::NotStarted => ProcessEvent::NotStarted(format!("Podman could not start it in the box \u{201c}{place}\u{201d}")),
        });
    })?;
    Ok((job, receiver))
}

/// A diagnostic whose file was found.
#[derive(Clone, Debug)]
pub struct Found {
    pub diagnostic: Diagnostic,
    pub file: PathBuf,
}

struct Running {
    job: Job,
    poll: glib::SourceId,
    stopping: bool,
}

/// A build waiting for its box to be ready.
struct Waiting {
    /// Set to stop waiting.
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    root: PathBuf,
    parser: build::Parser,
    found: Vec<Found>,
    current: Option<usize>,
    running: Option<Running>,
    waiting: Option<Waiting>,
    target: Target,
    started: Option<Instant>,
    /// Whether the last build finished and succeeded.
    succeeded: bool,
}

/// The output of the latest build, with its errors as links.
pub struct BuildOutput {
    pub widget: gtk4::Box,
    pub(crate) view: gtk4::TextView,
    pub(crate) status: gtk4::Label,
    pub(crate) stop_button: gtk4::Button,
    state: RefCell<State>,
    on_open: RefCell<Option<Box<dyn Fn(&Path, u32, Option<u32>)>>>,
    on_finished: RefCell<Option<Box<dyn Fn()>>>,
}

/// The buffer line of output line `n`: the first line shows the command.
const HEADER_LINES: usize = 1;

impl BuildOutput {
    pub fn new() -> Rc<Self> {
        let status = gtk4::Label::new(Some(&format!(
            "No build yet. Choose {}.",
            crate::app::with_shortcut("Build \u{25b8} Build", "win.build")
        )));
        status.set_xalign(0.0);
        status.set_hexpand(true);
        status.set_ellipsize(pango::EllipsizeMode::End);

        let stop_button = gtk4::Button::from_icon_name("process-stop-symbolic");
        stop_button.set_tooltip_text(Some("Stop the build"));
        stop_button.add_css_class("flat");
        stop_button.set_sensitive(false);

        let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        header.set_margin_start(8);
        header.set_margin_end(4);
        header.append(&status);
        header.append(&stop_button);

        let view = gtk4::TextView::new();
        view.set_editable(false);
        view.set_cursor_visible(false);
        view.set_monospace(true);
        view.set_left_margin(8);
        let buffer = view.buffer();
        let table = buffer.tag_table();
        for tag in [
            gtk4::TextTag::builder().name("command").weight(700).build(),
            gtk4::TextTag::builder().name("error").foreground("#e01b24").build(),
            gtk4::TextTag::builder().name("warning").foreground("#e66100").build(),
            gtk4::TextTag::builder().name("note").foreground("#3584e4").build(),
            gtk4::TextTag::builder().name("link").underline(pango::Underline::Single).build(),
            gtk4::TextTag::builder()
                .name("current")
                .paragraph_background_rgba(&gtk4::gdk::RGBA::new(0.21, 0.52, 0.89, 0.22))
                .build(),
        ] {
            table.add(&tag);
        }
        buffer.create_mark(Some("end"), &buffer.end_iter(), false);

        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_vexpand(true);
        scrolled.set_child(Some(&view));

        let widget = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        widget.append(&header);
        widget.append(&scrolled);

        let output = Rc::new(BuildOutput {
            widget,
            view,
            status,
            stop_button,
            state: RefCell::new(State::default()),
            on_open: RefCell::new(None),
            on_finished: RefCell::new(None),
        });

        let weak = Rc::downgrade(&output);
        output.stop_button.connect_clicked(move |_| {
            if let Some(output) = weak.upgrade() {
                output.stop();
            }
        });

        // A click on an error or warning opens it (unless it ends a drag to
        // select text).
        let click = gtk4::GestureClick::new();
        let weak = Rc::downgrade(&output);
        click.connect_released(move |_, _, x, y| {
            let Some(output) = weak.upgrade() else { return };
            if output.view.buffer().has_selection() {
                return;
            }
            if let Some(index) = output.diagnostic_at(x, y) {
                output.activate(index);
            }
        });
        output.view.add_controller(click);

        // Show a hand over the lines that are links.
        let motion = gtk4::EventControllerMotion::new();
        let weak = Rc::downgrade(&output);
        motion.connect_motion(move |_, x, y| {
            if let Some(output) = weak.upgrade() {
                let cursor = if output.diagnostic_at(x, y).is_some() { "pointer" } else { "text" };
                output.view.set_cursor_from_name(Some(cursor));
            }
        });
        output.view.add_controller(motion);

        output
    }

    /// Be told when a diagnostic is chosen: its file, line, and column.
    pub fn connect_open<F: Fn(&Path, u32, Option<u32>) + 'static>(&self, f: F) {
        self.on_open.replace(Some(Box::new(f)));
    }

    /// Be told when a build ends.
    pub fn connect_finished<F: Fn() + 'static>(&self, f: F) {
        self.on_finished.replace(Some(Box::new(f)));
    }

    /// Whether the last build finished and succeeded.
    pub fn succeeded(&self) -> bool {
        self.state.borrow().succeeded
    }

    pub fn is_running(&self) -> bool {
        let state = self.state.borrow();
        state.running.is_some() || state.waiting.is_some()
    }

    /// The diagnostics found so far whose files exist.
    pub fn found(&self) -> Vec<Found> {
        self.state.borrow().found.clone()
    }

    /// Show that `command` will run in the box `target` once that is ready.
    /// Returns what stops the wait: set by Stop, by another build, and when
    /// the panel goes.
    pub fn wait_for(&self, target: &Target, command: &str) -> Arc<AtomicBool> {
        self.abandon();
        self.show_command(target, command);
        let cancel = Arc::new(AtomicBool::new(false));
        *self.state.borrow_mut() =
            State { waiting: Some(Waiting { cancel: cancel.clone() }), target: target.clone(), ..State::default() };
        self.stop_button.set_sensitive(true);
        self.status.set_text(&format!("Getting the box \u{201c}{}\u{201d} ready\u{2026}", target.label()));
        cancel
    }

    /// Whether the panel still waits for a box, with this to stop it.
    pub fn is_waiting_with(&self, cancel: &Arc<AtomicBool>) -> bool {
        self.state.borrow().waiting.as_ref().is_some_and(|w| Arc::ptr_eq(&w.cancel, cancel))
    }

    /// Where the latest build runs, or was to.
    pub fn place(&self) -> Target {
        self.state.borrow().target.clone()
    }

    /// The build waited for didn't come about: say why.
    pub fn give_up(&self, why: &str) {
        self.state.borrow_mut().waiting.take();
        self.stop_button.set_sensitive(false);
        self.status.set_text(why);
        if let Some(f) = self.on_finished.borrow().as_ref() {
            f();
        }
    }

    /// Start the output with the command, and where it runs if that isn't
    /// this computer.
    fn show_command(&self, target: &Target, command: &str) {
        let buffer = self.view.buffer();
        buffer.set_text("");
        let mut end = buffer.end_iter();
        let place = if target.is_box() { format!("[{}] ", target.label()) } else { String::new() };
        buffer.insert_with_tags_by_name(&mut end, &format!("{}$ {}\n", place, command), &["command"]);
    }

    /// Run `command` in `root`, on `target`, replacing any build in progress.
    pub fn start(self: &Rc<Self>, target: &Target, command: &str, root: &Path) -> io::Result<()> {
        self.abandon();
        self.show_command(target, command);

        let (job, events) = spawn_command(target, command, root)?;
        let orphan = job.clone();
        let weak = Rc::downgrade(self);
        let poll = glib::timeout_add_local(POLL_INTERVAL, move || match weak.upgrade() {
            Some(output) => output.collect(&events),
            None => {
                orphan.stop();
                glib::ControlFlow::Break
            }
        });
        *self.state.borrow_mut() = State {
            root: root.to_path_buf(),
            running: Some(Running { job, poll, stopping: false }),
            started: Some(Instant::now()),
            target: target.clone(),
            ..State::default()
        };
        self.stop_button.set_sensitive(true);
        self.status.set_text(&format!("Building{}: {}", in_box(target), command));
        Ok(())
    }

    /// Stop the build in progress. Its exit is reported as usual.
    pub fn stop(&self) {
        if let Some(waiting) = self.state.borrow().waiting.as_ref() {
            waiting.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(running) = self.state.borrow_mut().running.as_mut() {
            running.stopping = true;
            running.job.stop();
            self.status.set_text("Stopping\u{2026}");
        }
        self.stop_button.set_sensitive(false);
    }

    /// Stop the build in progress and stop listening to it.
    pub fn abandon(&self) {
        if let Some(waiting) = self.state.borrow_mut().waiting.take() {
            waiting.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(running) = self.state.borrow_mut().running.take() {
            running.job.stop();
            running.poll.remove();
        }
    }

    fn collect(&self, events: &mpsc::Receiver<ProcessEvent>) -> glib::ControlFlow {
        let buffer = self.view.buffer();
        let mut shown = 0;
        let mut exit = None;
        while shown < LINES_PER_POLL {
            match events.try_recv() {
                Ok(ProcessEvent::Line(line)) => {
                    self.append(&buffer, &build::strip_ansi(&line));
                    shown += 1;
                }
                Ok(ProcessEvent::Exited(code)) => {
                    exit = Some(code);
                    break;
                }
                Ok(ProcessEvent::NotStarted(why)) => {
                    self.state.borrow_mut().running.take();
                    self.give_up(&format!("The build did not start: {}.", why));
                    return glib::ControlFlow::Break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    exit = Some(None);
                    break;
                }
            }
        }
        if shown > 0 {
            self.view.scroll_mark_onscreen(&buffer.mark("end").unwrap());
        }
        match exit {
            None => {
                self.show_progress();
                glib::ControlFlow::Continue
            }
            Some(code) => {
                self.finish(code);
                glib::ControlFlow::Break
            }
        }
    }

    fn append(&self, buffer: &gtk4::TextBuffer, line: &str) {
        let mut end = buffer.end_iter();
        buffer.insert(&mut end, line);
        buffer.insert(&mut end, "\n");

        let mut state = self.state.borrow_mut();
        let Some(diagnostic) = state.parser.push(line) else { return };
        let Some(file) = build::resolve(&diagnostic.path, &state.root) else { return };
        let colour = match diagnostic.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        };
        let first = buffer.iter_at_line((diagnostic.first_output_line + HEADER_LINES) as i32);
        let location = buffer.iter_at_line((diagnostic.output_line + HEADER_LINES) as i32);
        if let (Some(first), Some(location)) = (first, location) {
            let mut location_end = location;
            location_end.forward_to_line_end();
            buffer.apply_tag_by_name(colour, &first, &location_end);
            buffer.apply_tag_by_name("link", &location, &location_end);
        }
        state.found.push(Found { diagnostic, file });
    }

    fn counts(&self) -> (usize, usize) {
        let state = self.state.borrow();
        let count = |s: Severity| state.found.iter().filter(|f| f.diagnostic.severity == s).count();
        (count(Severity::Error), count(Severity::Warning))
    }

    fn show_progress(&self) {
        let (errors, warnings) = self.counts();
        if errors + warnings > 0 {
            let place = in_box(&self.state.borrow().target);
            self.status.set_text(&format!("Building{}\u{2026} {}", place, tally(errors, warnings)));
        }
    }

    fn finish(&self, code: Option<i32>) {
        let (stopped, seconds) = {
            let mut state = self.state.borrow_mut();
            let stopped = state.running.take().map(|r| r.stopping || r.job.was_stopped()).unwrap_or(false);
            state.succeeded = !stopped && code == Some(0);
            (stopped, state.started.map(|s| s.elapsed().as_secs_f64()).unwrap_or(0.0))
        };
        self.stop_button.set_sensitive(false);
        let (errors, warnings) = self.counts();
        let text = if stopped {
            "Build stopped.".to_string()
        } else {
            match code {
                Some(0) if warnings == 0 => format!("Build succeeded in {:.1} s.", seconds),
                Some(0) => format!("Build succeeded in {:.1} s with {}.", seconds, tally(0, warnings)),
                Some(code) => format!("Build failed (exit code {}) after {:.1} s: {}.", code, seconds, tally(errors, warnings)),
                None => "Build ended by a signal.".to_string(),
            }
        };
        let place = in_box(&self.state.borrow().target);
        let text = if place.is_empty() { text } else { format!("{}{}.", text.trim_end_matches('.'), place) };
        let hint = if errors + warnings > 0 && !stopped { " Click one to open it, or press F8." } else { "" };
        self.status.set_text(&format!("{}{}", text, hint));
        if let Some(f) = self.on_finished.borrow().as_ref() {
            f();
        }
    }

    /// The diagnostic shown at window position (`x`, `y`) of the output.
    fn diagnostic_at(&self, x: f64, y: f64) -> Option<usize> {
        let (bx, by) = self.view.window_to_buffer_coords(gtk4::TextWindowType::Widget, x as i32, y as i32);
        let line = self.view.iter_at_location(bx, by)?.line() as usize;
        let line = line.checked_sub(HEADER_LINES)?;
        self.state.borrow().found.iter().position(|f| {
            (f.diagnostic.first_output_line..=f.diagnostic.output_line).contains(&line)
        })
    }

    /// Go to the next diagnostic (or the previous one), wrapping around, and
    /// open it. Returns false if there are none.
    pub fn step(&self, forward: bool) -> bool {
        let (count, current) = {
            let state = self.state.borrow();
            (state.found.len(), state.current)
        };
        if count == 0 {
            return false;
        }
        let next = match (current, forward) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(i), true) => (i + 1) % count,
            (Some(i), false) => (i + count - 1) % count,
        };
        self.activate(next);
        true
    }

    /// Highlight diagnostic `index` in the output and open it.
    pub fn activate(&self, index: usize) {
        let Some(found) = self.state.borrow().found.get(index).cloned() else { return };
        self.state.borrow_mut().current = Some(index);

        let buffer = self.view.buffer();
        buffer.remove_tag_by_name("current", &buffer.start_iter(), &buffer.end_iter());
        let first = buffer.iter_at_line((found.diagnostic.first_output_line + HEADER_LINES) as i32);
        let last = buffer.iter_at_line((found.diagnostic.output_line + HEADER_LINES) as i32);
        if let (Some(first), Some(mut last)) = (first, last) {
            last.forward_to_line_end();
            buffer.apply_tag_by_name("current", &first, &last);
            let mut first = first;
            self.view.scroll_to_iter(&mut first, 0.1, false, 0.0, 0.0);
        }
        let total = self.state.borrow().found.len();
        let (errors, warnings) = self.counts();
        self.status.set_text(&format!(
            "{} {} of {} ({}): {}",
            match found.diagnostic.severity {
                Severity::Error => "Error",
                Severity::Warning => "Warning",
                Severity::Note => "Note",
            },
            index + 1,
            total,
            tally(errors, warnings),
            found.diagnostic.message
        ));
        if let Some(open) = self.on_open.borrow().as_ref() {
            open(&found.file, found.diagnostic.line, found.diagnostic.column);
        }
    }
}

impl Drop for BuildOutput {
    fn drop(&mut self) {
        self.abandon();
    }
}

/// " in devtools", for a message about a program running there; nothing for
/// this computer.
fn in_box(target: &Target) -> String {
    if target.is_box() { format!(" in {}", target.label()) } else { String::new() }
}

/// "2 errors, 1 warning", or "no errors".
fn tally(errors: usize, warnings: usize) -> String {
    let plural = |n: usize, word: &str| format!("{} {}{}", n, word, if n == 1 { "" } else { "s" });
    match (errors, warnings) {
        (0, 0) => "no errors".to_string(),
        (e, 0) => plural(e, "error"),
        (0, w) => plural(w, "warning"),
        (e, w) => format!("{}, {}", plural(e, "error"), plural(w, "warning")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(command: &str) -> (Vec<String>, Option<i32>) {
        let (_, events) = spawn_command(&Target::Host, command, Path::new("/")).unwrap();
        let mut lines = Vec::new();
        loop {
            match events.recv_timeout(Duration::from_secs(10)).expect("command finishes") {
                ProcessEvent::Line(line) => lines.push(line),
                ProcessEvent::Exited(code) => return (lines, code),
                ProcessEvent::NotStarted(why) => panic!("{why}"),
            }
        }
    }

    #[test]
    fn output_and_errors_arrive_in_order_with_the_exit_code() {
        let (lines, code) = run("echo one; echo two >&2; echo three; exit 3");
        assert_eq!(lines, vec!["one", "two", "three"]);
        assert_eq!(code, Some(3));
    }

    #[test]
    fn commands_run_in_the_given_folder() {
        let (lines, code) = run("pwd");
        assert_eq!((lines, code), (vec!["/".to_string()], Some(0)));
    }

    #[test]
    fn stopping_ends_everything_the_command_started() {
        // A marker no other process would have.
        let marker = format!("sleep 3{}.5", std::process::id() % 10_000);
        let (job, events) = spawn_command(&Target::Host, &format!("{marker} & {marker}; wait"), Path::new("/")).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        job.stop();
        let mut exited = None;
        while let Ok(event) = events.recv_timeout(Duration::from_secs(5)) {
            if let ProcessEvent::Exited(code) = event {
                exited = Some(code);
                break;
            }
        }
        assert_eq!(exited, Some(None), "the shell should end by the signal");
        let left = std::process::Command::new("pgrep").args(["-f", &marker]).output().unwrap();
        assert!(left.stdout.is_empty(), "left running: {}", String::from_utf8_lossy(&left.stdout));
    }

    #[test]
    fn tallies() {
        assert_eq!(tally(0, 0), "no errors");
        assert_eq!(tally(1, 0), "1 error");
        assert_eq!(tally(2, 1), "2 errors, 1 warning");
        assert_eq!(tally(0, 3), "3 warnings");
    }
}
