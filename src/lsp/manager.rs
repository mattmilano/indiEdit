//! Connects open documents to language servers: starts the right server for
//! each document's language and project, keeps the server's copy of the
//! text up to date, and shows the problems it reports.

use super::client::{Client, State};
use super::protocol::{self, Diagnostic, Encoding, Severity};
use super::servers::{self, Lookup, Overrides};
use crate::config::tools;
use crate::execution::{self, boxes, Target};
use crate::editor::EditorView;
use gtk4::prelude::*;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

/// How long it is before a box that couldn't be used, or that lacked a
/// server, is asked again when one of its documents comes to the front.
const ASK_AGAIN: Duration = Duration::from_secs(5);

/// What is known of a box whose servers documents want.
enum BoxState {
    /// Being asked something.
    Asking,
    Ready,
    /// It can't be used, for this reason, found then.
    Unusable(String, Instant),
}

/// How long after typing stops the server is sent the new text. Requests
/// such as completion send any pending text first, whatever the timer.
const CHANGE_DELAY: Duration = Duration::from_millis(250);

/// A problem a language server reports, for the Problems list.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub path: PathBuf,
    pub severity: Severity,
    /// "message (source code)".
    pub message: String,
    /// Where it starts, from 0: exact in open documents; in others, the
    /// server's column, which `position` converts once the file is open.
    pub line: u32,
    pub column: u32,
    pub position: Option<(protocol::Position, Encoding)>,
}

/// A document a server is following.
pub struct Doc {
    pub uri: String,
    pub path: PathBuf,
    pub editor: glib::WeakRef<EditorView>,
    pub client: Rc<Client>,
    version: Cell<i32>,
    dirty: Cell<bool>,
    timer: RefCell<Option<glib::SourceId>>,
    handler: RefCell<Option<(gtk4::TextBuffer, glib::SignalHandlerId)>>,
}

impl Doc {
    pub fn encoding(&self) -> Encoding {
        self.client.capabilities().encoding
    }

    /// `{ "textDocument": { "uri": ... } }`, the start of most requests.
    pub fn identifier(&self) -> Value {
        json!({ "uri": self.uri })
    }
}

pub struct Manager {
    clients: RefCell<Vec<Rc<Client>>>,
    docs: RefCell<HashMap<String, Rc<Doc>>>,
    /// Problems reported for files that are not open, shown if they open,
    /// with the encoding of their positions and the server that did.
    unopened: RefCell<HashMap<PathBuf, (Vec<Diagnostic>, Encoding, u64)>>,
    /// The boxes documents want servers in, by ID.
    boxes: RefCell<HashMap<String, BoxState>>,
    /// The servers found in boxes, by the box's ID and the language, and
    /// when.
    in_boxes: RefCell<HashMap<(String, String), (Lookup, Instant)>>,
    /// Documents waiting for a box, by its ID.
    box_waiting: RefCell<Vec<(String, glib::WeakRef<EditorView>)>>,
    overrides: RefCell<Overrides>,
    enabled: Cell<bool>,
    listeners: RefCell<Vec<Box<dyn Fn()>>>,
    search_path: RefCell<Vec<PathBuf>>,
    /// Tests chose where servers are found; keep to that on restart.
    fixed_search_path: Cell<bool>,
    /// Makes edits servers send; the window opens files to make them in.
    edit_applier: RefCell<Option<EditApplier>>,
    /// Opens a file at a position; the window opens it in a tab.
    document_opener: RefCell<Option<DocumentOpener>>,
    /// Documents whose server waits for their folder to be trusted, with
    /// the folder (see `config::trust`).
    waiting: RefCell<Vec<(gtk4::glib::WeakRef<EditorView>, PathBuf)>>,
    /// Folders the user said "Not Now" to this session: not asked again.
    declined: RefCell<Vec<PathBuf>>,
}

/// Opens a file, at a position (in the given encoding) if there is one,
/// saying whether it could.
pub type DocumentOpener = Rc<dyn Fn(&Path, Option<(protocol::Position, Encoding)>) -> bool>;

/// Makes a `WorkspaceEdit`, saying whether every change was made.
pub type EditApplier = Rc<dyn Fn(&super::actions::WorkspaceChanges) -> bool>;

thread_local! {
    static MANAGER: Rc<Manager> = Rc::new(Manager::new());
}

/// The language servers of this process.
pub fn manager() -> Rc<Manager> {
    MANAGER.with(Rc::clone)
}

