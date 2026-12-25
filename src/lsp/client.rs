//! One running language server: a process spoken to over its standard input
//! and output.
//!
//! Writing happens on a thread of its own, so a server slow to read can never
//! stall the window. Reading happens on another; its messages are queued and
//! handled on the main loop in the order they arrived. Requests and
//! notifications made before the server has answered `initialize` wait in a
//! queue, as the protocol requires.

use super::protocol::{self, Capabilities};
use super::servers::Server;
use crate::execution::{self, Job, Request, Target};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::{Rc, Weak};
use std::sync::{mpsc, Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Starting,
    Ready,
    /// The server failed to start, or stopped.
    Stopped,
}

enum Event {
    Message(Value),
    Exited,
}

type Callback = Box<dyn FnOnce(Result<Value, String>)>;

/// Work a server reports doing (`$/progress`).
struct Progress {
    token: String,
    title: String,
    message: String,
    percent: Option<u64>,
}

impl Progress {
    /// "Indexing – 3/4 files 75%".
    fn describe(&self) -> String {
        let mut text = match (self.title.is_empty(), self.message.is_empty()) {
            (false, false) => format!("{} \u{2013} {}", self.title, self.message),
            (false, true) => self.title.clone(),
            (true, _) => self.message.clone(),
        };
        if let Some(percent) = self.percent {
            text = format!("{} {}%", text, percent).trim_start().to_string();
        }
        text
    }
}
type NotificationHandler = Box<dyn Fn(&Client, &str, &Value)>;

pub struct Client {
    id: u64,
    pub server: Server,
    pub root: PathBuf,
    /// Where it runs.
    pub target: Target,
    /// Where the user's names for the project's files and the server's
    /// differ: the folder by the one and by the other (`/home`, `/var/home`).
    names: RefCell<Option<(PathBuf, PathBuf)>>,
    job: Job,
    writer: mpsc::Sender<Vec<u8>>,
    next_request: Cell<i64>,
    pending: RefCell<HashMap<i64, Callback>>,
    state: Cell<State>,
    capabilities: RefCell<Capabilities>,
    /// Messages waiting for the server to finish initializing.
    queue: RefCell<Vec<Value>>,
    /// Work the server reports doing.
    progress: RefCell<Vec<Progress>>,
    /// The last lines the server wrote to its error output.
    errors: Arc<Mutex<VecDeque<String>>>,
    on_notification: RefCell<Option<NotificationHandler>>,
    on_state: RefCell<Option<Box<dyn Fn(&Client)>>>,
    on_apply_edit: RefCell<Option<ApplyEditHandler>>,
    on_show_document: RefCell<Option<ApplyEditHandler>>,
}

type ApplyEditHandler = Box<dyn Fn(&Client, &Value) -> bool>;

thread_local! {
    /// Running clients, for the main loop to deliver their messages to.
    static CLIENTS: RefCell<HashMap<u64, Weak<Client>>> = RefCell::new(HashMap::new());
}

/// Stderr lines kept to explain a server that stopped.
const KEPT_ERROR_LINES: usize = 20;

