//! The window's side of App Boxes: which place the current document's tools
//! run in, the status bar's button to choose another, and getting a box
//! ready before something runs in it. What a box can't do is never done on
//! this computer instead, unless the user says so.

use super::box_picker::BoxPicker;
use super::main_window::MainWindow;
use crate::config::tools;
use crate::execution::boxes::{self, Problem};
use crate::execution::{self, Target};
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::rc::Rc;
use std::sync::Arc;

/// What the user says to do about a box that can't be used.
enum Answer {
    Cancel,
    OnThisComputer,
    /// Try again, or with a box made again, use that.
    GoOn,
}

#[cfg(test)]
thread_local! {
    static ANSWERS: std::cell::RefCell<std::collections::VecDeque<usize>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

/// What is about to run, for the questions about it.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Purpose {
    Build,
    Run,
    Terminal,
    Start,
}

impl MainWindow {
    /// The document in front, or without one, the folder open: what decides
    /// which project's choice counts.
    fn tools_path(&self) -> PathBuf {
        let (root, document, _) = self.build_context();
        document.unwrap_or(root)
    }

    /// Where the current project's tools run.
    pub(crate) fn tools_target(&self) -> Target {
        tools::target_for(&self.tools_path())
    }

    /// The folder a choice made now is for.
    fn tools_folder(&self) -> PathBuf {
        let (root, document, _) = self.build_context();
        let project = self.project_for(document.as_deref()).map(|p| p.root());
        tools::folder_for(document.as_deref().unwrap_or(&root), project.as_deref(), &root)
    }

    /// Bring the status bar's Tools button up to date. It shows only where
    /// there can be boxes, or for a project that uses one.
    pub(crate) fn update_tools_button(&self) {
        let Some(status_bar) = self.imp().status_bar.borrow().clone() else { return };
        let target = self.tools_target();
        let remote = crate::editor::remote::is_cache_path(&self.tools_path());
        let shown = target.is_box() || (boxes::installed() && !remote);
        status_bar.update_tools(shown.then(|| target.label()));
    }

    /// List the places the current project's tools can run, over the
    /// status bar's button.
    pub(crate) fn show_box_picker(&self) {
        let Some(anchor) = self.imp().status_bar.borrow().as_ref().and_then(|b| b.tools_button()) else { return };
        let folder = self.tools_folder();
        let target = self.tools_target();
        let window = self.downgrade();
        let chosen_for = folder.clone();
        let starting = self.downgrade();
        let start = target.clone();
        let picker = BoxPicker::new(
            &folder,
            &target,
            move |target| {
                if let Some(window) = window.upgrade() {
                    window.choose_tools(&chosen_for, &target);
                }
            },
            move || {
                if let Some(window) = starting.upgrade() {
                    window.start_box(&start);
                }
            },
            welcome_program().map(|program| Box::new(move || open_welcome(&program)) as Box<dyn Fn()>),
        );
        crate::utils::remove_once_closed(&picker.popover);
        picker.popover.set_parent(&anchor);
        picker.popover.set_position(gtk4::PositionType::Top);
        picker.popover.popup();
        let filling = Rc::downgrade(&picker);
        self.imp().box_picker.replace(Some(picker));
        glib::MainContext::default().spawn_local(async move {
            let listing = gio::spawn_blocking(boxes::list).await;
            if let (Some(picker), Ok(listing)) = (filling.upgrade(), listing) {
                picker.fill(listing);
            }
        });
    }

    /// Run the tools of the project in `folder` in `target` from now on.
    pub(crate) fn choose_tools(&self, folder: &Path, target: &Target) {
        if let Err(e) = tools::choose(folder, target) {
            self.show_message("Tools", &format!("The choice could not be saved: {e}"));
            return;
        }
        self.update_tools_button();
        crate::lsp::manager().place_changed(folder, self.current_editor().as_ref());
    }

    fn start_box(&self, target: &Target) {
        self.when_ready(target, None, Purpose::Start, Arc::default(), |window, target| {
            window.notice(&format!("The box \u{201c}{}\u{201d} is running", target.label()));
        }, |_, _| {});
    }