/// Open `page` (a web address) in the browser; tests record it instead.
#[cfg(not(test))]
fn open_web_page(page: &str) -> bool {
    gio::AppInfo::launch_default_for_uri(page, None::<&gio::AppLaunchContext>).is_ok()
}

#[cfg(test)]
thread_local! {
    pub(crate) static SHOWN_PAGES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn open_web_page(page: &str) -> bool {
    SHOWN_PAGES.with(|shown| shown.borrow_mut().push(page.to_string()));
    true
}

/// `language_servers.toml` in the configuration folder.
pub fn config_path() -> PathBuf {
    crate::config::Settings::config_dir().join("language_servers.toml")
}

impl Manager {
    fn new() -> Self {
        Manager {
            clients: RefCell::new(Vec::new()),
            docs: RefCell::new(HashMap::new()),
            unopened: RefCell::new(HashMap::new()),
            boxes: RefCell::new(HashMap::new()),
            in_boxes: RefCell::new(HashMap::new()),
            box_waiting: RefCell::new(Vec::new()),
            overrides: RefCell::new(servers::load_overrides(&config_path())),
            enabled: Cell::new(true),
            listeners: RefCell::new(Vec::new()),
            search_path: RefCell::new(crate::execution::programs::search_path()),
            fixed_search_path: Cell::new(false),
            edit_applier: RefCell::new(None),
            document_opener: RefCell::new(None),
            waiting: RefCell::new(Vec::new()),
            declined: RefCell::new(Vec::new()),
        }
    }

    /// The user trusts `folder`: start the servers waiting for it.
    pub fn trust_folder(&self, folder: &std::path::Path) {
        crate::config::trust::trust(folder);
        self.declined.borrow_mut().retain(|d| !crate::config::trust::is_trusted(d));
        let waiting: Vec<EditorView> = self
            .waiting
            .borrow()
            .iter()
            .filter(|(_, root)| crate::config::trust::is_trusted(root))
            .filter_map(|(editor, _)| editor.upgrade())
            .collect();
        self.waiting.borrow_mut().retain(|(e, root)| e.upgrade().is_some() && !crate::config::trust::is_trusted(root));
        for editor in waiting {
            editor.hide_banner();
            self.attach(&editor);
        }
    }

    /// The user no longer trusts `folder` (Forget, in Preferences): servers
    /// it allowed that can run project code stop, so they see no more of
    /// its documents, and those documents wait for trust again, without
    /// asking at once (their status says why their server waits).
    pub fn forget_folder(&self, folder: &std::path::Path) {
        crate::config::trust::forget(folder);
        let lost: Vec<Rc<Client>> = self
            .clients
            .borrow()
            .iter()
            .filter(|c| servers::runs_project_code(&c.server) && !crate::config::trust::is_trusted(&c.root))
            .cloned()
            .collect();
        for client in lost {
            let editors: Vec<EditorView> = self
                .docs
                .borrow()
                .values()
                .filter(|d| Rc::ptr_eq(&d.client, &client))
                .filter_map(|d| d.editor.upgrade())
                .collect();
            for editor in &editors {
                self.detach(editor);
            }
            client.stop();
            self.clients.borrow_mut().retain(|c| !Rc::ptr_eq(c, &client));
            if !self.declined.borrow().contains(&client.root) {
                self.declined.borrow_mut().push(client.root.clone());
            }
            for editor in &editors {
                self.attach(editor);
            }
        }
    }

    /// The user said "Not Now" to trusting `folder`: don't ask again until
    /// indiEdit starts again (its documents still say why their server
    /// waits).
    pub fn decline_folder(&self, folder: &std::path::Path) {
        if !self.declined.borrow().iter().any(|d| d == folder) {
            self.declined.borrow_mut().push(folder.to_path_buf());
        }
        let waiting: Vec<EditorView> = self
            .waiting
            .borrow()
            .iter()
            .filter(|(_, root)| root == folder)
            .filter_map(|(editor, _)| editor.upgrade())
            .collect();
        for editor in waiting {
            editor.hide_banner();
        }
    }

    #[cfg(test)]
    pub(crate) fn forget_declined_for_test(&self) {
        self.declined.borrow_mut().clear();
    }

    /// Look for servers only in `dirs`, ignoring the user's
    /// `language_servers.toml` (for tests).
    #[cfg(test)]
    pub(crate) fn use_servers_in(&self, dirs: Vec<PathBuf>) {
        self.search_path.replace(dirs);
        self.overrides.replace(Overrides::default());
        self.fixed_search_path.set(true);
    }

    /// Be told when a server's state, progress, or problems change.
    pub fn connect_changed<F: Fn() + 'static>(&self, f: F) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    fn changed(&self) {
        // Listeners may attach documents, so do not hold the borrow.
        let listeners = self.listeners.take();
        for listener in &listeners {
            listener();
        }
        let mut current = self.listeners.borrow_mut();
        let added = std::mem::take(&mut *current);
        *current = listeners;
        current.extend(added);
    }

    pub fn enabled(&self) -> bool {
        self.enabled.get()
    }

    /// Turn language servers on or off. Off closes every document and stops
    /// every server.
    pub fn set_enabled(&self, enabled: bool) {
        if self.enabled.replace(enabled) == enabled {
            return;
        }
        if !enabled {
            let editors: Vec<EditorView> = self.docs.borrow().values().filter_map(|d| d.editor.upgrade()).collect();
            for editor in editors {
                self.detach(&editor);
            }
            self.stop_all();
        }
        self.changed();
    }

    /// Have `editor`'s document followed by its language's server, if there
    /// is one. Safe to call repeatedly: it notices a new file name or
    /// language, and otherwise does nothing.
    pub fn attach(&self, editor: &EditorView) {
        // Not for copies of remote documents: their project is elsewhere.
        let target = if self.enabled.get() {
            editor.file_path().filter(|p| !crate::editor::remote::is_cache_path(p)).zip(editor.language_id())
        } else {
            None
        };
        // Where its project's tools run, and what it is called there.
        let place = target.as_ref().map(|(path, _)| tools::target_for(path)).unwrap_or_default();
        let there = target.as_ref().map(|(path, _)| execution::path_in(&place, path).unwrap_or_else(|| path.clone()));
        let uri = there.as_ref().map(|path| protocol::path_to_uri(path));
        if uri.is_some()
            && editor.lsp_uri() == uri
            && self.docs.borrow().get(uri.as_ref().unwrap()).is_some_and(|doc| doc.client.target == place)
        {
            return;
        }
        self.detach(editor);
        let (Some((path, language)), Some(there), Some(uri)) = (target, there, uri) else {
            editor.set_lsp_note(None);
            self.changed();
            return;
        };

        let lookup = match &place {
            Target::Host => servers::find(&language, &self.overrides.borrow(), &self.search_path.borrow()),
            Target::Box { name, id } => match self.find_in_box(editor, name, id, &language, &path) {
                Ok(lookup) => lookup,
                Err(note) => {
                    editor.set_lsp_note(Some(note));
                    self.changed();
                    return;
                }
            },
        };
        let server = match lookup {
            Lookup::Found(server) => server,
            Lookup::NotInstalled(names) => {
                editor.set_lsp_note(Some(match &place {
                    Target::Host => format!("No language server (install {})", names.join(" or ")),
                    Target::Box { name, .. } => format!("No language server in {} (install {} there)", name, names.join(" or ")),
                }));
                self.changed();
                return;
            }
            Lookup::Disabled | Lookup::Unknown => {
                editor.set_lsp_note(None);
                self.changed();
                return;
            }
        };
        let root = servers::project_root(&there, &server.root_markers);
        // A server that can run the project's code starts only in a folder
        // the user trusts: the folder may have come from anywhere.
        if servers::runs_project_code(&server) && !crate::config::trust::is_trusted(&root) {
            editor.set_lsp_note(Some(format!("{} waits until you trust this folder", server.name)));
            self.waiting.borrow_mut().retain(|(e, _)| e.upgrade().is_some_and(|e| &e != editor));
            self.waiting.borrow_mut().push((editor.downgrade(), root.clone()));
            if !self.declined.borrow().contains(&root) {
                editor.offer_folder_trust(&root, &server.name);
            }
            self.changed();
            return;
        }
        let client = match self.client_for(&place, &server, &root) {
            Ok(client) => client,
            Err(e) => {
                editor.set_lsp_note(Some(format!("{} could not start: {}", server.name, e)));
                self.changed();
                return;
            }
        };

        client.learn_names(&path, &there);
        client.notify(
            "textDocument/didOpen",
            json!({ "textDocument": {
                "uri": uri, "languageId": server.language_id, "version": 1, "text": editor.text(),
            } }),
        );
        let doc = Rc::new(Doc {
            uri: uri.clone(),
            path: path.clone(),
            editor: editor.downgrade(),
            client,
            version: Cell::new(1),
            dirty: Cell::new(false),
            timer: RefCell::new(None),
            handler: RefCell::new(None),
        });
        if let Some(buffer) = editor.text_buffer() {
            let weak = Rc::downgrade(&doc);
            let handler = buffer.connect_changed(move |_| {
                if let Some(doc) = weak.upgrade() {
                    doc.dirty.set(true);
                    schedule_flush(&doc);
                }
            });
            doc.handler.replace(Some((buffer, handler)));
        }
        self.docs.borrow_mut().insert(uri.clone(), doc.clone());
        editor.set_lsp_uri(Some(uri));
        editor.set_lsp_note(None);
        let reported = self.take_unopened(&path);
        if let Some((diagnostics, encoding)) = reported {
            editor.show_lsp_diagnostics(&diagnostics, encoding);
        }
        self.changed();
    }

    /// The server for `language` in the box `name`, `id`, for the document
    /// `path`. While that isn't known, or if the box can't be used, a note
    /// for the document, which is attached again once there is more to say.
    /// This never starts a box: opening a document mustn't.
    fn find_in_box(&self, editor: &EditorView, name: &str, id: &str, language: &str, path: &Path) -> Result<Lookup, String> {
        let candidates = match servers::candidates(language, &self.overrides.borrow()) {
            Ok(candidates) => candidates,
            Err(none) => return Ok(none),
        };
        let looking = format!("Looking in {}\u{2026}", name);
        let wait = || {
            let mut waiting = self.box_waiting.borrow_mut();
            waiting.retain(|(_, e)| e.upgrade().is_some_and(|e| &e != editor));
            waiting.push((id.to_string(), editor.downgrade()));
        };
        let known = match self.boxes.borrow().get(id) {
            Some(BoxState::Ready) if boxes::is_ready(id) => Ok(()),
            Some(BoxState::Ready) => Err((looking.clone(), true)),
            Some(BoxState::Asking) => Err((looking.clone(), false)),
            Some(BoxState::Unusable(why, when)) => Err((why.clone(), when.elapsed() > ASK_AGAIN)),
            None => Err((looking.clone(), true)),
        };
        if let Err((note, ask)) = known {
            wait();
            if ask {
                self.ask_box(name, id, None);
            }
            return Err(note);
        }
        if execution::boxes::path_in(id, path).is_none() {
            return Err(boxes::Problem::NotShared(path.parent().unwrap_or(path).to_path_buf()).explain(name));
        }
        let key = (id.to_string(), language.to_string());
        let found = self.in_boxes.borrow().get(&key).cloned();
        match found {
            Some((lookup @ Lookup::Found(_), _)) => Ok(lookup),
            // One may have been installed since.
            Some((lookup, when)) if when.elapsed() < ASK_AGAIN => Ok(lookup),
            other => {
                wait();
                self.ask_box(name, id, Some((language.to_string(), candidates)));
                other.map(|(lookup, _)| lookup).ok_or(looking)
            }
        }
    }

    /// Ask the box `name`, `id`, whether it is ready, or, once it is, which
    /// of a language's servers it has. Then its documents are attached
    /// again.
    fn ask_box(&self, name: &str, id: &str, find: Option<(String, servers::Candidates)>) {
        self.boxes.borrow_mut().insert(id.to_string(), BoxState::Asking);
        let target = Target::Box { name: name.to_string(), id: id.to_string() };
        glib::MainContext::default().spawn_local(async move {
            let Target::Box { name, id } = &target else { return };
            let answer = match find {
                None => execution::ready(&target, None, false, Default::default()).await,
                Some((language, candidates)) => {
                    let (box_id, wanted) = (id.clone(), candidates.clone());
                    let found = gio::spawn_blocking(move || boxes::first_installed(&box_id, &wanted.programs())).await;
                    found.unwrap_or(Err(boxes::Problem::Stopped)).map(|found| {
                        let found = (candidates.found(found), Instant::now());
                        manager().in_boxes.borrow_mut().insert((id.clone(), language), found);
                    })
                }
            };
            let manager = manager();
            // Chosen anew or restarted meanwhile: what was asked is old.
            if !matches!(manager.boxes.borrow().get(id), Some(BoxState::Asking)) {
                return;
            }
            let state = match answer {
                Ok(()) => BoxState::Ready,
                Err(boxes::Problem::Stopped) => {
                    BoxState::Unusable(format!("Language servers wait for the box {} to be started", name), Instant::now())
                }
                Err(problem) => BoxState::Unusable(problem.explain(name), Instant::now()),
            };
            manager.boxes.borrow_mut().insert(id.clone(), state);
            manager.attach_waiting(id);
        });
    }

    /// Attach the documents waiting for the box `id` again.
    fn attach_waiting(&self, id: &str) {
        let mut waiting = self.box_waiting.borrow_mut();
        let ours: Vec<EditorView> = waiting.iter().filter(|(of, _)| of == id).filter_map(|(_, e)| e.upgrade()).collect();
        waiting.retain(|(of, e)| of != id && e.upgrade().is_some());
        drop(waiting);
        for editor in ours {
            self.attach(&editor);
        }
    }

    /// The box `target` is running: its documents needn't wait any longer.
    pub fn box_ready(&self, target: &Target) {
        let Target::Box { id, .. } = target else { return };
        if matches!(self.boxes.borrow().get(id), Some(BoxState::Unusable(..))) {
            self.boxes.borrow_mut().insert(id.clone(), BoxState::Ready);
            self.attach_waiting(id);
        }
        // Servers that ended with the box, when it was stopped.
        let gone: Vec<EditorView> = self
            .docs
            .borrow()
            .values()
            .filter(|doc| doc.client.target == *target && doc.client.state() == State::Stopped)
            .filter_map(|doc| doc.editor.upgrade())
            .collect();
        for editor in gone {
            self.detach(&editor);
            self.attach(&editor);
        }
    }

    /// Another test may have had a box with the same ID.
    #[cfg(test)]
    pub(crate) fn forget_boxes_for_test(&self) {
        self.boxes.borrow_mut().clear();
        self.in_boxes.borrow_mut().clear();
    }

    fn forget_box(&self, id: &str) {
        self.boxes.borrow_mut().remove(id);
        self.in_boxes.borrow_mut().retain(|(of, _), _| of != id);
    }

    /// Where the tools of the project in `folder` run was changed: stop the
    /// servers that ran elsewhere, forget what they found, and have the
    /// documents they followed, and `editor`'s, followed by those of the new
    /// place.
    pub fn place_changed(&self, folder: &Path, editor: Option<&EditorView>) {
        if let Target::Box { id, .. } = tools::target_for(folder) {
            self.forget_box(&id);
        }
        let moved: Vec<Rc<Doc>> =
            self.docs.borrow().values().filter(|doc| tools::target_for(&doc.path) != doc.client.target).cloned().collect();
        let mut editors: Vec<EditorView> = moved.iter().filter_map(|doc| doc.editor.upgrade()).collect();
        for editor in &editors {
            self.detach(editor);
        }
        let in_use = |client: &Rc<Client>| self.docs.borrow().values().any(|doc| Rc::ptr_eq(&doc.client, client));
        let left: Vec<Rc<Client>> = self
            .clients
            .borrow()
            .iter()
            .filter(|client| !in_use(client) && tools::target_for(&client.root) != client.target)
            .chain(moved.iter().map(|doc| &doc.client).filter(|client| !in_use(client)))
            .cloned()
            .collect();
        for client in left {
            if client.state() != State::Stopped {
                client.stop();
            }
            self.unopened.borrow_mut().retain(|_, (_, _, by)| *by != client.id());
            self.clients.borrow_mut().retain(|c| !Rc::ptr_eq(c, &client));
        }
        editors.extend(editor.filter(|e| !editors.contains(e)).cloned().into_iter().collect::<Vec<_>>());
        for editor in &editors {
            self.attach(editor);
        }
        self.changed();
    }

    /// The servers `editor`'s document could use, if the box its project
    /// uses has none of them.
    pub fn missing_in_box(&self, editor: &EditorView) -> Option<(Target, Vec<String>)> {
        let path = editor.file_path()?;
        let target = tools::target_for(&path);
        let Target::Box { id, .. } = &target else { return None };
        match self.in_boxes.borrow().get(&(id.clone(), editor.language_id()?)) {
            Some((Lookup::NotInstalled(names), _)) => Some((target.clone(), names.clone())),
            _ => None,
        }
    }

    /// What was reported for `path` before it was open, whatever name the
    /// server gave it.
    fn take_unopened(&self, path: &Path) -> Option<(Vec<Diagnostic>, Encoding)> {
        let mut unopened = self.unopened.borrow_mut();
        let key = if unopened.contains_key(path) {
            path.to_path_buf()
        } else {
            unopened.keys().find(|key| same_file(key, path))?.clone()
        };
        unopened.remove(&key).map(|(diagnostics, encoding, _)| (diagnostics, encoding))
    }

    /// Stop following `editor`'s document (its tab closed, or it changed
    /// file).
    pub fn detach(&self, editor: &EditorView) {
        if let Some(uri) = editor.lsp_uri() {
            editor.set_lsp_uri(None);
            editor.clear_lsp_diagnostics();
            self.close_uri(&uri);
        }
    }

    /// Tell the server a document is closed. For editors being destroyed,
    /// which can no longer be asked for their URI.
    pub fn close_uri(&self, uri: &str) {
        let Some(doc) = self.docs.borrow_mut().remove(uri) else { return };
        if let Some(timer) = doc.timer.take() {
            timer.remove();
        }
        if let Some((buffer, handler)) = doc.handler.take() {
            buffer.disconnect(handler);
        }
        doc.client.notify("textDocument/didClose", json!({ "textDocument": doc.identifier() }));
    }

    /// The followed document shown in `editor`, with the server's copy of
    /// the text brought up to date, ready for a request.
    pub fn document(&self, editor: &EditorView) -> Option<Rc<Doc>> {
        let uri = editor.lsp_uri()?;
        let doc = self.docs.borrow().get(&uri).cloned()?;
        flush(&doc);
        Some(doc)
    }

    /// What the server following `editor`'s document can do, once it is
    /// running. Unlike `document`, this sends nothing.
    pub fn capabilities(&self, editor: &EditorView) -> Option<protocol::Capabilities> {
        let uri = editor.lsp_uri()?;
        let doc = self.docs.borrow().get(&uri).cloned()?;
        (doc.client.state() == State::Ready).then(|| doc.client.capabilities())
    }

    /// The server following `editor`'s document, whatever its state.
    pub fn client_of(&self, editor: &EditorView) -> Option<Rc<Client>> {
        let uri = editor.lsp_uri()?;
        self.docs.borrow().get(&uri).map(|d| d.client.clone())
    }

    /// Every problem the language servers report, in open documents and
    /// in others, by file and then by place. Hints are left out.
    pub fn problems(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for doc in self.docs.borrow().values() {
            let Some(editor) = doc.editor.upgrade() else { continue };
            for (line, column, d) in editor.lsp_problem_list() {
                problems.push(Problem {
                    path: doc.path.clone(),
                    severity: d.severity,
                    message: d.describe(),
                    line,
                    column,
                    position: None,
                });
            }
        }
        for (path, (diagnostics, encoding, _)) in self.unopened.borrow().iter() {
            for d in diagnostics.iter().filter(|d| d.severity != Severity::Hint) {
                problems.push(Problem {
                    path: path.clone(),
                    severity: d.severity,
                    message: d.describe(),
                    line: d.range.start.line,
                    column: d.range.start.character,
                    position: Some((d.range.start, *encoding)),
                });
            }
        }
        problems.sort_by(|a, b| (&a.path, a.line, a.column, a.severity).cmp(&(&b.path, b.line, b.column, b.severity)));
        problems
    }

    /// The servers running now, the one following `editor` first.
    pub fn running_clients(&self, editor: Option<&EditorView>) -> Vec<Rc<Client>> {
        let mut clients: Vec<Rc<Client>> = self.clients.borrow().iter().filter(|c| c.state() == State::Ready).cloned().collect();
        let own = editor.and_then(|e| self.client_of(e));
        if let Some(own) = own {
            clients.retain(|c| !Rc::ptr_eq(c, &own));
            if own.state() == State::Ready {
                clients.insert(0, own);
            }
        }
        clients
    }

    /// Have `applier` make the edits servers send.
    pub fn set_edit_applier(&self, applier: EditApplier) {
        self.edit_applier.replace(Some(applier));
    }

    /// Have `opener` open the files servers ask to show.
    pub fn set_document_opener(&self, opener: DocumentOpener) {
        self.document_opener.replace(Some(opener));
    }

    /// Show what a server asks to (`window/showDocument`): a file in a tab,
    /// or a web page in the browser. `here` gives the name here of a file
    /// the server names, if it is here.
    pub fn show_document(&self, encoding: Encoding, params: &Value, here: impl Fn(PathBuf) -> Option<PathBuf>) -> bool {
        let Some(uri) = params["uri"].as_str() else { return false };
        let external = params["external"].as_bool().unwrap_or(false);
        let opener = self.document_opener.borrow().clone();
        match (protocol::uri_to_path(uri), opener) {
            (Some(path), Some(opener)) if !external => {
                let Some(path) = here(path) else { return false };
                let start = params["selection"]["start"].clone();
                let position = start["line"].as_u64().map(|line| protocol::Position {
                    line: line as u32,
                    character: start["character"].as_u64().unwrap_or(0) as u32,
                });
                opener(&path, position.map(|p| (p, encoding)))
            }
            // Only a web page goes to the browser. A server (perhaps
            // started on a stranger's project) mustn't make indiEdit open
            // whatever a scheme handler, or a file's type, would run.
            _ => match crate::editor::markup::link_target(uri, None) {
                crate::editor::markup::LinkTarget::Web(page) if page.starts_with("http") => open_web_page(&page),
                _ => {
                    log::info!("Not showing {uri} for a language server: only web pages and files are shown");
                    false
                }
            },
        }
    }

    /// Make a `WorkspaceEdit` a server working on `root` sent. Without a
    /// window to open files in, only open documents can be changed.
    pub fn apply_workspace_edit(&self, encoding: Encoding, edit: &Value, root: &Path) -> bool {
        let changes = super::actions::WorkspaceChanges::from_edit(edit, encoding, root);
        let skipped = changes.skipped;
        let applier = self.edit_applier.borrow().clone();
        let made = match applier {
            Some(applier) => applier(&changes),
            None => super::actions::apply(&changes, |path| self.editor_for(path)).is_empty(),
        };
        made && skipped == 0
    }

    /// The editor showing `path`, if a server is following it.
    pub fn editor_for(&self, path: &Path) -> Option<EditorView> {
        self.docs.borrow().values().find(|d| same_file(&d.path, path)).and_then(|d| d.editor.upgrade())
    }

    /// `editor` was saved: some servers re-check a file only then.
    pub fn saved(&self, editor: &EditorView) {
        if let Some(doc) = self.document(editor) {
            if doc.client.capabilities().save {
                doc.client.notify("textDocument/didSave", json!({ "textDocument": doc.identifier() }));
            }
        }
    }

    /// A line for the status bar about `editor`'s language server.
    pub fn status(&self, editor: &EditorView) -> Option<String> {
        let doc = editor.lsp_uri().and_then(|uri| self.docs.borrow().get(&uri).cloned());
        let Some(doc) = doc else { return editor.lsp_note() };
        let name = &doc.client.server.name;
        Some(match doc.client.state() {
            State::Starting => format!("{}: starting\u{2026}", name),
            // What it last complained of may say why.
            State::Stopped => match doc.client.recent_errors().last() {
                Some(error) => format!("{} stopped: {}", name, error.trim()),
                None => format!("{} stopped", name),
            },
            State::Ready => match doc.client.progress() {
                Some(progress) => format!("{}: {}", name, progress),
                None => match editor.lsp_problem_counts() {
                    (0, 0) => name.clone(),
                    (errors, warnings) => format!("{}: {}", name, problem_tally(errors, warnings)),
                },
            },
        })
    }

    /// Restart the server following `editor`'s document, and re-read
    /// `language_servers.toml`.
    pub fn restart(&self, editor: &EditorView) {
        if !self.fixed_search_path.get() {
            self.overrides.replace(servers::load_overrides(&config_path()));
            self.search_path.replace(crate::execution::programs::search_path());
        }
        if let Target::Box { id, .. } = editor.file_path().map(|path| tools::target_for(&path)).unwrap_or_default() {
            self.forget_box(&id);
        }
        let client = editor.lsp_uri().and_then(|uri| self.docs.borrow().get(&uri).map(|d| d.client.clone()));
        let editors: Vec<EditorView> = match &client {
            Some(client) => self
                .docs
                .borrow()
                .values()
                .filter(|d| Rc::ptr_eq(&d.client, client))
                .filter_map(|d| d.editor.upgrade())
                .collect(),
            None => vec![editor.clone()],
        };
        for e in &editors {
            self.detach(e);
        }
        if let Some(client) = client {
            client.stop();
            self.clients.borrow_mut().retain(|c| !Rc::ptr_eq(c, &client));
        }
        for e in &editors {
            self.attach(e);
        }
    }

    /// Shut every server down, for when the application quits.
    pub fn stop_all(&self) {
        let clients: Vec<Rc<Client>> = self.clients.borrow_mut().drain(..).collect();
        for client in &clients {
            client.stop();
        }
    }

    fn client_for(&self, target: &Target, server: &servers::Server, root: &Path) -> std::io::Result<Rc<Client>> {
        let existing = self
            .clients
            .borrow()
            .iter()
            .find(|c| c.target == *target && c.server.command == server.command && c.root == root && c.state() != State::Stopped)
            .cloned();
        if let Some(client) = existing {
            return Ok(client);
        }
        let client = Client::start(target, server.clone(), root)?;
        let manager: Weak<Manager> = MANAGER.with(Rc::downgrade);
        let weak = manager.clone();
        client.connect_notification(move |client, method, params| {
            if let Some(manager) = weak.upgrade() {
                manager.notification(client, method, params);
            }
        });
        let weak = manager.clone();
        client.connect_apply_edit(move |client, edit| {
            weak.upgrade().is_some_and(|m| m.apply_workspace_edit(client.capabilities().encoding, edit, &client.root))
        });
        let weak = manager.clone();
        client.connect_show_document(move |client, params| {
            weak.upgrade().is_some_and(|m| m.show_document(client.capabilities().encoding, params, |path| {
                execution::here(&client.target, &path).map(|path| client.name_here(path))
            }))
        });
        client.connect_state_changed(move |_| {
            if let Some(manager) = manager.upgrade() {
                manager.changed();
            }
        });
        self.clients.borrow_mut().retain(|c| c.state() != State::Stopped);
        self.clients.borrow_mut().push(client.clone());
        Ok(client)
    }

    fn notification(&self, client: &Client, method: &str, params: &Value) {
        if method != "textDocument/publishDiagnostics" {
            return;
        }
        let Some((path, diagnostics)) = protocol::parse_diagnostics(params) else { return };
        // Of a file only its box has: not to be taken for one here.
        let Some(path) = execution::here(&client.target, &path) else { return };
        let path = client.name_here(path);
        // Servers may name a file differently (resolving links, say), so
        // match by the file itself.
        let doc = self.docs.borrow().values().find(|d| same_file(&d.path, &path)).cloned();
        match doc.and_then(|d| d.editor.upgrade().map(|e| (d, e))) {
            Some((_, editor)) => editor.show_lsp_diagnostics(&diagnostics, client.capabilities().encoding),
            None => {
                let mut unopened = self.unopened.borrow_mut();
                if diagnostics.is_empty() {
                    unopened.remove(&path);
                } else {
                    unopened.insert(path, (diagnostics, client.capabilities().encoding, client.id()));
                }
            }
        }
        self.changed();
    }
}

