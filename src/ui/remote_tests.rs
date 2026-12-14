//! Remote documents, through GIO (file:// locations stand in for a server:
//! they take the same path): copied to edit, sent back on saving, a change
//! on the server caught, and a failed send kept to try again.

use super::test_support::TempTree;
use super::widget_tests::{pump, pump_until};
use super::MainWindow;
use crate::config::Settings;
use crate::editor::remote;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

fn fetch(uri: &str) -> PathBuf {
    fetched(uri).path().to_path_buf()
}

fn fetched(uri: &str) -> remote::Fetched {
    let result: Rc<RefCell<Option<Result<remote::Fetched, glib::Error>>>> = Rc::default();
    let slot = result.clone();
    let file = gio::File::for_uri(uri);
    glib::MainContext::default().spawn_local(async move {
        slot.replace(Some(remote::fetch(&file).await));
    });
    assert!(pump_until(|| result.borrow().is_some(), 5000));
    let fetched = result.borrow_mut().take().unwrap();
    fetched.expect("fetched")
}

fn send(copy: &std::path::Path) {
    let done: Rc<RefCell<Option<bool>>> = Rc::default();
    let slot = done.clone();
    let copy = copy.to_path_buf();
    glib::MainContext::default().spawn_local(async move {
        slot.replace(Some(remote::send(&copy, false).await.is_ok()));
    });
    assert!(pump_until(|| done.borrow().is_some(), 5000));
    assert_eq!(*done.borrow(), Some(true), "not sent");
}