    /// Get `target` ready for something to run in `dir`, starting its box
    /// if need be, and then do `go` with where to run. If the box can't be
    /// used, ask what to do: `go` is told to use this computer only if the
    /// user says so. When nothing comes of it, `gave_up` is told why.
    /// `cancel` (and Build ▸ Stop) stops the wait.
    pub(super) fn when_ready(
        &self,
        target: &Target,
        dir: Option<&Path>,
        purpose: Purpose,
        cancel: Arc<AtomicBool>,
        go: impl Fn(&MainWindow, &Target) + 'static,
        gave_up: impl Fn(&MainWindow, &Problem) + 'static,
    ) {
        if !target.is_box() {
            go(self, target);
            return;
        }
        self.imp().box_waits.borrow_mut().push(cancel.clone());
        let window = self.downgrade();
        let (mut target, dir) = (target.clone(), dir.map(PathBuf::from));
        let path = self.tools_path();
        glib::MainContext::default().spawn_local(async move {
            let outcome = loop {
                let Some(waiting) = window.upgrade().map(|w| w.say_box_is_starting(&target)) else { return };
                let ready = execution::ready(&target, dir.as_deref(), true, cancel.clone()).await;
                drop(waiting);
                let Some(window) = window.upgrade() else { return };
                let problem = match ready {
                    Ok(()) => {
                        crate::lsp::manager().box_ready(&target);
                        break Ok(target);
                    }
                    Err(Problem::Cancelled) => break Err(Problem::Cancelled),
                    Err(problem) => problem,
                };
                match window.ask_about_box(&target, &problem, purpose).await {
                    Answer::Cancel => break Err(problem),
                    Answer::OnThisComputer => break Ok(Target::Host),
                    Answer::GoOn => {
                        if let Problem::Recreated(new) = &problem {
                            target = Target::Box { name: new.name.clone(), id: new.id.clone() };
                            window.choose_tools(&tools::folder_for(&path, None, &path), &target);
                        }
                    }
                }
            };
            let Some(window) = window.upgrade() else { return };
            let stopped = cancel.swap(true, Ordering::Relaxed);
            window.imp().box_waits.borrow_mut().retain(|c| !Arc::ptr_eq(c, &cancel));
            match outcome {
                Ok(target) if !stopped => go(&window, &target),
                Ok(_) => gave_up(&window, &Problem::Cancelled),
                Err(problem) => gave_up(&window, &problem),
            }
        });
    }

