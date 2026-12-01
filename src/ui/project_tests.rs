//! Projects in a real window: creating one, what it leaves out, its build
//! commands, closing it and opening it again with its documents, and
//! reopening it at the next start.

use super::test_support::TempTree;
use super::widget_tests::{pump, pump_until};
use super::MainWindow;
use crate::config::project::{self, RecentProjects};
use crate::config::{Project, Session, Settings};
use gtk4::prelude::*;
use std::path::PathBuf;

fn open_window() -> (crate::app::IndiEditApp, MainWindow) {
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.projecttest");
    app.set_flags(gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).expect("register the application");
    let settings = Settings::default();
    let window = MainWindow::new(&app, &settings);
    window.present();
    pump(200);
    (app, window)
}

pub(super) fn check_projects() {
    let tree = TempTree::new(&[]);
    for (file, text) in [
        ("app/src/main.c", "int main(void) {\n    return 0;\n}\n"),
        ("app/src/util.c", "/* TODO: helpers */\n"),
        ("app/target/out.c", "/* TODO: built */\n"),
        ("app/README.md", "# App\n"),
        ("notes.txt", "outside\n"),
    ] {
        tree.write(file, text);
    }
    // Never the real configuration folder.
    crate::config::use_config_dir(tree.path().join("config"));
    let app_dir = tree.path().join("app");

    // Something open outside any project, remembered as such.
    let (_app, window) = open_window();
    window.open_file(&tree.path().join("notes.txt"));
    window.save_session();
    assert_eq!(window.title().as_deref(), Some("indiEdit"));

    // A new project for the folder in the sidebar keeps the documents open.
    window.set_sidebar_path(&app_dir);
    window.open_file(&app_dir.join("README.md"));
    let dialog = window.show_new_project();
    assert_eq!(dialog.name.text(), "app", "named after its folder");
    dialog.name.set_text("My App");
    dialog.exclude.set_text("target, *.o");
    dialog.save.emit_clicked();
    let project = window.project().expect("a project is open");
    assert_eq!(project.name, "My App");
    assert_eq!(project.file, app_dir.join("My-App.indiedit-project"));
    assert!(project.file.is_file());
    assert_eq!(project.exclude, ["target", "*.o"]);
    assert_eq!(window.title().as_deref(), Some("My App \u{2014} indiEdit"));
    assert_eq!(window.sidebar_folder(), Some(app_dir.clone()));
    assert!(window.open_paths().contains(&app_dir.join("README.md")));
    // Not over an existing project file.
    let again = window.show_new_project();
    again.name.set_text("My App");
    again.save.emit_clicked();
    assert!(again.error.is_visible() && again.error.text().contains("already"), "{}", again.error.text());
    again.window.close();

    // What it leaves out is left out of Go to File and Find in Files.
    let files = super::go_to_file::list_files(&app_dir);
    assert!(files.contains(&"src/main.c".to_string()));
    assert!(!files.iter().any(|f| f.starts_with("target")), "{files:?}");
    let todo = regex::Regex::new("TODO").unwrap();
    let found: Vec<PathBuf> = super::search::find_in_files(&app_dir, &todo, "").into_iter().map(|m| m.path).collect();
    assert_eq!(found, [app_dir.join("src/util.c")]);

    // Its build commands, kept in its file, are used for its documents.
    window.open_file(&app_dir.join("src/main.c"));
    let (root, _, commands) = window.build_context();
    assert_ne!(commands.build, "make all", "none set yet: suggestions");
    let settings = window.show_project_settings().expect("settings for the open project");
    settings.build.set_text("make all");
    settings.save.emit_clicked();
    let (root_after, document, commands) = window.build_context();
    assert_eq!((root_after, commands.build.as_str()), (app_dir.clone(), "make all"));
    assert_eq!(document, Some(app_dir.join("src/main.c")));
    assert_eq!(Project::load(&project.file).unwrap().build, "make all");
    let _ = root;

    // Closing it puts its documents away, and brings back those outside it.
    let main_c = window.open_paths().into_iter().find(|p| p.ends_with("main.c")).unwrap();
    window.current_editor().unwrap().goto_position(2, None);
    assert_eq!(window.current_file_path(), Some(main_c));
    window.close_project();
    assert!(pump_until(|| window.project().is_none(), 2000));
    assert_eq!(window.title().as_deref(), Some("indiEdit"));
    assert_eq!(window.open_paths(), [tree.path().join("notes.txt")]);
    assert!(project::exclusions_for(&app_dir).is_none(), "nothing left out once closed");
    assert!(window.recent_project_labels().iter().any(|l| l.starts_with("My App \u{2014} ")), "{:?}", window.recent_project_labels());

    // Opening it again brings its documents back, cursors and all.
    window.open_file(&project.file);
    assert!(pump_until(|| window.project().is_some(), 2000));
    let mut open = window.open_paths();
    open.sort();
    // (notes.txt too: what was open when the project was made went with it.)
    assert_eq!(open, [app_dir.join("README.md"), app_dir.join("src/main.c"), tree.path().join("notes.txt")]);
    assert_eq!(window.current_file_path(), Some(app_dir.join("src/main.c")), "the document that was current");
    assert_eq!(window.current_editor().unwrap().cursor_position().0, 2);
    // Opening the open project's file opens its text, to edit by hand.
    window.open_file(&project.file);
    assert_eq!(window.current_file_path(), Some(project.file.clone()));

    // Quitting with it open: the next start opens it.
    window.save_session();
    assert_eq!(Session::load().project, Some(project.file.clone()));
    assert_eq!(RecentProjects::load().projects.first(), Some(&project.file));
    window.destroy();
    let mut settings = Settings::default();
    settings.session_restore = true;
    let (_app2, next) = {
        let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.projecttest2");
        app.set_flags(gio::ApplicationFlags::NON_UNIQUE);
        app.register(gio::Cancellable::NONE).unwrap();
        let window = MainWindow::new(&app, &settings);
        (app, window)
    };
    assert_eq!(next.project().map(|p| p.name), Some("My App".to_string()));
    assert!(next.open_paths().contains(&app_dir.join("src/main.c")));
    next.close_project();
    assert!(pump_until(|| next.project().is_none(), 2000));
    // Closed at the end: the next start does not open it.
    assert_eq!(Session::load().project, None);
    next.destroy();

    // A broken project file is reported, not opened.
    std::fs::write(tree.path().join("bad.indiedit-project"), "name = [").unwrap();
    let (_app3, third) = open_window();
    let before = third.project();
    third.open_project_file(&tree.path().join("bad.indiedit-project"));
    pump(100);
    assert_eq!(third.project(), before);
    third.destroy();
    for root in [app_dir] {
        project::unregister(&root);
    }
}