/// A copy of a server's file is the user's alone, and changes saved here
/// that never reached the server survive a restart rather than being
/// replaced by the server's version.
pub(super) fn check_remote_safety() {
    use std::os::unix::fs::PermissionsExt;
    let tree = TempTree::new(&[]);
    remote::use_cache_root(tree.path().join("cache"));
    let server = tree.path().join("server");
    std::fs::create_dir_all(&server).unwrap();
    std::fs::write(server.join("private.txt"), "server v1\n").unwrap();
    std::fs::set_permissions(server.join("private.txt"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let uri = gio::File::for_path(server.join("private.txt")).uri().to_string();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;

    let copy = match fetched(&uri) {
        remote::Fetched::Fresh(copy) => copy,
        other => panic!("{other:?}"),
    };
    assert_eq!(mode(&copy), 0o600, "the copy can be read by others");
    for folder in copy.ancestors().skip(1).take_while(|f| f.starts_with(tree.path().join("cache"))) {
        assert_eq!(mode(folder), 0o700, "{} can be entered by others", folder.display());
    }
    assert_eq!(mode(&tree.path().join("cache/synced.json")), 0o600);

    // Saved here, never sent (the sending failed; indiEdit closed since).
    std::fs::write(&copy, "MY UNSENT WORK\n").unwrap();
    let kept = fetched(&uri);
    assert_eq!(kept, remote::Fetched::Unsent(copy.clone()), "the server's version replaced the user's");
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "MY UNSENT WORK\n");
    // Opened again: kept, and said so, with a way to send it.
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.remotesafety");
    app.set_flags(gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let window = MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    // (As open_location does after fetching: a file:// "server" isn't
    // fetched by it.)
    window.open_fetched(&kept, &uri);
    assert!(pump_until(|| window.open_editor_for(&copy).is_some_and(|e| e.banner_text().is_some()), 5000));
    let editor = window.open_editor_for(&copy).unwrap();
    assert_eq!(editor.text(), "MY UNSENT WORK\n");
    assert!(editor.banner_text().unwrap().contains("never sent to the server"), "{:?}", editor.banner_text());
    press(&editor, "Send Them");
    assert!(pump_until(|| std::fs::read_to_string(server.join("private.txt")).unwrap() == "MY UNSENT WORK\n", 5000), "not sent");
    // Sent: the next fetch is the server's again.
    std::fs::write(server.join("private.txt"), "server v2\n").unwrap();
    window.close();
    pump(100);
    let again = fetched(&uri);
    assert_eq!(again, remote::Fetched::Fresh(copy.clone()));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "server v2\n");
    let _ = send;
}

/// Send `copy` back, waiting for the answer.
fn send_result(copy: &std::path::Path) -> Result<(), remote::SendError> {
    let done: Rc<RefCell<Option<Result<(), remote::SendError>>>> = Rc::default();
    let slot = done.clone();
    let copy = copy.to_path_buf();
    glib::MainContext::default().spawn_local(async move {
        slot.replace(Some(remote::send(&copy, false).await));
    });
    assert!(pump_until(|| done.borrow().is_some(), 5000));
    let result = done.borrow_mut().take().unwrap();
    result
}

/// A copy saved again while an earlier version is on its way to the server
/// is not taken for sent: reopened before it gets there, it is kept and
/// offered, also when its own send then fails. Saves made while a send is on
/// its way go after it, in order, with no false "changed on the server".
pub(super) fn check_remote_sends() {
    let tree = TempTree::new(&[]);
    remote::use_cache_root(tree.path().join("cache"));
    let server = tree.path().join("server");
    std::fs::create_dir_all(&server).unwrap();
    std::fs::write(server.join("notes.txt"), "server\n").unwrap();
    let uri = gio::File::for_path(server.join("notes.txt")).uri().to_string();
    let on_server = || std::fs::read_to_string(server.join("notes.txt")).unwrap();
    let copy = fetch(&uri);

    // A is sent; B is saved here while A is on its way; A arrives.
    std::fs::write(&copy, "A\n").unwrap();
    remote::hold_sends_for_test(true);
    let done: Rc<RefCell<Option<bool>>> = Rc::default();
    let (slot, sending) = (done.clone(), copy.clone());
    glib::MainContext::default().spawn_local(async move {
        slot.replace(Some(remote::send(&sending, false).await.is_ok()));
    });
    pump(100);
    std::fs::write(&copy, "B\n").unwrap();
    remote::hold_sends_for_test(false);
    assert!(pump_until(|| done.borrow().is_some(), 5000));
    assert_eq!(*done.borrow(), Some(true));
    assert_eq!(on_server(), "A\n");
    // Reopened before B got there: B is kept, and offered to send.
    assert_eq!(fetched(&uri), remote::Fetched::Unsent(copy.clone()), "B was taken for sent");
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "B\n");
    // B's own send fails (the server's file changed meanwhile): still kept.
    std::fs::write(server.join("notes.txt"), "someone else\n").unwrap();
    assert!(matches!(send_result(&copy), Err(remote::SendError::Changed)));
    assert_eq!(fetched(&uri), remote::Fetched::Unsent(copy.clone()));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "B\n");

    // Saved twice in the editor while the first save is on its way.
    std::fs::write(server.join("two.txt"), "v0\n").unwrap();
    let uri = gio::File::for_path(server.join("two.txt")).uri().to_string();
    let copy = fetch(&uri);
    let editor = crate::editor::EditorView::new(&Settings::default());
    editor.load_file(&copy).unwrap();
    remote::hold_sends_for_test(true);
    std::fs::write(&copy, "one\n").unwrap();
    remote::saved(&editor, &copy);
    pump(100);
    std::fs::write(&copy, "two\n").unwrap();
    remote::saved(&editor, &copy);
    pump(100);
    assert_eq!(remote::held_sends_for_test(), 1, "the second save is sent while the first still is");
    remote::hold_sends_for_test(false);
    assert!(pump_until(|| std::fs::read_to_string(server.join("two.txt")).unwrap() == "two\n", 5000), "the second save never got there");
    pump(200);
    assert_eq!(editor.banner_text(), None, "a send was taken for a change on the server");
    assert_eq!(fetched(&uri), remote::Fetched::Fresh(copy.clone()), "the second save is recorded as sent");
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "two\n");
}