impl Client {
    /// Start `server` on `target` (ready, if it is a box) for the project
    /// at `root`, as that is called there, and begin initializing it.
    pub fn start(target: &Target, server: Server, root: &Path) -> io::Result<Rc<Client>> {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

        let (mut child, job) = execution::start(target, &Request::new(&server.command, root), |command| {
            command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        })?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");

        let (writer, outgoing) = mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new().name(format!("lsp-write-{}", server.name)).spawn(move || {
            for bytes in outgoing {
                if stdin.write_all(&bytes).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        })?;

        let errors = Arc::new(Mutex::new(VecDeque::new()));
        let kept = errors.clone();
        let name = server.name.clone();
        std::thread::Builder::new().name(format!("lsp-err-{}", server.name)).spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                log::debug!("{}: {}", name, line);
                let mut kept = kept.lock().unwrap();
                if kept.len() == KEPT_ERROR_LINES {
                    kept.pop_front();
                }
                kept.push_back(line);
            }
        })?;

        let inbox: Arc<Mutex<VecDeque<Event>>> = Arc::new(Mutex::new(VecDeque::new()));
        let deliver = move |inbox: &Arc<Mutex<VecDeque<Event>>>, event: Event| {
            let was_empty = {
                let mut queue = inbox.lock().unwrap();
                queue.push_back(event);
                queue.len() == 1
            };
            // One wake-up per batch; the main loop drains everything queued.
            if was_empty {
                let inbox = inbox.clone();
                glib::MainContext::default().invoke(move || drain(id, &inbox));
            }
        };
        let ended = job.clone();
        std::thread::Builder::new().name(format!("lsp-read-{}", server.name)).spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(message)) = protocol::read_message(&mut reader) {
                deliver(&inbox, Event::Message(message));
            }
            let _ = child.wait();
            ended.ended();
            deliver(&inbox, Event::Exited);
        })?;

        let client = Rc::new(Client {
            id,
            server,
            root: root.to_path_buf(),
            target: target.clone(),
            names: RefCell::new(None),
            job,
            writer,
            next_request: Cell::new(1),
            pending: RefCell::new(HashMap::new()),
            state: Cell::new(State::Starting),
            capabilities: RefCell::new(Capabilities::default()),
            queue: RefCell::new(Vec::new()),
            progress: RefCell::new(Vec::new()),
            errors,
            on_notification: RefCell::new(None),
            on_state: RefCell::new(None),
            on_apply_edit: RefCell::new(None),
            on_show_document: RefCell::new(None),
        });
        CLIENTS.with(|c| c.borrow_mut().insert(id, Rc::downgrade(&client)));
        client.initialize();
        Ok(client)
    }

    fn initialize(self: &Rc<Self>) {
        let root_uri = protocol::path_to_uri(&self.root);
        let name = self.root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let params = json!({
            // Some servers watch this process and quit when it is gone; in a
            // box they may not be able to see it, and would quit at once.
            "processId": if self.target.is_box() { Value::Null } else { json!(std::process::id()) },
            "clientInfo": { "name": "indiEdit", "version": env!("CARGO_PKG_VERSION") },
            "rootUri": root_uri,
            "rootPath": self.root,
            "workspaceFolders": [{ "uri": root_uri, "name": name }],
            "capabilities": protocol::client_capabilities(),
        });
        let client = Rc::downgrade(self);
        let id = self.next_id();
        self.pending.borrow_mut().insert(
            id,
            Box::new(move |result| {
                let Some(client) = client.upgrade() else { return };
                match result {
                    Ok(result) => {
                        client.capabilities.replace(protocol::parse_capabilities(&result));
                        client.state.set(State::Ready);
                        client.write(&json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }));
                        for message in client.queue.take() {
                            client.write(&message);
                        }
                    }
                    Err(e) => {
                        log::warn!("{} did not initialize: {}", client.server.name, e);
                        client.stop();
                    }
                }
                client.state_changed();
            }),
        );
        self.write(&json!({ "jsonrpc": "2.0", "id": id, "method": "initialize", "params": params }));
    }

    /// The document the user knows as `here` is `there` to the server.
    pub fn learn_names(&self, here: &Path, there: &Path) {
        let (mut here, mut there) = (here.to_path_buf(), there.to_path_buf());
        while here.file_name().is_some() && here.file_name() == there.file_name() {
            here.pop();
            there.pop();
        }
        self.names.replace((here != there).then_some((here, there)));
    }

    /// The user's name for the file the server calls `path`, so that it is
    /// opened by the name the project's other documents have.
    pub fn name_here(&self, path: PathBuf) -> PathBuf {
        let names = self.names.borrow();
        names.as_ref().and_then(|(here, there)| Some(here.join(path.strip_prefix(there).ok()?))).unwrap_or(path)
    }

    /// Which server this is, of all started.
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn state(&self) -> State {
        self.state.get()
    }

    pub fn capabilities(&self) -> Capabilities {
        self.capabilities.borrow().clone()
    }

    /// What the server says it is busy with, such as "Indexing 40%".
    pub fn progress(&self) -> Option<String> {
        self.progress.borrow().last().map(Progress::describe)
    }

    /// The last things the server wrote to its error output.
    pub fn recent_errors(&self) -> Vec<String> {
        self.errors.lock().unwrap().iter().cloned().collect()
    }

    /// Be told of the server's notifications (other than progress and log
    /// messages, which are handled here).
    pub fn connect_notification<F: Fn(&Client, &str, &Value) + 'static>(&self, f: F) {
        self.on_notification.replace(Some(Box::new(f)));
    }

    /// Be told when the state or progress changes.
    pub fn connect_state_changed<F: Fn(&Client) + 'static>(&self, f: F) {
        self.on_state.replace(Some(Box::new(f)));
    }

    /// Be asked to make a `WorkspaceEdit` the server sends (as it does to
    /// carry out some quick fixes); `f` says whether it was made.
    pub fn connect_apply_edit<F: Fn(&Client, &Value) -> bool + 'static>(&self, f: F) {
        self.on_apply_edit.replace(Some(Box::new(f)));
    }

    /// Be asked to show a document or web page (`window/showDocument`);
    /// `f` gets the request's parameters and says whether it was shown.
    pub fn connect_show_document<F: Fn(&Client, &Value) -> bool + 'static>(&self, f: F) {
        self.on_show_document.replace(Some(Box::new(f)));
    }

    fn state_changed(&self) {
        if let Some(f) = self.on_state.borrow().as_ref() {
            f(self);
        }
    }

    fn next_id(&self) -> i64 {
        let id = self.next_request.get();
        self.next_request.set(id + 1);
        id
    }

    /// Send a request; `callback` gets the result, or an error message (also
    /// if the server stops first).
    pub fn request(&self, method: &str, params: Value, callback: impl FnOnce(Result<Value, String>) + 'static) {
        if self.state.get() == State::Stopped {
            callback(Err(format!("{} is not running", self.server.name)));
            return;
        }
        let id = self.next_id();
        self.pending.borrow_mut().insert(id, Box::new(callback));
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
    }

    /// `request`, for async code.
    pub fn call(&self, method: &str, params: Value) -> impl std::future::Future<Output = Result<Value, String>> {
        let (sender, receiver) = futures_channel::oneshot::channel();
        self.request(method, params, move |result| {
            let _ = sender.send(result);
        });
        async move { receiver.await.unwrap_or_else(|_| Err("no answer".to_string())) }
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    fn send(&self, message: Value) {
        match self.state.get() {
            State::Starting => self.queue.borrow_mut().push(message),
            State::Ready => self.write(&message),
            State::Stopped => {}
        }
    }

    fn write(&self, message: &Value) {
        let _ = self.writer.send(protocol::encode_message(message));
    }

    fn handle(&self, event: Event) {
        let message = match event {
            // One that was told to stop may still be answering.
            Event::Message(_) if self.state.get() == State::Stopped => return,
            Event::Message(message) => message,
            Event::Exited => {
                self.state.set(State::Stopped);
                let pending: Vec<Callback> = self.pending.borrow_mut().drain().map(|(_, c)| c).collect();
                for callback in pending {
                    callback(Err(format!("{} stopped", self.server.name)));
                }
                self.progress.borrow_mut().clear();
                self.state_changed();
                return;
            }
        };
        let method = message["method"].as_str();
        let id = message.get("id").cloned();
        match (method, id) {
            // A reply to one of our requests.
            (None, Some(id)) => {
                let Some(id) = id.as_i64() else { return };
                let Some(callback) = self.pending.borrow_mut().remove(&id) else { return };
                match message.get("error") {
                    Some(error) => callback(Err(error["message"].as_str().unwrap_or("request failed").to_string())),
                    None => callback(Ok(message["result"].clone())),
                }
            }
            // A request from the server: answer it, even if only with null,
            // as some servers wait for the answer.
            (Some(method), Some(id)) => {
                let params = &message["params"];
                let reply = match method {
                    "workspace/configuration" => {
                        let count = params["items"].as_array().map_or(0, Vec::len);
                        json!({ "result": vec![Value::Null; count] })
                    }
                    "workspace/workspaceFolders" => json!({ "result": [{
                        "uri": protocol::path_to_uri(&self.root),
                        "name": self.root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                    }] }),
                    "client/registerCapability"
                    | "client/unregisterCapability"
                    | "window/workDoneProgress/create"
                    | "window/showMessageRequest" => json!({ "result": null }),
                    "window/showDocument" => {
                        let shown = self.on_show_document.borrow().as_ref().is_some_and(|f| f(self, params));
                        json!({ "result": { "success": shown } })
                    }
                    "workspace/applyEdit" => {
                        let applied = self.on_apply_edit.borrow().as_ref().is_some_and(|f| f(self, &params["edit"]));
                        match applied {
                            true => json!({ "result": { "applied": true } }),
                            false => json!({ "result": { "applied": false, "failureReason": "not every change could be made" } }),
                        }
                    }
                    _ => json!({ "error": { "code": -32601, "message": format!("{} is not supported", method) } }),
                };
                let mut reply = reply;
                reply["jsonrpc"] = json!("2.0");
                reply["id"] = id;
                self.write(&reply);
            }
            (Some("$/progress"), None) => self.track_progress(&message["params"]),
            (Some("window/logMessage"), None) => {
                log::debug!("{}: {}", self.server.name, message["params"]["message"].as_str().unwrap_or(""));
            }
            (Some("window/showMessage"), None) => {
                log::info!("{}: {}", self.server.name, message["params"]["message"].as_str().unwrap_or(""));
            }
            (Some(method), None) => {
                if let Some(f) = self.on_notification.borrow().as_ref() {
                    f(self, method, &message["params"]);
                }
            }
            (None, None) => {}
        }
    }

    fn track_progress(&self, params: &Value) {
        let token = params["token"].to_string();
        let value = &params["value"];
        {
            let mut progress = self.progress.borrow_mut();
            match value["kind"].as_str() {
                Some(kind @ ("begin" | "report")) => {
                    let i = match progress.iter().position(|p| p.token == token) {
                        Some(i) => i,
                        None => {
                            progress.push(Progress { token, title: String::new(), message: String::new(), percent: None });
                            progress.len() - 1
                        }
                    };
                    let work = &mut progress[i];
                    if kind == "begin" {
                        work.title = value["title"].as_str().unwrap_or("").to_string();
                    }
                    // A report leaves out what has not changed.
                    if let Some(message) = value["message"].as_str() {
                        work.message = message.to_string();
                    }
                    if let Some(percent) = value["percentage"].as_u64() {
                        work.percent = Some(percent);
                    }
                }
                Some("end") => progress.retain(|p| p.token != token),
                _ => {}
            }
        }
        self.state_changed();
    }

    /// Ask the server to shut down, and make sure it does.
    pub fn stop(&self) {
        if self.state.get() == State::Ready {
            self.write(&json!({ "jsonrpc": "2.0", "id": self.next_id(), "method": "shutdown" }));
            self.write(&json!({ "jsonrpc": "2.0", "method": "exit" }));
        }
        self.state.set(State::Stopped);
        // Nothing it still says counts (see `handle`), so nobody waits.
        // (Taken first: a callback may stop this server again.)
        let pending = self.pending.take();
        for (_, callback) in pending {
            callback(Err(format!("{} was stopped", self.server.name)));
        }
        let job = self.job.clone();
        // Give it a moment to exit by itself, then end it and its helpers.
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(500));
            job.stop();
        });
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // At exit the registry may already be gone; that is fine.
        let _ = CLIENTS.try_with(|c| c.borrow_mut().remove(&self.id));
        if self.state.get() != State::Stopped {
            self.stop();
        }
    }
}

/// Handle everything a server has sent, in order, on the main loop.
fn drain(id: u64, inbox: &Arc<Mutex<VecDeque<Event>>>) {
    let client = CLIENTS.with(|c| c.borrow().get(&id).and_then(Weak::upgrade));
    loop {
        let Some(event) = inbox.lock().unwrap().pop_front() else { break };
        if let Some(client) = &client {
            client.handle(event);
        }
    }
}