    /// Say in the status bar that a box is starting, for as long as the
    /// result is kept. One that runs already is ready before this says so.
    fn say_box_is_starting(&self, target: &Target) -> Rc<()> {
        let window = self.downgrade();
        let name = target.label().to_string();
        let kept = Rc::new(());
        let waiting = Rc::downgrade(&kept);
        let mut said = 0;
        glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
            let (Some(window), Some(_)) = (window.upgrade(), waiting.upgrade()) else { return glib::ControlFlow::Break };
            if said % 10 == 0 {
                window.notice(&format!("Starting \u{201c}{name}\u{201d}\u{2026} The first time can take a few minutes"));
            }
            said += 1;
            glib::ControlFlow::Continue
        });
        kept
    }

    /// Stop waiting for boxes.
    pub(super) fn stop_waiting_for_boxes(&self) {
        for cancel in self.imp().box_waits.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Ask what to do about a box that can't be used.
    async fn ask_about_box(&self, target: &Target, problem: &Problem, purpose: Purpose) -> Answer {
        let on = match purpose {
            Purpose::Build | Purpose::Run => "Run on This Computer",
            Purpose::Terminal => "Open on This Computer",
            Purpose::Start => "",
        };
        let go_on = if matches!(problem, Problem::Recreated(_)) { "Use the New Box" } else { "Try Again" };
        let mut buttons = vec!["Cancel"];
        if !on.is_empty() {
            buttons.push(on);
        }
        buttons.push(go_on);
        let title = format!("The Box \u{201c}{}\u{201d} Can\u{2019}t Be Used", target.label());
        let mut detail = problem.explain(target.label());
        if !on.is_empty() {
            detail.push_str(&format!(
                "\n\nNothing has run. \u{201c}{on}\u{201d} is for this once; to change where this project\u{2019}s tools run, use Tools in the status bar."
            ));
        }
        #[cfg(test)]
        {
            super::main_window::SHOWN_MESSAGES.with(|m| m.borrow_mut().push(format!("{title}: {detail}")));
            if let Some(n) = ANSWERS.with(|a| a.borrow_mut().pop_front()) {
                return answer_for(buttons[n]);
            }
        }
        let last = buttons.len() as i32 - 1;
        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(title)
            .detail(detail)
            .buttons(buttons.clone())
            .cancel_button(0)
            .default_button(last)
            .build();
        match dialog.choose_future(Some(self)).await {
            Ok(n) => answer_for(buttons.get(n as usize).copied().unwrap_or("Cancel")),
            Err(_) => Answer::Cancel,
        }
    }

    /// What a click on the language server's name shows: every problem it
    /// and the others report; or, when the project's box has no server for
    /// the document, that, with a terminal there to install one from.
    pub(crate) fn show_server_status(&self) {
        let missing = self.current_editor().and_then(|e| crate::lsp::manager().missing_in_box(&e));
        let Some((target, names)) = missing else {
            self.show_problems();
            return;
        };
        self.offer_terminal(
            &target,
            &format!("No Language Server in \u{201c}{}\u{201d}", target.label()),
            &format!(
                "None of these is installed there: {}. Once one is, use Code \u{25b8} Restart Language Server.",
                names.join(", ")
            ),
        );
    }

    /// Say that something isn't installed in the box `target`, and offer to
    /// open a terminal there. Nothing is installed by itself.
    pub(super) fn offer_terminal(&self, target: &Target, title: &str, detail: &str) {
        let open = format!("Open a Terminal in {}", target.label());
        let window = self.downgrade();
        let answer = move |n: usize| {
            if let (1, Some(window)) = (n, window.upgrade()) {
                window.new_terminal();
            }
        };
        #[cfg(test)]
        {
            super::main_window::SHOWN_MESSAGES.with(|m| m.borrow_mut().push(format!("{title}: {detail}")));
            if let Some(n) = ANSWERS.with(|a| a.borrow_mut().pop_front()) {
                answer(n);
                return;
            }
        }
        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(title)
            .detail(detail)
            .buttons(["Close", open.as_str()])
            .cancel_button(0)
            .default_button(1)
            .build();
        dialog.choose(Some(self), gio::Cancellable::NONE, move |result| answer(result.unwrap_or(0) as usize));
    }

    /// Open a terminal where the current project's tools run, in its folder.
    pub(crate) fn new_terminal(&self) {
        let target = self.tools_target();
        let (root, _, _) = self.build_context();
        let dir = root.clone();
        self.when_ready(&target, Some(&dir), Purpose::Terminal, Arc::default(), move |window, target| {
            if let Some(terminal) = window.imp().terminal.borrow().as_ref() {
                terminal.open_terminal(target, &root);
                terminal.set_visible(true);
            }
        }, |_, _| {});
    }

    #[cfg(test)]
    pub(crate) fn forget_answers_for_test() {
        ANSWERS.with(|a| a.borrow_mut().clear());
    }

    /// How the next questions about boxes are answered (by button), for tests.
    #[cfg(test)]
    pub(crate) fn answer_box_questions_for_test(answers: &[usize]) {
        ANSWERS.with(|a| a.borrow_mut().extend(answers));
    }
}

fn answer_for(button: &str) -> Answer {
    match button {
        "Cancel" => Answer::Cancel,
        "Try Again" | "Use the New Box" => Answer::GoOn,
        _ => Answer::OnThisComputer,
    }
}

/// IndomitusOS's welcome program, which can set boxes up, where there is one.
fn welcome_program() -> Option<PathBuf> {
    execution::programs::which("indomitusos-welcome")
}

fn open_welcome(program: &Path) {
    let mut command = execution::host::command(program, Path::new("/"), &[]);
    match command.args(["--page", "boxes"]).stdin(std::process::Stdio::null()).spawn() {
        // Waited for, so that it doesn't stay behind as a process that ended.
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => log::warn!("Could not open {}: {}", program.display(), e),
    }
}
