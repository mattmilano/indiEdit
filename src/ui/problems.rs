//! The Problems tab of the bottom panel: every problem the language
//! servers report, in every file, with a count. Double-click (or Enter)
//! opens one; F8 and Shift+F8 go through them.

use crate::lsp::manager::Problem;
use crate::lsp::protocol::Severity;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

type OpenHandler = Box<dyn Fn(&Problem)>;

pub struct ProblemsPanel {
    pub widget: gtk4::Box,
    summary: gtk4::Label,
    list: gtk4::ListBox,
    problems: RefCell<Vec<Problem>>,
    on_open: RefCell<Option<OpenHandler>>,
}

impl ProblemsPanel {
    pub fn new() -> Rc<Self> {
        install_css();
        let widget = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        widget.add_css_class("problems");
        let summary = gtk4::Label::new(Some("No problems"));
        summary.set_xalign(0.0);
        summary.set_margin_start(8);
        summary.set_margin_top(4);
        summary.set_margin_bottom(4);
        summary.add_css_class("dim-label");
        widget.append(&summary);
        let list = gtk4::ListBox::new();
        list.set_selection_mode(gtk4::SelectionMode::Browse);
        list.set_activate_on_single_click(false);
        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_vexpand(true);
        scrolled.set_hscrollbar_policy(gtk4::PolicyType::Never);
        scrolled.set_child(Some(&list));
        widget.append(&scrolled);
        let panel = Rc::new(ProblemsPanel {
            widget,
            summary,
            list,
            problems: RefCell::new(Vec::new()),
            on_open: RefCell::new(None),
        });
        let weak = Rc::downgrade(&panel);
        panel.list.connect_row_activated(move |_, row| {
            if let Some(panel) = weak.upgrade() {
                panel.open(row.index().max(0) as usize);
            }
        });
        panel
    }

    /// Call `f` with the problem chosen.
    pub fn connect_open(&self, f: impl Fn(&Problem) + 'static) {
        self.on_open.replace(Some(Box::new(f)));
    }

