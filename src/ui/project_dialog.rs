//! The window for a new project, or a project's settings: its name, folder,
//! what to leave out, and its build and run commands.

use crate::config::Project;
use crate::editor::build::Commands;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

/// The fields, for tests.
pub struct ProjectDialog {
    pub window: gtk4::Window,
    pub name: gtk4::Entry,
    pub folder: gtk4::Label,
    pub exclude: gtk4::Entry,
    pub build: gtk4::Entry,
    pub run: gtk4::Entry,
    pub error: gtk4::Label,
    #[cfg_attr(not(test), allow(dead_code))]
    pub save: gtk4::Button,
    project: RefCell<Project>,
    /// A new project, whose file is named after it.
    new: bool,
}

impl ProjectDialog {
    /// The project as the fields now describe it.
    fn project(&self) -> Project {
        let mut project = self.project.borrow().clone();
        project.name = self.name.text().trim().to_string();
        project.exclude = self
            .exclude
            .text()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        project.build = self.build.text().trim().to_string();
        project.run = self.run.text().trim().to_string();
        if self.new {
            let root = project.root();
            let folder = project.file.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
            project.file = Project::create(&folder, &project.name).file;
            project.set_root(&root);
        }
        project
    }

    /// Point the project at `folder`. A new project's file goes in it, and
    /// takes its name if none was typed.
    pub fn set_folder(&self, folder: &std::path::Path, new: bool) {
        let mut project = self.project.borrow_mut();
        if new {
            let typed = self.name.text().trim().to_string();
            let name = if typed.is_empty() || Some(typed.as_str()) == project.file.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
                folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
            } else {
                typed
            };
            let fresh = Project::create(folder, &name);
            project.file = fresh.file;
            self.name.set_text(&name);
        }
        project.set_root(folder);
        self.folder.set_text(&project.root().display().to_string());
    }
}

