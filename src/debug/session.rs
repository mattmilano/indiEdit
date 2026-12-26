//! A debugging session: starting the program under its debugger, with the
//! breakpoints set; following it as it runs and stops; and asking about the
//! stopped program (its call stack, variables, expressions).

use super::adapters::{Adapter, Kind, Launch};
use super::client::Client;
use crate::execution::{self, Names, Target};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Starting,
    Running,
    /// Paused in `thread`, for `reason` ("breakpoint", "step", "pause"...).
    Paused { thread: i64, reason: String, text: Option<String> },
    /// Finished, with the program's exit code if it gave one.
    Ended(Option<i64>),
}

/// A function call on the stack of the paused thread.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub id: i64,
    pub name: String,
    pub path: Option<PathBuf>,
    /// 1-based.
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub type_name: Option<String>,
    /// Non-zero when it has parts to show.
    pub children: i64,
}

/// What a session reports as it goes.
pub enum Report<'a> {
    /// Its status changed.
    Status(&'a Status),
    /// The program (or the debugger) printed something: its category
    /// ("stdout", "stderr", "console"...) and text.
    Output(&'a str, &'a str),
}

type Listener = Box<dyn Fn(&Rc<Session>, Report)>;

pub struct Session {
    client: Rc<Client>,
    target: Target,
    names: Names,
    pub adapter: Adapter,
    status: RefCell<Status>,
    frames: RefCell<Vec<Frame>>,
    supports_configuration_done: Cell<bool>,
    /// Whether the adapter has said it is ready for breakpoints.
    initialized: Cell<bool>,
    initialized_waiters: RefCell<Vec<futures_channel::oneshot::Sender<()>>>,
    listener: RefCell<Option<Listener>>,
}

/// Breakpoints, by file: 1-based lines.
pub type Breakpoints = BTreeMap<PathBuf, Vec<u32>>;

