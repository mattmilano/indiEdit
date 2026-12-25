//! A running debug adapter: a process spoken to in the Debug Adapter
//! Protocol over its standard input and output, framed as language servers
//! are (`Content-Length` headers, JSON).
//!
//! Writing happens on a thread of its own, reading on another; messages are
//! handled on the main loop in the order they arrived.

use crate::execution::{self, Job, Request, Target};
use crate::lsp::protocol::{encode_message, read_message};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Stdio};
use std::rc::{Rc, Weak};
use std::sync::{mpsc, Arc, Mutex};

enum Incoming {
    Message(Value),
    Exited,
}

type Reply = futures_channel::oneshot::Sender<Result<Value, String>>;
type EventHandler = Box<dyn Fn(&str, &Value)>;

pub struct Client {
    id: u64,
    job: Job,
    /// Taken away to close the adapter's input.
    writer: RefCell<Option<mpsc::Sender<Vec<u8>>>>,
    next_seq: Cell<i64>,
    pending: RefCell<HashMap<i64, Reply>>,
    on_event: RefCell<Option<EventHandler>>,
    on_exit: RefCell<Option<Box<dyn Fn()>>>,
    exited: Cell<bool>,
    /// The last lines the adapter wrote to its standard error.
    errors: Arc<Mutex<VecDeque<String>>>,
}

thread_local! {
    static CLIENTS: RefCell<HashMap<u64, Weak<Client>>> = RefCell::new(HashMap::new());
}

const KEPT_ERROR_LINES: usize = 20;

/// An adapter's input over a socket: closed when this is dropped, though
/// what the adapter says is still being read.
struct SocketInput(UnixStream);

impl Write for SocketInput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for SocketInput {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Write);
    }
}

/// Connect to an adapter once it says it is listening on `socket`. What it
/// prints goes on being read, so that it is never kept waiting; its last
/// lines are kept with its errors in `said`.
fn connect(socket: &Path, stdout: ChildStdout, said: &Arc<Mutex<VecDeque<String>>>) -> Option<UnixStream> {
    let mut lines = BufReader::new(stdout).lines().map_while(Result::ok);
    let keep = |line: String| {
        let mut said = said.lock().unwrap_or_else(|e| e.into_inner());
        if said.len() == KEPT_ERROR_LINES {
            said.pop_front();
        }
        said.push_back(line);
    };
    for line in lines.by_ref() {
        if line.contains("listening at") {
            let stream = UnixStream::connect(socket);
            std::thread::spawn(move || lines.for_each(drop));
            return stream.map_err(|e| keep(format!("{}: {}", socket.display(), e))).ok();
        }
        keep(line);
    }
    None
}