/// Unsaved changes to remote documents, left by a run that ended without
/// asking about them, come back once each document arrives from its server
/// (its fetch takes a while), also when the server's version changed
/// meanwhile, which is then said; one whose server can't be reached comes
/// back as a new document. Each draft stays until its document is dealt with.
pub(super) fn check_remote_drafts() {
    use crate::editor::drafts;
    drafts::TESTING.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = std::fs::remove_dir_all(drafts::folder());
    let tree = TempTree::new(&[]);
    remote::use_cache_root(tree.path().join("cache"));
    let server = tree.path().join("server");
    std::fs::create_dir_all(&server).unwrap();
    let mut documents = Vec::new();
    for name in ["online.txt", "changed.txt", "offline.txt"] {
        std::fs::write(server.join(name), "server v1\n").unwrap();
        let uri = gio::File::for_path(server.join(name)).uri().to_string();
        let copy = fetch(&uri);
        let draft = drafts::Draft {
            id: drafts::new_id(),
            path: Some(copy.clone()),
            language: None,
            text: format!("server v1\nmy edit to {name}\n"),
            cursor: 0,
            written: drafts::now(),
            base: Some(crate::editor::disk::content_hash(b"server v1\n")),
        };
        drafts::save(&draft).unwrap();
        documents.push((uri, copy, draft));
    }
    // The run ended; nothing is open now.
    remote::forget_open_for_test();
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.remotedrafts");
    app.set_flags(gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let window = MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    window.restore_drafts();
    pump(100);
    for (_, copy, _) in &documents {
        assert!(window.open_editor_for(copy).is_none(), "not fetched yet");
    }
    assert_eq!(drafts::load_all().len(), 3, "the drafts are kept meanwhile");

    // Fetched: the changes go into it, unsaved.
    let (uri, copy, draft) = &documents[0];
    window.open_fetched(&fetched(uri), uri);
    let editor = window.open_editor_for(copy).expect("opened");
    assert_eq!(editor.text(), draft.text, "the unsaved changes were not given back");
    assert!(editor.is_modified());
    assert!(!editor.changed_on_disk());
    assert_eq!(std::fs::read_to_string(copy).unwrap(), "server v1\n", "not saved for the user");

    // Changed on the server meanwhile: given back, and the change is said.
    let (uri, copy, draft) = &documents[1];
    std::fs::write(server.join("changed.txt"), "server v2\n").unwrap();
    window.open_fetched(&fetched(uri), uri);
    let editor = window.open_editor_for(copy).expect("opened");
    pump(100);
    assert_eq!(editor.text(), draft.text);
    assert!(editor.changed_on_disk(), "the server's change went unnoticed");
    assert!(editor.banner_text().unwrap_or_default().contains("changed by another program"), "{:?}", editor.banner_text());

    // The server can't be reached: a new document holds the changes.
    let (uri, copy, draft) = &documents[2];
    window.recover_pending_draft(uri);
    assert!(window.open_editor_for(copy).is_none());
    let recovered = window.current_editor().unwrap();
    assert_eq!(recovered.text(), draft.text);
    assert!(recovered.is_modified());
    assert!(recovered.banner_text().unwrap_or_default().contains("couldn't be reached"), "{:?}", recovered.banner_text());
    assert_eq!(drafts::load_all().len(), 3, "each draft stays until its document is saved or let go");

    for editor in window.tab_view_for_test().editors() {
        editor.text_buffer().unwrap().set_modified(false);
    }
    window.close();
    drafts::TESTING.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = std::fs::remove_dir_all(drafts::folder());
}

/// A password written into an address appears nowhere on screen: not in
/// the tab's tooltip, the status bar, or the message when it can't be
/// opened.
pub(super) fn check_remote_passwords() {
    let tree = TempTree::new(&[]);
    remote::use_cache_root(tree.path().join("cache"));
    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.remotepasswords");
    app.set_flags(gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let window = MainWindow::new(&app, &Settings { session_restore: false, ..Settings::default() });
    window.present();
    super::main_window::SHOWN_MESSAGES.with(|m| m.borrow_mut().clear());

    // It can't be opened here (no GVfs, no such server): the message.
    window.open_location("sftp://me:hunter2@host.invalid/notes.txt");
    assert!(!window.status_bar_for_test().notice_text().contains("hunter2"));
    assert!(pump_until(|| super::main_window::SHOWN_MESSAGES.with(|m| !m.borrow().is_empty()), 10000), "no message");
    let message = super::main_window::SHOWN_MESSAGES.with(|m| m.borrow().join("\n"));
    assert!(!message.contains("hunter2"), "{message}");
    assert!(message.contains("sftp://me@host.invalid/notes.txt"), "{message}");

    // A copy opened: its tab's tooltip.
    let uri = "sftp://me:hunter2@example.com/notes.txt";
    let copy = remote::cache_path(uri).unwrap();
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::write(&copy, "text\n").unwrap();
    window.open_copy(&copy, uri);
    let editor = window.open_editor_for(&copy).unwrap();
    let tooltip = window.tab_view_for_test().tab_label_for_test(&editor).tooltip_text().unwrap_or_default();
    assert_eq!(tooltip, "sftp://me@example.com/notes.txt");
    assert!(!window.status_bar_for_test().notice_text().contains("hunter2"));
    window.close();
}

/// A server that keeps no version tag still can't have its newer version
/// replaced unasked: what it has now is compared with what it last had, and
/// with no record of that, the user is asked.
pub(super) fn check_remote_without_etags() {
    let tree = TempTree::new(&[]);
    remote::use_cache_root(tree.path().join("cache"));
    let server = tree.path().join("server");
    std::fs::create_dir_all(&server).unwrap();
    std::fs::write(server.join("plain.txt"), "v1\n").unwrap();
    let uri = gio::File::for_path(server.join("plain.txt")).uri().to_string();
    let on_server = || std::fs::read_to_string(server.join("plain.txt")).unwrap();
    let copy = fetch(&uri);

    // Unchanged there: sent.
    remote::forget_etag_for_test(&copy);
    std::fs::write(&copy, "mine 1\n").unwrap();
    assert!(send_result(&copy).is_ok());
    assert_eq!(on_server(), "mine 1\n");

    // Changed there meanwhile: not replaced.
    remote::forget_etag_for_test(&copy);
    std::fs::write(server.join("plain.txt"), "theirs\n").unwrap();
    std::fs::write(&copy, "mine 2\n").unwrap();
    assert!(matches!(send_result(&copy), Err(remote::SendError::Changed)), "a newer version on the server was replaced");
    assert_eq!(on_server(), "theirs\n");

    // No record of what it had: asked, in the document, not replaced.
    std::fs::remove_file(tree.path().join("cache/synced.json")).unwrap();
    assert!(matches!(send_result(&copy), Err(remote::SendError::Unverified)));
    assert_eq!(on_server(), "theirs\n");
    let editor = crate::editor::EditorView::new(&Settings::default());
    editor.load_file(&copy).unwrap();
    remote::saved(&editor, &copy);
    assert!(pump_until(|| editor.banner_text().is_some(), 5000));
    assert!(editor.banner_text().unwrap().contains("keeps no version to check"), "{:?}", editor.banner_text());
    // Replace It sends it anyway.
    press(&editor, "Replace It");
    assert!(pump_until(|| on_server() == "mine 2\n", 5000), "Replace It didn't send it");
}

fn press(editor: &crate::editor::EditorView, label: &str) {
    let button = editor.banner_buttons().into_iter().find(|b| b.label().as_deref() == Some(label));
    button.unwrap_or_else(|| panic!("no {label:?} in {:?}", editor.banner_text())).emit_clicked();
}

pub(super) fn check_remote_documents() {
    let tree = TempTree::new(&[]);
    remote::use_cache_root(tree.path().join("cache"));
    let server = tree.path().join("server");
    std::fs::create_dir_all(&server).unwrap();
    std::fs::write(server.join("notes.txt"), "first\n").unwrap();
    let uri = gio::File::for_path(server.join("notes.txt")).uri().to_string();

    // Copied into the cache, keeping its name.
    let copy = fetch(&uri);
    assert!(copy.starts_with(tree.path().join("cache")));
    assert!(copy.ends_with("notes.txt"));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "first\n");
    assert!(remote::lookup(&copy).unwrap().etag.is_some());

    let app = crate::app::IndiEditApp::new("com.indomitusgroup.indiedit.remotetest");
    app.set_flags(gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let window = MainWindow::new(&app, &Settings::default());
    window.present();
    pump(200);
    window.open_copy(&copy, &uri);
    let editor = window.current_editor().unwrap();
    assert_eq!(window.current_file_path(), Some(copy.clone()));
    let save = || gio::prelude::ActionGroupExt::activate_action(&window, "save-file", None);

    // Saving sends it back.
    editor.set_text("second\n");
    save();
    assert!(pump_until(|| std::fs::read_to_string(server.join("notes.txt")).unwrap() == "second\n", 3000));
    assert_eq!(editor.banner_text(), None);
    assert!(!editor.is_modified());

    // Changed on the server meanwhile: not replaced without asking.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(server.join("notes.txt"), "changed there\n").unwrap();
    editor.set_text("third\n");
    save();
    assert!(pump_until(|| editor.banner_text().is_some_and(|t| t.contains("changed on the server")), 3000), "{:?}", editor.banner_text());
    assert_eq!(std::fs::read_to_string(server.join("notes.txt")).unwrap(), "changed there\n");
    assert!(editor.is_modified(), "not on the server: closing still asks");
    press(&editor, "Replace It");
    assert!(pump_until(|| std::fs::read_to_string(server.join("notes.txt")).unwrap() == "third\n", 3000));
    assert!(pump_until(|| editor.banner_text().is_none(), 2000));

    // Or the server's version taken instead.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(server.join("notes.txt"), "theirs\n").unwrap();
    editor.set_text("mine\n");
    save();
    assert!(pump_until(|| editor.banner_text().is_some_and(|t| t.contains("changed on the server")), 3000));
    press(&editor, "Use the Server\u{2019}s");
    assert!(pump_until(|| editor.text() == "theirs\n", 3000), "{:?}", editor.text());
    assert!(!editor.is_modified());
    assert_eq!(editor.banner_text(), None);

    // Could not be sent: kept here, to try again.
    std::fs::remove_dir_all(&server).unwrap();
    editor.set_text("fourth\n");
    save();
    assert!(pump_until(|| editor.banner_text().is_some_and(|t| t.contains("not sent")), 3000), "{:?}", editor.banner_text());
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "fourth\n", "saved on this computer");
    std::fs::create_dir_all(&server).unwrap();
    press(&editor, "Try Again");
    assert!(pump_until(|| std::fs::read_to_string(server.join("notes.txt")).is_ok_and(|t| t == "fourth\n"), 3000));

    // Opening one that is open goes to it, rather than fetching it over the
    // changes being made.
    let elsewhere = "sftp://example.invalid/srv/notes.txt";
    let elsewhere_copy = remote::cache_path(elsewhere).unwrap();
    std::fs::create_dir_all(elsewhere_copy.parent().unwrap()).unwrap();
    std::fs::write(&elsewhere_copy, "from the server\n").unwrap();
    remote::remember_for_test(&elsewhere_copy, elsewhere);
    window.open_copy(&elsewhere_copy, elsewhere);
    let other = window.current_editor().unwrap();
    other.set_text("unsaved\n");
    window.open_file(&copy);
    assert_eq!(window.current_file_path(), Some(copy.clone()));
    window.open_location(elsewhere);
    pump(100);
    assert_eq!(window.current_file_path(), Some(elsewhere_copy.clone()));
    assert_eq!(other.text(), "unsaved\n");
    window.destroy();
    pump(50);
}