impl Session {
    /// Start debugging `launch` (in the project at `root`) with `adapter`, on
    /// `target` (ready, if it is a box), with `breakpoints` set; `listener`
    /// hears how it goes.
    pub async fn start(
        target: &Target,
        adapter: Adapter,
        launch: &Launch,
        root: &Path,
        breakpoints: &Breakpoints,
        listener: impl Fn(&Rc<Session>, Report) + 'static,
    ) -> Result<Rc<Session>, String> {
        let failed = |e: std::io::Error| format!("{} could not be started: {}", adapter.name(), e);
        let mut command = adapter.command.clone();
        // Delve speaks its protocol over a socket only.
        let socket = match adapter.kind {
            Kind::Delve => Some(execution::new_socket(target).map_err(failed)?),
            _ => None,
        };
        if let Some(socket) = &socket {
            command.push(format!("--listen=unix:{}", socket.display()));
        }
        let client = Client::start(target, &command, root, socket).map_err(failed)?;
        let there = execution::path_in(target, root).unwrap_or_else(|| root.to_path_buf());
        let session = Rc::new(Session {
            client: client.clone(),
            target: target.clone(),
            names: Names::new(target, root, &there),
            adapter: adapter.clone(),
            status: RefCell::new(Status::Starting),
            frames: RefCell::new(Vec::new()),
            supports_configuration_done: Cell::new(false),
            initialized: Cell::new(false),
            initialized_waiters: RefCell::new(Vec::new()),
            listener: RefCell::new(Some(Box::new(listener))),
        });
        let weak = Rc::downgrade(&session);
        client.connect_event(move |event, body| {
            if let Some(session) = weak.upgrade() {
                session.event(event, body);
            }
        });
        let weak = Rc::downgrade(&session);
        client.connect_exit(move || {
            if let Some(session) = weak.upgrade() {
                if !matches!(*session.status.borrow(), Status::Ended(_)) {
                    session.set_status(Status::Ended(None));
                }
            }
        });

        let capabilities = client
            .request(
                "initialize",
                json!({
                    "clientID": "indiedit",
                    "clientName": "indiEdit",
                    "adapterID": adapter.name().to_lowercase(),
                    "linesStartAt1": true,
                    "columnsStartAt1": true,
                    "pathFormat": "path",
                    "supportsVariableType": true,
                    "supportsRunInTerminalRequest": false,
                    "locale": "en",
                }),
            )
            .await
            .map_err(|e| session.failure(&e))?;
        session
            .supports_configuration_done
            .set(capabilities.get("supportsConfigurationDoneRequest").and_then(Value::as_bool).unwrap_or(false));

        // Some debuggers (GDB) are ready for breakpoints straight away and
        // start the program on `launch`; others (debugpy) only after it.
        let ready_first = session.wait_initialized(std::time::Duration::from_millis(300)).await;
        let arguments = adapter.launch_arguments(target, launch, root);
        if ready_first {
            session.configure(breakpoints).await;
            client.request("launch", arguments).await.map_err(|e| session.failure(&e))?;
        } else {
            let mut launched = std::pin::pin!(client.request("launch", arguments));
            // It may refuse instead, when a Go program doesn't compile, say.
            let mut answer = None;
            let ready = {
                let mut ready = std::pin::pin!(session.wait_initialized(std::time::Duration::from_secs(20)));
                std::future::poll_fn(|cx| {
                    use std::future::Future;
                    use std::task::Poll;
                    if answer.is_none() {
                        if let Poll::Ready(said) = launched.as_mut().poll(cx) {
                            answer = Some(said);
                        }
                    }
                    if matches!(answer, Some(Err(_))) { Poll::Ready(false) } else { ready.as_mut().poll(cx) }
                })
                .await
            };
            if let Some(Err(e)) = &answer {
                return Err(session.failure(e));
            }
            if !ready {
                session.stop().await;
                return Err(format!("{} did not get ready to debug", adapter.name()));
            }
            session.configure(breakpoints).await;
            let answer = match answer {
                Some(answer) => answer,
                None => launched.await,
            };
            answer.map_err(|e| session.failure(&e))?;
        }
        if *session.status.borrow() == Status::Starting {
            session.set_status(Status::Running);
        }
        Ok(session)
    }

    /// Explain `error`, with what the adapter said if it said anything.
    fn failure(&self, error: &str) -> String {
        self.client.kill();
        match self.client.last_error() {
            Some(said) if !error.contains(&said) => format!("{} ({})", error, said),
            _ => error.to_string(),
        }
    }