impl Client {
    /// Start the adapter `command` in `dir`, on `target` (ready, if it is a
    /// box). It is spoken to over its standard input and output, or, if it
    /// was told to listen there, over `socket`.
    pub fn start(target: &Target, command: &[String], dir: &Path, socket: Option<PathBuf>) -> io::Result<Rc<Client>> {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (mut child, job) = execution::start(target, &Request::new(command, dir), |command| {
            command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        })?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");

        let (writer, outgoing) = mpsc::channel::<Vec<u8>>();
        // What to write to: known at once, or once the socket is there.
        let (connected, connection) = mpsc::channel::<Box<dyn Write + Send>>();
        std::thread::Builder::new().name("dap-write".into()).spawn(move || {
            let Ok(mut to) = connection.recv() else { return };
            for bytes in outgoing {
                if to.write_all(&bytes).and_then(|_| to.flush()).is_err() {
                    break;
                }
            }
        })?;
        let errors = Arc::new(Mutex::new(VecDeque::new()));
        let kept = errors.clone();
        std::thread::Builder::new().name("dap-err".into()).spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                log::debug!("debug adapter: {}", line);
                let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                if kept.len() == KEPT_ERROR_LINES {
                    kept.pop_front();
                }
                kept.push_back(line);
            }
        })?;
        let inbox: Arc<Mutex<VecDeque<Incoming>>> = Arc::new(Mutex::new(VecDeque::new()));
        let deliver = move |inbox: &Arc<Mutex<VecDeque<Incoming>>>, item: Incoming| {
            let was_empty = {
                let mut queue = inbox.lock().unwrap_or_else(|e| e.into_inner());
                queue.push_back(item);
                queue.len() == 1
            };
            if was_empty {
                let inbox = inbox.clone();
                glib::MainContext::default().invoke(move || drain(id, &inbox));
            }
        };
        let ended = job.clone();
        let said = errors.clone();
        std::thread::Builder::new().name("dap-read".into()).spawn(move || {
            let mut reader: Box<dyn BufRead> = match &socket {
                None => {
                    let _ = connected.send(Box::new(stdin));
                    Box::new(BufReader::new(stdout))
                }
                Some(socket) => match connect(socket, stdout, &said) {
                    Some(stream) => {
                        if let Ok(writer) = stream.try_clone() {
                            let _ = connected.send(Box::new(SocketInput(writer)));
                        }
                        Box::new(BufReader::new(stream))
                    }
                    None => Box::new(io::empty()),
                },
            };
            drop(connected);
            while let Ok(Some(message)) = read_message(&mut reader) {
                deliver(&inbox, Incoming::Message(message));
            }
            // One spoken to over a socket may not end with the connection.
            if let Some(socket) = &socket {
                ended.stop();
                let _ = std::fs::remove_file(socket);
            }
            let _ = child.wait();
            ended.ended();
            deliver(&inbox, Incoming::Exited);
        })?;
        let client = Rc::new(Client {
            id,
            job,
            writer: RefCell::new(Some(writer)),
            next_seq: Cell::new(1),
            pending: RefCell::new(HashMap::new()),
            on_event: RefCell::new(None),
            on_exit: RefCell::new(None),
            exited: Cell::new(false),
            errors,
        });
        CLIENTS.with(|c| c.borrow_mut().insert(id, Rc::downgrade(&client)));
        Ok(client)
    }

    /// Be told of the adapter's events: their name, and their body.
    pub fn connect_event(&self, f: impl Fn(&str, &Value) + 'static) {
        self.on_event.replace(Some(Box::new(f)));
    }

    /// Be told when the adapter has stopped.
    pub fn connect_exit(&self, f: impl Fn() + 'static) {
        self.on_exit.replace(Some(Box::new(f)));
    }

    pub fn has_exited(&self) -> bool {
        self.exited.get()
    }

    /// The last thing the adapter said on its standard error.
    pub fn last_error(&self) -> Option<String> {
        self.errors.lock().ok().and_then(|e| e.iter().rev().find(|l| !l.trim().is_empty()).cloned())
    }

    fn send(&self, message: Value) {
        if let Some(writer) = self.writer.borrow().as_ref() {
            let _ = writer.send(encode_message(&message));
        }
    }

    /// Send the request `command`; the result is its body, or why it failed.
    pub fn request(&self, command: &str, arguments: Value) -> impl std::future::Future<Output = Result<Value, String>> {
        let seq = self.next_seq.get();
        self.next_seq.set(seq + 1);
        let (sender, receiver) = futures_channel::oneshot::channel();
        if self.exited.get() {
            let _ = sender.send(Err("the debugger has stopped".to_string()));
        } else {
            self.pending.borrow_mut().insert(seq, sender);
            let mut message = json!({ "seq": seq, "type": "request", "command": command });
            if !arguments.is_null() {
                message["arguments"] = arguments;
            }
            self.send(message);
        }
        async move { receiver.await.unwrap_or_else(|_| Err("the debugger has stopped".to_string())) }
    }

    fn handle(&self, message: Value) {
        match message.get("type").and_then(Value::as_str) {
            Some("response") => {
                let Some(seq) = message.get("request_seq").and_then(Value::as_i64) else { return };
                let Some(reply) = self.pending.borrow_mut().remove(&seq) else { return };
                let result = if message.get("success").and_then(Value::as_bool).unwrap_or(false) {
                    Ok(message.get("body").cloned().unwrap_or(Value::Null))
                } else {
                    let error = message.pointer("/body/error/format").and_then(Value::as_str);
                    Err(error
                        .or_else(|| message.get("message").and_then(Value::as_str))
                        .unwrap_or("the debugger refused")
                        .to_string())
                };
                let _ = reply.send(result);
            }
            Some("event") => {
                let event = message.get("event").and_then(Value::as_str).unwrap_or("");
                let body = message.get("body").cloned().unwrap_or(Value::Null);
                if let Some(handler) = self.on_event.borrow().as_ref() {
                    handler(event, &body);
                }
            }
            // The adapter asking something of us (running in a terminal,
            // say): not something indiEdit does.
            Some("request") => {
                let seq = message.get("seq").and_then(Value::as_i64).unwrap_or(0);
                let command = message.get("command").and_then(Value::as_str).unwrap_or("");
                let reply_seq = self.next_seq.get();
                self.next_seq.set(reply_seq + 1);
                self.send(json!({
                    "seq": reply_seq,
                    "type": "response",
                    "request_seq": seq,
                    "command": command,
                    "success": false,
                    "message": "indiEdit does not support this request",
                }));
            }
            _ => {}
        }
    }

    fn exited(&self) {
        self.exited.set(true);
        for (_, reply) in self.pending.borrow_mut().drain() {
            let _ = reply.send(Err("the debugger has stopped".to_string()));
        }
        if let Some(f) = self.on_exit.borrow().as_ref() {
            f();
        }
    }

    /// Stop the adapter and everything it started. Its input is closed too:
    /// GDB, with the program paused, ends for that but not for a signal.
    pub fn kill(&self) {
        self.writer.take();
        if !self.exited.get() {
            self.job.stop();
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.kill();
        CLIENTS.with(|c| {
            if let Ok(mut clients) = c.try_borrow_mut() {
                clients.remove(&self.id);
            }
        });
    }
}

fn drain(id: u64, inbox: &Arc<Mutex<VecDeque<Incoming>>>) {
    let Some(client) = CLIENTS.with(|c| c.borrow().get(&id).and_then(Weak::upgrade)) else { return };
    loop {
        let next = inbox.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
        match next {
            Some(Incoming::Message(message)) => client.handle(message),
            Some(Incoming::Exited) => client.exited(),
            None => break,
        }
    }
}