fn schedule_flush(doc: &Rc<Doc>) {
    if let Some(timer) = doc.timer.take() {
        timer.remove();
    }
    let weak = Rc::downgrade(doc);
    let timer = glib::timeout_add_local_once(CHANGE_DELAY, move || {
        if let Some(doc) = weak.upgrade() {
            doc.timer.replace(None);
            flush(&doc);
        }
    });
    doc.timer.replace(Some(timer));
}

/// Send the server the document's current text, if it changed.
fn flush(doc: &Doc) {
    if !doc.dirty.replace(false) {
        return;
    }
    if let Some(timer) = doc.timer.take() {
        timer.remove();
    }
    let Some(editor) = doc.editor.upgrade() else { return };
    let version = doc.version.get() + 1;
    doc.version.set(version);
    doc.client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": doc.uri, "version": version },
            // The whole text: allowed whichever way the server syncs.
            "contentChanges": [{ "text": editor.text() }],
        }),
    );
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// "2 errors, 1 warning".
pub fn problem_tally(errors: usize, warnings: usize) -> String {
    let plural = |n: usize, word: &str| format!("{} {}{}", n, word, if n == 1 { "" } else { "s" });
    match (errors, warnings) {
        (0, 0) => "no problems".to_string(),
        (e, 0) => plural(e, "error"),
        (0, w) => plural(w, "warning"),
        (e, w) => format!("{}, {}", plural(e, "error"), plural(w, "warning")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server asking to show something opens only a web page in the
    /// browser (and a file in a tab, given a window to open it in).
    #[test]
    fn servers_can_open_only_web_pages() {
        let servers = Manager::new();
        for uri in ["evilscheme:payload", "file:///proc/self/cwd/evil.jar", "smb://host/share", "javascript:alert(1)", "ms-word:ofe|u|https://x/y.docx", "mailto:a@b.c"] {
            for external in [true, false] {
                let params = json!({ "uri": uri, "external": external });
                assert!(!servers.show_document(Encoding::Utf16, &params, Some), "{uri} was opened");
            }
        }
        assert!(SHOWN_PAGES.with(|shown| shown.borrow().is_empty()));
        assert!(servers.show_document(Encoding::Utf16, &json!({ "uri": "https://example.com/docs", "external": true }), Some));
        assert_eq!(SHOWN_PAGES.with(|shown| shown.borrow().clone()), ["https://example.com/docs"]);
    }
}