    async fn wait_initialized(&self, limit: std::time::Duration) -> bool {
        if self.initialized.get() {
            return true;
        }
        let (sender, receiver) = futures_channel::oneshot::channel();
        self.initialized_waiters.borrow_mut().push(sender);
        let timeout = glib::timeout_future(limit);
        let ready = std::pin::pin!(receiver);
        let timeout = std::pin::pin!(timeout);
        let (mut ready, mut timeout) = (ready, timeout);
        std::future::poll_fn(move |cx| {
            use std::future::Future;
            if ready.as_mut().poll(cx).is_ready() || timeout.as_mut().poll(cx).is_ready() {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        })
        .await;
        self.initialized.get()
    }

    /// Set the breakpoints, and say configuration is done.
    async fn configure(&self, breakpoints: &Breakpoints) {
        for (path, lines) in breakpoints {
            let _ = self.set_breakpoints(path, lines).await;
        }
        let _ = self.client.request("setExceptionBreakpoints", json!({ "filters": [] })).await;
        if self.supports_configuration_done.get() {
            let _ = self.client.request("configurationDone", Value::Null).await;
        }
    }

    /// Set `path`'s breakpoints to `lines`. Returns the lines the debugger
    /// placed them on (it may move them to where code is).
    pub async fn set_breakpoints(&self, path: &Path, lines: &[u32]) -> Result<Vec<u32>, String> {
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let path = execution::path_in(&self.target, path).unwrap_or_else(|| path.to_path_buf());
        let body = self
            .client
            .request(
                "setBreakpoints",
                json!({
                    "source": { "name": name, "path": path },
                    "breakpoints": lines.iter().map(|l| json!({ "line": l })).collect::<Vec<_>>(),
                    "lines": lines,
                }),
            )
            .await?;
        Ok(body["breakpoints"]
            .as_array()
            .map(|b| b.iter().filter_map(|b| b.get("line").and_then(Value::as_u64)).map(|l| l as u32).collect())
            .unwrap_or_default())
    }

    fn set_status(self: &Rc<Self>, status: Status) {
        self.status.replace(status);
        let status = self.status.borrow().clone();
        if let Some(listener) = self.listener.borrow().as_ref() {
            listener(self, Report::Status(&status));
        }
    }

    pub fn status(&self) -> Status {
        self.status.borrow().clone()
    }

    /// The calls on the paused thread's stack, innermost first.
    pub fn frames(&self) -> Vec<Frame> {
        self.frames.borrow().clone()
    }

    fn event(self: &Rc<Self>, event: &str, body: &Value) {
        match event {
            "initialized" => {
                self.initialized.set(true);
                for waiter in self.initialized_waiters.borrow_mut().drain(..) {
                    let _ = waiter.send(());
                }
            }
            "stopped" => {
                let thread = body.get("threadId").and_then(Value::as_i64).unwrap_or(1);
                let reason = body.get("reason").and_then(Value::as_str).unwrap_or("pause").to_string();
                let text = body.get("text").or_else(|| body.get("description")).and_then(Value::as_str).map(String::from);
                // The stack first, so whoever hears of the pause can show it.
                let session = self.clone();
                glib::MainContext::default().spawn_local(async move {
                    let frames = session.stack(thread).await.unwrap_or_default();
                    session.frames.replace(frames);
                    session.set_status(Status::Paused { thread, reason, text });
                });
            }
            "continued" => {
                self.frames.borrow_mut().clear();
                self.set_status(Status::Running);
            }
            "output" => {
                let category = body.get("category").and_then(Value::as_str).unwrap_or("console");
                let text = body.get("output").and_then(Value::as_str).unwrap_or("");
                // Telemetry is the debugger's own business.
                if category != "telemetry" {
                    if let Some(listener) = self.listener.borrow().as_ref() {
                        listener(self, Report::Output(category, text));
                    }
                }
            }
            "exited" => {
                let code = body.get("exitCode").and_then(Value::as_i64);
                self.frames.borrow_mut().clear();
                self.set_status(Status::Ended(code));
            }
            "terminated" => {
                if !matches!(*self.status.borrow(), Status::Ended(_)) {
                    self.frames.borrow_mut().clear();
                    self.set_status(Status::Ended(None));
                }
                // Finished with: let the debugger go.
                let session = self.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    glib::MainContext::default().spawn_local(async move { session.stop().await });
                });
            }
            _ => {}
        }
    }

    async fn stack(&self, thread: i64) -> Result<Vec<Frame>, String> {
        let body = self.client.request("stackTrace", json!({ "threadId": thread, "startFrame": 0, "levels": 200 })).await?;
        Ok(body["stackFrames"]
            .as_array()
            .map(|frames| {
                frames
                    .iter()
                    .map(|f| Frame {
                        id: f["id"].as_i64().unwrap_or(0),
                        name: f["name"].as_str().unwrap_or("?").to_string(),
                        // Only a file that is here can be shown.
                        path: f
                            .pointer("/source/path")
                            .and_then(Value::as_str)
                            .and_then(|path| execution::here(&self.target, Path::new(path)))
                            .map(|path| self.names.here(path)),
                        line: f["line"].as_u64().unwrap_or(0) as u32,
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn paused_thread(&self) -> Option<i64> {
        match *self.status.borrow() {
            Status::Paused { thread, .. } => Some(thread),
            _ => None,
        }
    }

    async fn resume(self: &Rc<Self>, command: &str) -> Result<(), String> {
        let Some(thread) = self.paused_thread() else { return Ok(()) };
        self.frames.borrow_mut().clear();
        self.set_status(Status::Running);
        self.client.request(command, json!({ "threadId": thread })).await.map(|_| ())
    }

    pub async fn continue_(self: &Rc<Self>) -> Result<(), String> {
        self.resume("continue").await
    }

    pub async fn step_over(self: &Rc<Self>) -> Result<(), String> {
        self.resume("next").await
    }

    pub async fn step_in(self: &Rc<Self>) -> Result<(), String> {
        self.resume("stepIn").await
    }

    pub async fn step_out(self: &Rc<Self>) -> Result<(), String> {
        self.resume("stepOut").await
    }

    pub async fn pause(self: &Rc<Self>) -> Result<(), String> {
        if *self.status.borrow() != Status::Running {
            return Ok(());
        }
        // Every thread, as far as the debugger is concerned.
        let threads = self.client.request("threads", Value::Null).await?;
        let thread = threads["threads"].as_array().and_then(|t| t.first()).and_then(|t| t["id"].as_i64()).unwrap_or(1);
        self.client.request("pause", json!({ "threadId": thread })).await.map(|_| ())
    }

    /// End the debugger, and the program with it, without waiting: the
    /// window is closing.
    pub fn abandon(&self) {
        self.client.kill();
    }

    /// End the session: the program, then the debugger.
    pub async fn stop(self: &Rc<Self>) {
        if !self.client.has_exited() {
            let ending = self.client.request("disconnect", json!({ "terminateDebuggee": true }));
            let timeout = glib::timeout_future(std::time::Duration::from_secs(2));
            let ending = std::pin::pin!(ending);
            let timeout = std::pin::pin!(timeout);
            let (mut ending, mut timeout) = (ending, timeout);
            std::future::poll_fn(move |cx| {
                use std::future::Future;
                if ending.as_mut().poll(cx).is_ready() || timeout.as_mut().poll(cx).is_ready() {
                    std::task::Poll::Ready(())
                } else {
                    std::task::Poll::Pending
                }
            })
            .await;
        }
        self.client.kill();
        if !matches!(*self.status.borrow(), Status::Ended(_)) {
            self.set_status(Status::Ended(None));
        }
    }

    /// The scopes of `frame` (arguments, locals...): their names, and the
    /// reference to ask for their variables with.
    pub async fn scopes(&self, frame: i64) -> Result<Vec<(String, i64)>, String> {
        let body = self.client.request("scopes", json!({ "frameId": frame })).await?;
        Ok(body["scopes"]
            .as_array()
            .map(|s| {
                s.iter()
                    .map(|s| (s["name"].as_str().unwrap_or("?").to_string(), s["variablesReference"].as_i64().unwrap_or(0)))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// The variables behind `reference` (a scope's, or a variable's parts).
    pub async fn variables(&self, reference: i64) -> Result<Vec<Variable>, String> {
        let body = self.client.request("variables", json!({ "variablesReference": reference })).await?;
        Ok(body["variables"]
            .as_array()
            .map(|v| {
                v.iter()
                    .map(|v| Variable {
                        name: v["name"].as_str().unwrap_or("?").to_string(),
                        value: v["value"].as_str().unwrap_or("").to_string(),
                        type_name: v["type"].as_str().filter(|t| !t.is_empty()).map(String::from),
                        children: v["variablesReference"].as_i64().unwrap_or(0),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Evaluate `expression` in `frame` (as the debugger's console would).
    pub async fn evaluate(&self, expression: &str, frame: Option<i64>) -> Result<String, String> {
        let mut arguments = json!({ "expression": expression, "context": "repl" });
        if let Some(frame) = frame {
            arguments["frameId"] = json!(frame);
        }
        let body = self.client.request("evaluate", arguments).await?;
        Ok(body["result"].as_str().unwrap_or("").to_string())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.client.kill();
    }
}