    /// Show `problems`, file names relative to `root`. The problem chosen
    /// stays chosen if it is still there.
    pub fn show(&self, problems: Vec<Problem>, root: Option<&Path>) {
        let chosen = self.selected().map(|p| (p.path, p.message));
        self.list.remove_all();
        for problem in &problems {
            self.list.append(&row(problem, root));
        }
        let files = problems.iter().map(|p| &p.path).collect::<std::collections::HashSet<_>>().len();
        let count = |severity: Severity| problems.iter().filter(|p| p.severity == severity).count();
        let (errors, warnings, notes) = (count(Severity::Error), count(Severity::Warning), count(Severity::Information));
        self.summary.set_text(&summary(errors, warnings, notes, files));
        let keep = chosen.and_then(|(path, message)| problems.iter().position(|p| p.path == path && p.message == message));
        self.problems.replace(problems);
        if let Some(row) = keep.and_then(|i| self.list.row_at_index(i as i32)) {
            self.list.select_row(Some(&row));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.problems.borrow().is_empty()
    }

    fn selected(&self) -> Option<Problem> {
        let index = self.list.selected_row()?.index();
        self.problems.borrow().get(index.max(0) as usize).cloned()
    }

    fn open(&self, index: usize) {
        let Some(problem) = self.problems.borrow().get(index).cloned() else { return };
        if let Some(row) = self.list.row_at_index(index as i32) {
            self.list.select_row(Some(&row));
        }
        if let Some(open) = self.on_open.borrow().as_ref() {
            open(&problem);
        }
    }

    /// Open the next problem (or the one before), after the one chosen or,
    /// with none chosen, after the cursor: `here` is the current file and the
    /// cursor's line and column. Goes round at the end.
    pub fn step(&self, forward: bool, here: Option<(PathBuf, u32, u32)>) {
        let count = self.problems.borrow().len();
        if count == 0 {
            return;
        }
        let current = self.list.selected_row().map(|r| r.index().max(0) as usize);
        let next = match (current, here) {
            (Some(i), _) => {
                if forward {
                    (i + 1) % count
                } else {
                    (i + count - 1) % count
                }
            }
            (None, Some(here)) => {
                let problems = self.problems.borrow();
                let key = |p: &Problem| (p.path.clone(), p.line, p.column);
                let after = problems.iter().position(|p| key(p) > here);
                match forward {
                    true => after.unwrap_or(0),
                    false => {
                        let before = problems.iter().rposition(|p| key(p) < here);
                        before.unwrap_or(count - 1)
                    }
                }
            }
            (None, None) => {
                if forward {
                    0
                } else {
                    count - 1
                }
            }
        };
        self.open(next);
    }

    /// The rows, as "file:line:column severity: message", and the summary,
    /// for tests.
    #[cfg(test)]
    pub fn rows(&self, root: Option<&Path>) -> Vec<String> {
        self.problems
            .borrow()
            .iter()
            .map(|p| format!("{} {}: {}", place(p, root), severity_name(p.severity), p.message))
            .collect()
    }

    #[cfg(test)]
    pub fn summary_text(&self) -> String {
        self.summary.text().to_string()
    }

    #[cfg(test)]
    pub fn selected_index(&self) -> Option<usize> {
        self.list.selected_row().map(|r| r.index().max(0) as usize)
    }
}

/// Red and amber icons, as in the gutter, once per display.
fn install_css() {
    thread_local! {
        static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if INSTALLED.with(|i| i.replace(true)) {
        return;
    }
    let Some(display) = gtk4::gdk::Display::default() else { return };
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(".problems image.error { color: #e01b24; } .problems image.warning { color: #e5a50a; }");
    gtk4::style_context_add_provider_for_display(&display, &provider, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

/// "2 errors, 1 warning in 2 files".
fn summary(errors: usize, warnings: usize, notes: usize, files: usize) -> String {
    let plural = |n: usize, word: &str| format!("{} {}{}", n, word, if n == 1 { "" } else { "s" });
    let mut parts = Vec::new();
    if errors > 0 {
        parts.push(plural(errors, "error"));
    }
    if warnings > 0 {
        parts.push(plural(warnings, "warning"));
    }
    if notes > 0 {
        parts.push(plural(notes, "note"));
    }
    match parts.is_empty() {
        true => "No problems found by the language servers".to_string(),
        false => format!("{} in {}", parts.join(", "), plural(files, "file")),
    }
}

#[cfg(test)]
fn severity_name(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Information | Severity::Hint => "note",
    }
}

/// "src/main.rs:12:5", relative to `root`.
fn place(problem: &Problem, root: Option<&Path>) -> String {
    let path = root.and_then(|r| problem.path.strip_prefix(r).ok()).unwrap_or(&problem.path);
    format!("{}:{}:{}", path.display(), problem.line + 1, problem.column + 1)
}

fn row(problem: &Problem, root: Option<&Path>) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    row.set_margin_start(8);
    row.set_margin_end(8);
    row.set_margin_top(2);
    row.set_margin_bottom(2);
    let (icon, class) = match problem.severity {
        Severity::Error => ("dialog-error-symbolic", Some("error")),
        Severity::Warning => ("dialog-warning-symbolic", Some("warning")),
        Severity::Information | Severity::Hint => ("dialog-information-symbolic", None),
    };
    let image = gtk4::Image::from_icon_name(icon);
    if let Some(class) = class {
        image.add_css_class(class);
    }
    row.append(&image);
    let at = gtk4::Label::new(Some(&place(problem, root)));
    at.add_css_class("dim-label");
    row.append(&at);
    let message = gtk4::Label::new(Some(problem.message.lines().next().unwrap_or("")));
    message.set_xalign(0.0);
    message.set_hexpand(true);
    message.set_ellipsize(pango::EllipsizeMode::End);
    message.set_tooltip_text(Some(&problem.message));
    row.append(&message);
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries() {
        assert_eq!(summary(2, 1, 0, 2), "2 errors, 1 warning in 2 files");
        assert_eq!(summary(0, 0, 1, 1), "1 note in 1 file");
        assert_eq!(summary(0, 0, 0, 0), "No problems found by the language servers");
    }
}