/// Show the window over `parent`, filled in from `project`; `suggested` are
/// the build commands indiEdit would use. `done` gets the project when saved
/// (a new project is saved to its file first, and not over another).
pub fn show(
    parent: &impl IsA<gtk4::Window>,
    project: Project,
    new: bool,
    suggested: Commands,
    done: impl Fn(Project) + 'static,
) -> Rc<ProjectDialog> {
    let window = gtk4::Window::builder()
        .title(if new { "New Project" } else { "Project Settings" })
        .modal(true)
        .transient_for(parent)
        .default_width(560)
        .resizable(false)
        .build();
    let grid = gtk4::Grid::new();
    grid.set_row_spacing(8);
    grid.set_column_spacing(12);
    grid.set_margin_start(16);
    grid.set_margin_end(16);
    grid.set_margin_top(16);
    grid.set_margin_bottom(16);
    let label = |text: &str| {
        let l = gtk4::Label::new(Some(text));
        l.set_xalign(1.0);
        l
    };
    let hint = |text: &str| {
        let l = gtk4::Label::new(Some(text));
        l.set_xalign(0.0);
        l.set_wrap(true);
        // A set width, so the window is measured for it and not taller.
        l.set_width_chars(56);
        l.set_max_width_chars(56);
        l.add_css_class("dim-label");
        l.add_css_class("caption");
        l
    };

    let name = gtk4::Entry::new();
    name.set_text(&project.name);
    name.set_hexpand(true);
    name.set_activates_default(true);
    grid.attach(&label("Name"), 0, 0, 1, 1);
    grid.attach(&name, 1, 0, 1, 1);

    let folder_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let folder = gtk4::Label::new(Some(&project.root().display().to_string()));
    folder.set_xalign(0.0);
    folder.set_hexpand(true);
    folder.set_ellipsize(pango::EllipsizeMode::Start);
    let choose = gtk4::Button::with_label("Choose\u{2026}");
    folder_row.append(&folder);
    folder_row.append(&choose);
    grid.attach(&label("Folder"), 0, 1, 1, 1);
    grid.attach(&folder_row, 1, 1, 1, 1);

    let exclude = gtk4::Entry::new();
    exclude.set_text(&project.exclude.join(", "));
    exclude.set_placeholder_text(Some("target, node_modules, *.min.js"));
    exclude.set_activates_default(true);
    grid.attach(&label("Leave out"), 0, 2, 1, 1);
    grid.attach(&exclude, 1, 2, 1, 1);
    grid.attach(
        &hint("Names, or paths from the folder, left out of Go to File and Find in Files, separated by commas."),
        1,
        3,
        1,
        1,
    );

    let build = gtk4::Entry::new();
    build.set_text(&project.build);
    build.set_placeholder_text(Some(&suggested.build));
    build.set_activates_default(true);
    grid.attach(&label("Build"), 0, 4, 1, 1);
    grid.attach(&build, 1, 4, 1, 1);
    let run = gtk4::Entry::new();
    run.set_text(&project.run);
    run.set_placeholder_text(Some(&suggested.run));
    run.set_activates_default(true);
    grid.attach(&label("Run"), 0, 5, 1, 1);
    grid.attach(&run, 1, 5, 1, 1);
    grid.attach(
        &hint("Left empty, indiEdit suggests commands for the document (shown greyed). %f is the document, %p the project's folder."),
        1,
        6,
        1,
        1,
    );

    let error = gtk4::Label::new(None);
    error.set_xalign(0.0);
    error.set_wrap(true);
    error.add_css_class("error");
    error.set_visible(false);
    grid.attach(&error, 0, 7, 2, 1);

    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    buttons.set_halign(gtk4::Align::End);
    buttons.set_margin_top(8);
    let cancel = gtk4::Button::with_label("Cancel");
    let save = gtk4::Button::with_label(if new { "Create Project" } else { "Save" });
    save.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&save);
    grid.attach(&buttons, 0, 8, 2, 1);
    window.set_child(Some(&grid));
    window.set_default_widget(Some(&save));

    let dialog = Rc::new(ProjectDialog {
        window: window.clone(),
        name,
        folder,
        exclude,
        build,
        run,
        error,
        save: save.clone(),
        project: RefCell::new(project),
        new,
    });

    let weak = Rc::downgrade(&dialog);
    choose.connect_clicked(move |_| {
        let Some(dialog) = weak.upgrade() else { return };
        let chooser = gtk4::FileDialog::builder().title("Project Folder").modal(true).build();
        chooser.set_initial_folder(Some(&gio::File::for_path(dialog.project.borrow().root())));
        let weak = Rc::downgrade(&dialog);
        chooser.select_folder(Some(&dialog.window), gio::Cancellable::NONE, move |result| {
            let (Some(dialog), Ok(folder)) = (weak.upgrade(), result) else { return };
            if let Some(path) = folder.path() {
                dialog.set_folder(&path, new);
            }
        });
    });
    let w = window.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(w) = w.upgrade() {
            w.close();
        }
    });
    let weak = Rc::downgrade(&dialog);
    save.connect_clicked(move |_| {
        let Some(dialog) = weak.upgrade() else { return };
        let project = dialog.project();
        let complaint = if project.name.is_empty() {
            Some("Give the project a name.".to_string())
        } else if !project.root().is_dir() {
            Some(format!("There is no folder {}.", project.root().display()))
        } else if new && project.file.exists() {
            Some(format!(
                "There is a project file already: {}. Open it with Project \u{25b8} Open Project.",
                project.file.display()
            ))
        } else {
            project.save().err().map(|e| format!("The project file could not be saved: {}", e))
        };
        match complaint {
            Some(text) => {
                dialog.error.set_text(&text);
                dialog.error.set_visible(true);
            }
            None => {
                dialog.window.close();
                done(project);
            }
        }
    });
    // The window keeps the dialog's state until it closes.
    let kept = RefCell::new(Some(dialog.clone()));
    window.connect_close_request(move |_| {
        kept.take();
        glib::Propagation::Proceed
    });
    dialog
}

