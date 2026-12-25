//! App Boxes: Distrobox containers, run by Podman. Finding them, getting
//! one ready to run things in, and how programs are started and stopped
//! inside. The reasons for each step are at the top of [`super`].
//!
//! Everything here that asks Podman something waits for the answer, with a
//! time limit: call it on a thread of its own.

use super::programs::{search_path, search_path_from, which_in};
use super::Request;
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long Podman may take to answer a question.
const ANSWER_LIMIT: Duration = Duration::from_secs(20);
/// How long a box may take to start: the first time, Distrobox installs
/// what it needs in it.
const START_LIMIT: Duration = Duration::from_secs(15 * 60);

/// How long to wait for a box that is stopping, to start it again.
const STOPPING_LIMIT: Duration = Duration::from_secs(10);

/// A box there is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoxInfo {
    pub name: String,
    pub id: String,
    pub image: String,
    pub running: bool,
}

/// The outcome of looking for boxes. No boxes at all is an empty list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listing {
    Boxes(Vec<BoxInfo>),
    NoPodman,
    /// Podman's own error.
    Failed(String),
}

/// Why a box can't be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NoPodman,
    /// It has to be started, and Distrobox, which does that, isn't here.
    NoDistrobox,
    /// The box is gone.
    Missing,
    /// Another box now has its name.
    Recreated(BoxInfo),
    /// It isn't running, and this wasn't a moment to start it.
    Stopped,
    /// The box doesn't have this folder.
    NotShared(PathBuf),
    /// Podman's or Distrobox's own error.
    Failed(String),
    /// The user stopped waiting.
    Cancelled,
}

impl Problem {
    /// What to tell the user about the box `name`.
    pub fn explain(&self, name: &str) -> String {
        match self {
            Problem::NoPodman => format!("The box \u{201c}{name}\u{201d} needs Podman, which isn\u{2019}t installed on this computer."),
            Problem::NoDistrobox => {
                format!("The box \u{201c}{name}\u{201d} isn\u{2019}t running, and starting it needs Distrobox, which isn\u{2019}t installed on this computer.")
            }
            Problem::Missing => format!("There is no box named \u{201c}{name}\u{201d} any more."),
            Problem::Recreated(_) => {
                format!("The box \u{201c}{name}\u{201d} isn\u{2019}t the one you chose: it has been made again since, or another box has its name now.")
            }
            Problem::Stopped => format!("The box \u{201c}{name}\u{201d} isn\u{2019}t running."),
            Problem::NotShared(folder) => format!(
                "The box \u{201c}{name}\u{201d} can\u{2019}t see the folder {}. A project that uses a box has to be in your home folder.",
                folder.display()
            ),
            Problem::Failed(error) => format!("The box \u{201c}{name}\u{201d} could not be used: {error}"),
            Problem::Cancelled => format!("Stopped waiting for the box \u{201c}{name}\u{201d}."),
        }
    }
}

// ------------------------------------------------- Podman and Distrobox --

/// Where a program boxes need is, on this computer.
#[cfg(not(test))]
fn tool(name: &str) -> Option<PathBuf> {
    which_in(name, &search_path())
}

/// In tests, only the stand-ins (see `stand_in`), never the real ones,
/// unless a test asks for those.
#[cfg(test)]
fn tool(name: &str) -> Option<PathBuf> {
    if stand_in::REAL.load(Ordering::Relaxed) {
        return which_in(name, &search_path());
    }
    let folder = stand_in::FOLDER.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    which_in(name, &[folder])
}

/// Whether this computer can have boxes.
pub fn installed() -> bool {
    tool("podman").is_some() && tool("distrobox").is_some()
}

/// Podman, to run from a folder that always exists.
fn podman() -> Option<Command> {
    let mut command = Command::new(tool("podman")?);
    command.current_dir("/");
    Some(command)
}

enum Failure {
    TimedOut,
    Cancelled,
    Failed(io::Error),
}

/// Run `command` to its end and collect what it says, for at most `limit`
/// and until `cancel`: then it is ended, with its process group.
fn run(mut command: Command, limit: Duration, cancel: &AtomicBool) -> Result<Output, Failure> {
    use std::os::unix::process::CommandExt;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(Failure::Failed)?;
    let (done, finished) = std::sync::mpsc::channel();
    let collect = |pipe: Option<Box<dyn Read + Send>>| {
        let kept = Arc::new(Mutex::new(Vec::new()));
        let (into, done) = (kept.clone(), done.clone());
        std::thread::spawn(move || {
            let mut pipe = pipe.expect("piped output");
            let mut part = [0; 8192];
            while let Ok(n @ 1..) = pipe.read(&mut part) {
                into.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&part[..n]);
            }
            let _ = done.send(());
        });
        kept
    };
    let stdout = collect(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let stderr = collect(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let started = Instant::now();
    let mut nap = Duration::from_millis(2);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(Failure::Failed)? {
            break status;
        }
        let stop = if cancel.load(Ordering::Relaxed) {
            Some(Failure::Cancelled)
        } else if started.elapsed() > limit {
            Some(Failure::TimedOut)
        } else {
            None
        };
        if let Some(why) = stop {
            unsafe {
                libc::killpg(child.id() as i32, libc::SIGKILL);
            }
            let _ = child.wait();
            return Err(why);
        }
        std::thread::sleep(nap);
        nap = (nap * 2).min(Duration::from_millis(50));
    };
    // The rest of what it said. A process it left running in the background
    // may hold the pipes open, so this doesn't wait for long.
    for _ in 0..2 {
        let _ = finished.recv_timeout(Duration::from_millis(500));
    }
    let take = |kept: Arc<Mutex<Vec<u8>>>| std::mem::take(&mut *kept.lock().unwrap_or_else(|e| e.into_inner()));
    Ok(Output { status, stdout: take(stdout), stderr: take(stderr) })
}

/// The last thing a program said, for a message.
fn last_words(output: &Output) -> String {
    let said = String::from_utf8_lossy(&output.stderr);
    let said = crate::editor::build::strip_ansi(&said);
    let line = said.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it gave no reason");
    line.strip_prefix("Error: ").unwrap_or(line).to_string()
}

/// Ask Podman something.
fn ask(args: &[&str], cancel: &AtomicBool) -> Result<Output, Problem> {
    let mut command = podman().ok_or(Problem::NoPodman)?;
    command.args(args);
    run(command, ANSWER_LIMIT, cancel).map_err(|failure| match failure {
        Failure::Cancelled => Problem::Cancelled,
        Failure::TimedOut => Problem::Failed("Podman did not answer".into()),
        Failure::Failed(e) => Problem::Failed(format!("Podman could not be run: {e}")),
    })
}

/// The boxes there are.
pub fn list() -> Listing {
    let asked = ask(&["ps", "--all", "--no-trunc", "--filter", "label=manager=distrobox", "--format", "json"], &AtomicBool::new(false));
    match asked {
        Ok(output) if output.status.success() => match parse_listing(&output.stdout) {
            Some(boxes) => Listing::Boxes(boxes),
            None => Listing::Failed("Podman\u{2019}s answer could not be read".into()),
        },
        Ok(output) => Listing::Failed(last_words(&output)),
        Err(Problem::NoPodman) => Listing::NoPodman,
        Err(Problem::Failed(error)) => Listing::Failed(error),
        Err(_) => Listing::Failed("Podman did not answer".into()),
    }
}

fn parse_listing(json: &[u8]) -> Option<Vec<BoxInfo>> {
    let answer: Value = serde_json::from_slice(json).ok()?;
    let mut boxes: Vec<BoxInfo> = answer
        .as_array()?
        .iter()
        .filter_map(|b| {
            Some(BoxInfo {
                name: b["Names"].get(0)?.as_str()?.to_string(),
                id: b["Id"].as_str()?.to_string(),
                image: b["Image"].as_str().unwrap_or("").to_string(),
                running: b["State"].as_str() == Some("running"),
            })
        })
        .collect();
    boxes.sort_by(|a, b| a.name.cmp(&b.name));
    Some(boxes)
}

// ------------------------------------------------------ Getting one ready --

/// What is known of a box that is ready.
#[derive(Debug)]
struct Facts {
    name: String,
    /// The user things run as: this one, by number.
    user: String,
    /// `PATH` as the box's own login shell sets it.
    path: String,
    /// The user's home folder and shell in the box.
    home: PathBuf,
    shell: String,
    /// The folders of this computer the box has: where each one really is
    /// here, and where it is in the box.
    shared: Vec<(PathBuf, PathBuf)>,
    /// Where started programs write down their process group: a folder the
    /// box has too.
    records: PathBuf,
}

/// Boxes that were ready, by ID.
static READY: Mutex<BTreeMap<String, Arc<Facts>>> = Mutex::new(BTreeMap::new());

fn facts(id: &str) -> Option<Arc<Facts>> {
    READY.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
}

/// Prints what [`Facts`] needs, as the user, from a login shell. What the
/// user's own profile prints comes before it.
const ASK_FACTS: &str = r#"s=
while IFS=: read -r _ _ u _ _ _ l; do [ "$u" = "$1" ] && s=$l; done < /etc/passwd
printf '\nINDIEDIT-SHELL=%s\nINDIEDIT-HOME=%s\nINDIEDIT-PATH=%s\n' "$s" "$HOME" "$PATH""#;

/// Get the box `name`, `id`, ready to run things in `dir` (when given):
/// see that it is still the one the user chose, that it has the folder, and
/// that it runs, starting it if `may_start`; then run something in it, so
/// that nothing Distrobox says while setting up gets into a protocol.
pub fn prepare(name: &str, id: &str, dir: Option<&Path>, may_start: bool, cancel: &AtomicBool) -> Result<(), Problem> {
    let ready = get_ready(name, id, dir, may_start, cancel);
    if ready.is_err() {
        READY.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    }
    ready
}

fn get_ready(name: &str, id: &str, dir: Option<&Path>, may_start: bool, cancel: &AtomicBool) -> Result<(), Problem> {
    let asked = Instant::now();
    let inspected = loop {
        let inspected = ask(&["container", "inspect", id], cancel)?;
        // One that is just stopping can be started in a moment.
        let stopping = serde_json::from_slice(&inspected.stdout)
            .is_ok_and(|answer: Value| answer[0]["State"]["Status"].as_str() == Some("stopping"));
        if !stopping || !may_start || asked.elapsed() > STOPPING_LIMIT {
            break inspected;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    if !inspected.status.success() {
        return Err(match list() {
            Listing::Boxes(boxes) if boxes.iter().any(|b| b.id == id) => Problem::Failed(last_words(&inspected)),
            Listing::Boxes(boxes) => match boxes.into_iter().find(|b| b.name == name) {
                Some(other) => Problem::Recreated(other),
                None => Problem::Missing,
            },
            Listing::NoPodman => Problem::NoPodman,
            Listing::Failed(error) => Problem::Failed(error),
        });
    }
    let answer: Value = serde_json::from_slice(&inspected.stdout).unwrap_or_default();
    let details = &answer[0];
    let shared = shared_folders(details);
    if let Some(dir) = dir {
        if place_in(&shared, dir).is_none() {
            return Err(Problem::NotShared(dir.to_path_buf()));
        }
    }
    if details["State"]["Status"].as_str() != Some("running") {
        if !may_start {
            return Err(Problem::Stopped);
        }
        start_box(id, cancel)?;
    }

    let user = unsafe { libc::getuid() }.to_string();
    let answer = ask(&["exec", "--user", &user, id, "/bin/sh", "-l", "-c", ASK_FACTS, "indiedit", &user], cancel)?;
    let said = String::from_utf8_lossy(&answer.stdout).to_string();
    let fact = |name: &str| said.lines().rev().find_map(|l| l.strip_prefix("INDIEDIT-")?.strip_prefix(name)?.strip_prefix('=')).map(String::from);
    let (Some(path), Some(home), true) = (fact("PATH"), fact("HOME"), answer.status.success()) else {
        return Err(Problem::Failed(last_words(&answer)));
    };
    let shell = fact("SHELL").filter(|s| s.starts_with('/')).unwrap_or_else(|| "/bin/sh".into());
    let records = [glib::user_runtime_dir(), glib::user_cache_dir()]
        .into_iter()
        .map(|dir| dir.join("indiedit"))
        .find_map(|dir| make_private(&dir).ok().and_then(|()| place_in(&shared, &dir)).filter(|inside| *inside == dir))
        .ok_or_else(|| Problem::NotShared(glib::user_runtime_dir()))?;
    clear_old_records(&records);
    let facts = Facts { name: name.to_string(), user, path, home: PathBuf::from(home), shell, shared, records };
    READY.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), Arc::new(facts));
    Ok(())
}

/// Start a box and wait until it is set up. Distrobox is asked, not Podman,
/// as it knows when that is; only by ID and with fixed words, as it passes
/// its arguments through a shell. The box is known to exist, and
/// `DBX_NON_INTERACTIVE` is taken out, so that it can never make one.
fn start_box(id: &str, cancel: &AtomicBool) -> Result<(), Problem> {
    let mut command = Command::new(tool("distrobox").ok_or(Problem::NoDistrobox)?);
    command
        .args(["enter", "--no-tty", "--name", id, "--", "true"])
        .env("DBX_CONTAINER_MANAGER", "podman")
        .env_remove("DBX_NON_INTERACTIVE")
        .current_dir("/");
    match run(command, START_LIMIT, cancel) {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(Problem::Failed(last_words(&output))),
        Err(Failure::Cancelled) => Err(Problem::Cancelled),
        Err(Failure::TimedOut) => Err(Problem::Failed("it took too long to start".into())),
        Err(Failure::Failed(e)) => Err(Problem::Failed(format!("Distrobox could not be run: {e}"))),
    }
}

/// A folder of indiEdit's own for the session, that only the user can look
/// into.
pub fn own_folder() -> io::Result<PathBuf> {
    let dir = glib::user_runtime_dir().join("indiedit");
    make_private(&dir)?;
    Ok(dir)
}

/// The folder for that the ready box `id` shares.
pub fn shared_folder(id: &str) -> Option<PathBuf> {
    Some(facts(id)?.records.clone())
}

/// Remove what an indiEdit that crashed left in `folder` days ago: files
/// named after a process that is gone.
fn clear_old_records(folder: &Path) {
    let day = Duration::from_secs(24 * 60 * 60);
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = file.file_name().to_string_lossy().to_string();
        let Some(process) = name.split_once('-').and_then(|(process, _)| process.parse::<u32>().ok()) else { continue };
        let old = file.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age > day));
        if old && !Path::new("/proc").join(process.to_string()).exists() {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// A folder only the user can look into.
fn make_private(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// The folders of this computer a box has, by where they really are here,
/// from what Podman says of it. Its view of the whole computer, under
/// `/run/host`, is left out: tools there would see other paths.
fn shared_folders(details: &Value) -> Vec<(PathBuf, PathBuf)> {
    let mounts = details["Mounts"].as_array().cloned().unwrap_or_default();
    mounts
        .iter()
        .filter(|m| m["Type"].as_str() == Some("bind"))
        .filter_map(|m| {
            let inside = PathBuf::from(m["Destination"].as_str()?);
            let real = std::fs::canonicalize(m["Source"].as_str()?).ok()?;
            // The same folder at the same path (however `/home` is linked).
            (std::fs::canonicalize(&inside).ok()? == real).then_some((real, inside))
        })
        .collect()
}

/// What `path` is called in a box that has the folders `shared`: the same,
/// unless only its real path is there (`/var/home/me` for `/home/me`).
fn place_in(shared: &[(PathBuf, PathBuf)], path: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(path).ok()?;
    let having: Vec<&(PathBuf, PathBuf)> = shared.iter().filter(|(outside, _)| real.starts_with(outside)).collect();
    if having.iter().any(|(_, inside)| path.starts_with(inside)) {
        return Some(path.to_path_buf());
    }
    if having.iter().any(|(_, inside)| real.starts_with(inside)) {
        return Some(real);
    }
    let (outside, inside) = having.first()?;
    Some(inside.join(real.strip_prefix(outside).ok()?))
}

// ------------------------------------------------------- Running in a box --

/// The line that starts a program in a box: it goes to the folder, writes
/// down the process group it is in, and becomes the program. Its arguments
/// are where to write, the folder, and the program with its own; nothing is
/// pasted into the text.
///
/// Writing down fails if the file is there already: Stop was used before
/// the program started, and it isn't started then.
const START: &str = r#"r=$1 d=$2; shift 2
note() { (umask 077; set -C; echo "$1" > "$r") 2>/dev/null; }
cd -- "$d" 2>/dev/null || { note folder; exit 1; }
read -r _ _ _ _ g _ < "/proc/$$/stat"
note "$g" || exit 143
exec "$@""#;

/// Gives [`START`] a process group of its own, which it hasn't when Podman
/// starts it without a terminal.
const OWN_GROUP: &str = r#"s=$1; shift
read -r _ _ _ _ g _ < "/proc/$$/stat"
if [ "$g" != "$$" ] && command -v setsid >/dev/null 2>&1; then exec setsid /bin/sh -c "$s" "$0" "$@"; fi
exec /bin/sh -c "$s" "$0" "$@""#;

/// Signals a group from inside the box, as the user.
const SIGNAL: &str = r#"kill "-$1" "-$2""#;

/// Tells a terminal's shell, and what it has in front, that the terminal
/// has gone, as the kernel does when one closes on this computer.
const HANG_UP: &str = r#"read -r l < "/proc/$1/stat" || exit 0
set -- "$1" ${l##*) }
kill -HUP "-$1"; kill -CONT "-$1"
[ "$7" -gt 1 ] && [ "$7" != "$1" ] && kill -HUP "-$7"
exit 0"#;

/// What stopping a program in a box needs.
#[derive(Debug)]
pub struct Inside {
    id: String,
    user: String,
    /// Where the start line writes down its process group.
    record: PathBuf,
    stopped: AtomicBool,
    ended: Arc<AtomicBool>,
}

/// How a program in a box came to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// It ran (its exit code is its own), or was stopped.
    Ran,
    /// The box doesn't have the folder it was to run in.
    NoFolder,
    /// Podman could not start it: the box is gone, or has stopped.
    NotStarted,
}

/// The command that runs `request` in the ready box `id`, on a terminal or
/// on pipes, and what stopping it will need.
pub fn command(id: &str, request: &Request, on_terminal: bool) -> io::Result<(Command, Inside)> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let facts = facts(id).ok_or_else(|| io::Error::other("the box isn\u{2019}t ready"))?;
    let mut command = podman().ok_or_else(|| io::Error::other("Podman isn\u{2019}t installed"))?;
    let dir = place_in(&facts.shared, request.dir).unwrap_or_else(|| request.dir.to_path_buf());
    let record = facts.records.join(format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));

    command.args(["exec", "--interactive", "--user", &facts.user]);
    if on_terminal {
        command.args(["--tty", "--detach-keys", ""]);
    }
    // Named, not given: Podman takes the values from its own environment.
    let mut names = passed_on(std::env::vars_os().map(|(name, _)| name));
    if on_terminal {
        names.extend(["TERM", "COLORTERM", "VTE_VERSION"].map(OsString::from));
    }
    names.extend(request.env.iter().map(|(name, _)| name.clone()));
    names.sort();
    names.dedup();
    for name in names {
        command.arg("--env").arg(name);
    }
    command.envs(request.env.iter().map(|(name, value)| (name, value)));
    // As Distrobox says it: its tools for use in a box ask for this.
    command.arg("--env").arg(format!("CONTAINER_ID={}", facts.name));
    command.arg("--env").arg(format!("PATH={}", facts.path)).arg(id);
    if on_terminal {
        command.args(["/bin/sh", "-c", START, "indiedit"]);
    } else {
        command.args(["/bin/sh", "-c", OWN_GROUP, "indiedit", START]);
    }
    command.arg(&record).arg(dir).args(&request.argv);
    let inside =
        Inside { id: id.to_string(), user: facts.user.clone(), record, stopped: AtomicBool::new(false), ended: Arc::default() };
    Ok((command, inside))
}

/// The variables of indiEdit's environment that programs in a box are given
/// too: all but those that describe this computer rather than the user or
/// the session, which the box has its own values for.
fn passed_on(names: impl Iterator<Item = OsString>) -> Vec<OsString> {
    const OWN: &[&str] = &[
        "PATH", "HOME", "SHELL", "HOST", "HOSTNAME", "PWD", "OLDPWD", "SHLVL", "_", "TERMINFO", "TERMINFO_DIRS",
        "XDG_DATA_DIRS", "XDG_CONFIG_DIRS", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME",
        "APPDIR", "APPIMAGE", "ARGV0", "OWD", "PYTHONHOME", "GSETTINGS_SCHEMA_DIR", "container", "CONTAINER_ID",
    ];
    const OWN_STARTS: &[&str] = &["LD_", "GIO_", "GTK_", "GDK_PIXBUF_", "DBX_", "DISTROBOX_", "FLATPAK_", "SNAP"];
    names
        .filter(|name| {
            name.to_str().is_some_and(|n| {
                !n.is_empty()
                    && !n.starts_with(|c: char| c.is_ascii_digit())
                    && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && !OWN.contains(&n)
                    && !OWN_STARTS.iter().any(|start| n.starts_with(start))
            })
        })
        .collect()
}

/// What a signal is called, for the `kill` in a box.
fn signal_name(signal: i32) -> &'static str {
    match signal {
        libc::SIGKILL => "KILL",
        _ => "TERM",
    }
}

impl Inside {
    /// Send `signal` to the program and all it started, from inside the box
    /// (see the top of [`super`]). `client` is Podman's own process group,
    /// ended if the box can't be reached.
    pub fn signal(&self, signal: i32, client: i32) {
        self.stopped.store(true, Ordering::Relaxed);
        self.reach(&[SIGNAL, "indiedit", signal_name(signal)], client);
    }

    /// Tell the shell in a terminal that its terminal has closed.
    pub fn hang_up(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.reach(&[HANG_UP, "indiedit"], 0);
    }

    fn reach(&self, script: &[&str], client: i32) {
        if self.ended.load(Ordering::Relaxed) || self.refuse_start() {
            return;
        }
        let Some(group) = self.group() else { return };
        let Some(mut command) = podman() else { return };
        command.args(["exec", "--user", &self.user, &self.id, "/bin/sh", "-c"]).args(script).arg(group.to_string());
        // Started here, not on the thread: when indiEdit is closing, the
        // thread has no time left to.
        match quietly(&mut command) {
            Ok(mut child) => {
                let ended = self.ended.clone();
                std::thread::spawn(move || {
                    let started = Instant::now();
                    let reached = loop {
                        match child.try_wait() {
                            Ok(Some(status)) => break status.success(),
                            Ok(None) if started.elapsed() < ANSWER_LIMIT => std::thread::sleep(Duration::from_millis(20)),
                            _ => break false,
                        }
                    };
                    if !reached && !ended.load(Ordering::Relaxed) {
                        log::warn!("A program in a box could not be told to stop");
                        end_client(client);
                    }
                });
            }
            Err(e) => {
                log::warn!("Podman could not be run: {e}");
                end_client(client);
            }
        }
    }

    /// Keep a program that hasn't started yet from starting, by writing in
    /// its record's place. False if it has started.
    fn refuse_start(&self) -> bool {
        use std::os::unix::fs::OpenOptionsExt;
        let record = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&self.record);
        record.map(|mut file| file.write_all(b"stopped\n")).is_ok()
    }

    /// The process group the program wrote down.
    fn group(&self) -> Option<i32> {
        // It may be writing it just now.
        for _ in 0..20 {
            match std::fs::read_to_string(&self.record).ok()?.trim() {
                "" => std::thread::sleep(Duration::from_millis(5)),
                text => return text.parse().ok().filter(|group| *group > 1),
            }
        }
        None
    }

    /// The program has ended: say how, and tidy up. After this it can't be
    /// signalled, as its process group may be another's.
    pub fn ended(&self) -> Ending {
        self.ended.store(true, Ordering::Relaxed);
        let record = std::fs::read_to_string(&self.record).ok();
        let _ = std::fs::remove_file(&self.record);
        match record.as_deref().map(str::trim) {
            _ if self.stopped() => Ending::Ran,
            Some("folder") => Ending::NoFolder,
            Some(_) => Ending::Ran,
            None => Ending::NotStarted,
        }
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }
}

impl Drop for Inside {
    /// Nobody waited for the program (its terminal closed): tidy up, unless
    /// it hasn't started, when the record is what keeps it from starting.
    fn drop(&mut self) {
        if !self.ended.load(Ordering::Relaxed) && std::fs::read_to_string(&self.record).is_ok_and(|r| r.trim().parse::<i32>().is_ok()) {
            let _ = std::fs::remove_file(&self.record);
        }
    }
}

/// Start a program whose input and output nobody uses, in a process group
/// of its own.
fn quietly(command: &mut Command) -> io::Result<Child> {
    use std::os::unix::process::CommandExt;
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn()
}

fn end_client(group: i32) {
    if group > 1 {
        unsafe {
            libc::killpg(group, libc::SIGTERM);
        }
    }
}

/// The user's own shell in the ready box `id`.
pub fn shell(id: &str) -> String {
    facts(id).map(|f| f.shell.clone()).unwrap_or_else(|| "/bin/sh".into())
}

/// Run a short command in the ready box `id` and return what it said.
pub fn probe(id: &str, argv: &[&str]) -> Option<Output> {
    let facts = facts(id)?;
    let path = format!("PATH={}", facts.path);
    let mut args = vec!["exec", "--user", &facts.user, "--env", &path, id];
    args.extend(argv);
    ask(&args, &AtomicBool::new(false)).ok()
}

/// Prints the first of the programs named that is in one of the folders of
/// `$1` (a search path), with its place in the list.
const FIND: &str = r#"dirs=$1; shift; n=0; set -f
for p do
  case $p in
    */*) [ -f "$p" ] && [ -x "$p" ] && printf 'INDIEDIT-FOUND=%s %s\n' "$n" "$p" && exit 0 ;;
    *) IFS=:; for d in $dirs; do [ -f "$d/$p" ] && [ -x "$d/$p" ] && printf 'INDIEDIT-FOUND=%s %s\n' "$n" "$d/$p" && exit 0; done; unset IFS ;;
  esac
  n=$((n + 1))
done
exit 1"#;

/// The first of `programs` installed in the ready box `id`: which one, and
/// its full path there. They are looked for in the box's own `PATH` and the
/// folders [`super::programs::search_path`] adds, never this computer's.
/// An error means the box could not be asked.
pub fn first_installed(id: &str, programs: &[&str]) -> Result<Option<(usize, String)>, Problem> {
    let facts = facts(id).ok_or(Problem::Stopped)?;
    let dirs = search_path_from(Some(OsStr::new(&facts.path)), Some(&facts.home));
    let dirs = dirs.iter().map(|d| d.to_string_lossy()).collect::<Vec<_>>().join(":");
    let mut argv = vec!["/bin/sh", "-c", FIND, "indiedit", &dirs];
    argv.extend(programs);
    let answer = probe(id, &argv).ok_or_else(|| Problem::Failed("Podman did not answer".into()))?;
    let said = String::from_utf8_lossy(&answer.stdout).to_string();
    let found = said.lines().find_map(|l| l.strip_prefix("INDIEDIT-FOUND=")).and_then(|l| l.split_once(' '));
    match (found.and_then(|(n, path)| Some((n.parse().ok()?, path.to_string()))), answer.status.code()) {
        (Some(found), _) => Ok(Some(found)),
        (None, Some(1)) => Ok(None),
        _ => Err(Problem::Failed(last_words(&answer))),
    }
}

/// Whether the box `id` was ready when it was last asked.
pub fn is_ready(id: &str) -> bool {
    facts(id).is_some()
}

/// What `path` is called in the ready box `id`, if the box has it.
pub fn path_in(id: &str, path: &Path) -> Option<PathBuf> {
    place_in(&facts(id)?.shared, path)
}

/// Whether `path`, as a program in the box `id` names it, is a file of this
/// computer too, rather than one only the box has (its own `/usr`, say).
pub fn is_here(id: &str, path: &Path) -> bool {
    facts(id).is_some_and(|facts| facts.shared.iter().any(|(_, inside)| path.starts_with(inside)))
}

/// Stand-ins for Podman and Distrobox, for tests: they keep boxes as files,
/// note what they are asked, and run things on this computer, but as Podman
/// does it: with only the variables they are given, and out of reach of a
/// signal to Podman itself.
#[cfg(test)]
pub(crate) mod stand_in {
    use super::*;
    use crate::ui::test_support::TempTree;
    use std::sync::MutexGuard;

    /// The folder the stand-ins are in, while a test uses them.
    pub(super) static FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);
    static IN_USE: Mutex<()> = Mutex::new(());
    pub(super) static REAL: AtomicBool = AtomicBool::new(false);

    /// A real box to test with, when `INDIEDIT_TEST_BOX` names one of the
    /// user's: it needs `tcc`, `clangd`, `gdb` and `python3` installed.
    pub(crate) struct RealBox {
        pub(crate) name: String,
        pub(crate) id: String,
        _alone: MutexGuard<'static, ()>,
    }

    impl RealBox {
        pub(crate) fn new() -> Option<RealBox> {
            let name = std::env::var("INDIEDIT_TEST_BOX").ok()?;
            let alone = IN_USE.lock().unwrap_or_else(|e| e.into_inner());
            REAL.store(true, Ordering::Relaxed);
            let Listing::Boxes(boxes) = list() else { panic!("no list of boxes") };
            let id = boxes.iter().find(|b| b.name == name).expect("INDIEDIT_TEST_BOX names a box").id.clone();
            Some(RealBox { name, id, _alone: alone })
        }
    }

    impl Drop for RealBox {
        fn drop(&mut self) {
            REAL.store(false, Ordering::Relaxed);
        }
    }

    const PODMAN: &str = r#"#!/usr/bin/env -S python3 -I
import json, os, signal, sys
here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[1:]
def boxes():
    for name in sorted(os.listdir(here + "/boxes")):
        with open(here + "/boxes/" + name) as f:
            yield json.load(f)
def note(what):
    with open(here + "/log", "a") as f:
        f.write(json.dumps(what) + "\n")
if os.path.exists(here + "/broken"):
    sys.exit("Error: cannot connect to storage")
if args[0] == "ps":
    print(json.dumps([{"Id": b["id"], "Names": [b["name"]], "Image": "fedora:43", "State": b["state"]} for b in boxes()]))
elif args[:2] == ["container", "inspect"]:
    found = [b for b in boxes() if b["id"] == args[2]]
    shares = [{"Type": "bind", "Source": p, "Destination": p} for b in found for p in b["shares"]]
    shares.append({"Type": "bind", "Source": "/", "Destination": "/run/host"})
    print(json.dumps([{"Id": b["id"], "State": {"Status": b["state"]}, "Mounts": shares} for b in found]))
    if not found:
        print("Error: no such container " + args[2], file=sys.stderr)
        sys.exit(125)
elif args[0] == "exec":
    env, i = {"HOME": os.environ["HOME"], "container": "podman"}, 1
    said = list(args)
    while args[i].startswith("-"):
        if args[i] == "--env":
            name, given, value = args[i + 1].partition("=")
            if given:
                env[name] = value
            elif name in os.environ:
                env[name] = os.environ[name]
        i += 1 if args[i] in ("--interactive", "--tty") else 2
    found = [b for b in boxes() if b["id"] == args[i]]
    note(said)
    if not found:
        print("Error: no container with name or ID " + args[i], file=sys.stderr)
        sys.exit(125)
    box, argv = found[0], args[i + 1:]
    if box["state"] != "running":
        print("Error: can only create exec sessions on running containers", file=sys.stderr)
        sys.exit(255)
    env["IN_BOX"] = box["name"]
    env.setdefault("PATH", "/usr/local/bin:/usr/bin:/bin")
    if "-l" in argv[:3]:
        print("hello from the profile")
        env["PATH"] = here + "/" + box["name"] + "/bin:" + env["PATH"]
    if "--tty" in args:
        os.execvpe(argv[0], argv, env)
    pid = os.fork()
    if pid == 0:
        os.setsid()
        if os.fork() == 0:
            # Not its group's leader, as in a real box.
            pid = os.fork()
            if pid == 0:
                os.execvpe(argv[0], argv, env)
            status = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
            os._exit(128 - status if status < 0 else status)
        for fd in (0, 1, 2):
            os.close(fd)
        os._exit(os.waitstatus_to_exitcode(os.wait()[1]))
    signal.signal(signal.SIGTERM, lambda *_: os._exit(0))
    for fd in (0, 1, 2):
        os.close(fd)
    os._exit(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))
else:
    sys.exit("unknown: " + " ".join(args))
"#;

    const DISTROBOX: &str = r#"#!/usr/bin/env -S python3 -I
import json, os, sys, time
here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[1:]
with open(here + "/log", "a") as f:
    f.write(json.dumps(["distrobox"] + args + ["non-interactive" if "DBX_NON_INTERACTIVE" in os.environ else "-"]) + "\n")
print("Starting container...", file=sys.stderr)
file = here + "/boxes/" + args[args.index("--name") + 1]
with open(file) as f:
    box = json.load(f)
time.sleep(box["slow"])
if box["state"] == "broken":
    sys.exit("\x1b[31mError: it would not start")
if box["state"] == "stopping":
    sys.exit("Error: must be in Created or Stopped state to be started")
box["state"] = "running"
with open(file, "w") as f:
    json.dump(box, f)
"#;

    /// The stand-ins, for as long as this is kept. One test at a time.
    pub(crate) struct StandIn {
        tree: TempTree,
        _alone: MutexGuard<'static, ()>,
    }

    impl StandIn {
        /// None where Python isn't installed.
        pub(crate) fn new() -> Option<StandIn> {
            use std::os::unix::fs::PermissionsExt;
            if !Command::new("python3").arg("--version").output().is_ok_and(|o| o.status.success()) {
                eprintln!("skipped: needs python3");
                return None;
            }
            let alone = IN_USE.lock().unwrap_or_else(|e| e.into_inner());
            let tree = TempTree::new(&["log"]);
            std::fs::create_dir(tree.path().join("boxes")).unwrap();
            for (name, text) in [("podman", PODMAN), ("distrobox", DISTROBOX)] {
                tree.write(name, text);
                std::fs::set_permissions(tree.path().join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            *FOLDER.lock().unwrap_or_else(|e| e.into_inner()) = Some(tree.path().to_path_buf());
            Some(StandIn { tree, _alone: alone })
        }

        pub(crate) fn path(&self) -> &Path {
            self.tree.path()
        }

        /// Make the box `name`, `id`: "running", "exited", or "broken" (it
        /// won't start). It has the folder for temporary files, and the
        /// folder records are kept in.
        pub(crate) fn add(&self, name: &str, id: &str, state: &str) {
            self.add_slow(name, id, state, 0.0);
        }

        /// One that takes `seconds` to start.
        pub(crate) fn add_slow(&self, name: &str, id: &str, state: &str, seconds: f64) {
            self.keep(name, id, state, seconds, &[std::env::temp_dir()]);
        }

        /// A running one that has only the folders `shares` (and that
        /// records are kept in).
        pub(crate) fn add_with(&self, name: &str, id: &str, shares: &[PathBuf]) {
            self.keep(name, id, "running", 0.0, shares);
        }

        fn keep(&self, name: &str, id: &str, state: &str, seconds: f64, shares: &[PathBuf]) {
            let mut folders = vec![glib::user_runtime_dir(), glib::user_cache_dir()];
            folders.extend_from_slice(shares);
            for folder in &folders {
                let _ = std::fs::create_dir_all(folder);
            }
            let kept = serde_json::json!({ "name": name, "id": id, "state": state, "slow": seconds, "shares": folders });
            // At once: it may be being read.
            self.tree.write(&format!("new-{id}"), &kept.to_string());
            std::fs::rename(self.path().join(format!("new-{id}")), self.path().join("boxes").join(id)).unwrap();
        }

        pub(crate) fn remove(&self, id: &str) {
            std::fs::remove_file(self.path().join("boxes").join(id)).unwrap();
        }

        /// Install a program (a script) in the box `name` only.
        pub(crate) fn install(&self, name: &str, program: &str, script: &str) {
            use std::os::unix::fs::PermissionsExt;
            let file = format!("{name}/bin/{program}");
            self.tree.write(&file, script);
            std::fs::set_permissions(self.path().join(file), std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        /// What Podman and Distrobox were asked to do, but for questions.
        pub(crate) fn log(&self) -> Vec<Vec<String>> {
            let text = std::fs::read_to_string(self.path().join("log")).unwrap();
            text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
        }
    }

    impl Drop for StandIn {
        fn drop(&mut self) {
            *FOLDER.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stand_in::StandIn;
    use super::*;
    use crate::execution::{self, Target};
    use crate::ui::test_support::TempTree;

    fn dev() -> Target {
        Target::Box { name: "dev".into(), id: "1a".into() }
    }

    fn get_ready(id: &str, dir: Option<&Path>, may_start: bool) -> Result<(), Problem> {
        prepare("dev", id, dir, may_start, &AtomicBool::new(false))
    }

    /// Run `argv` in the box `dev`: what it prints, its exit code, and how
    /// it ended.
    fn run_there(request: &Request) -> (String, String, Option<i32>, Ending) {
        let (child, job) = execution::start(&dev(), request, |c| {
            c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        })
        .unwrap();
        let said = child.wait_with_output().unwrap();
        let ending = job.ended();
        (String::from_utf8_lossy(&said.stdout).into(), String::from_utf8_lossy(&said.stderr).into(), said.status.code(), ending)
    }

    fn records() -> usize {
        let mine = format!("{}-", std::process::id());
        let dir = glib::user_runtime_dir().join("indiedit");
        std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&mine)).count()
    }

    #[test]
    fn finding_boxes() {
        let Some(boxes) = StandIn::new() else { return };
        assert_eq!(list(), Listing::Boxes(vec![]));
        assert!(installed());
        boxes.add("web", "2b", "exited");
        boxes.add("dev", "1a", "running");
        let found = |name: &str, id: &str, running| BoxInfo { name: name.into(), id: id.into(), image: "fedora:43".into(), running };
        assert_eq!(list(), Listing::Boxes(vec![found("dev", "1a", true), found("web", "2b", false)]));
        std::fs::write(boxes.path().join("broken"), "").unwrap();
        assert_eq!(list(), Listing::Failed("cannot connect to storage".into()));
        assert_eq!(get_ready("1a", None, true), Err(Problem::Failed("cannot connect to storage".into())));
        std::fs::remove_file(boxes.path().join("podman")).unwrap();
        assert_eq!(list(), Listing::NoPodman);
        assert!(!installed());
        assert_eq!(get_ready("1a", None, true), Err(Problem::NoPodman));
    }

    /// Each way a box can't be used is told apart, a box is started only
    /// when it may be, and nothing runs anywhere else instead.
    #[test]
    fn getting_ready() {
        let Some(boxes) = StandIn::new() else { return };
        let tree = TempTree::new(&[]);
        boxes.add("dev", "1a", "running");
        assert_eq!(get_ready("1a", Some(tree.path()), false), Ok(()));
        assert_eq!(get_ready("1a", Some(Path::new("/usr")), false), Err(Problem::NotShared("/usr".into())));
        // Not ready after a problem, though it was before.
        let request = Request::new(["touch", "ran"], tree.path());
        assert!(execution::start(&dev(), &request, |_| {}).is_err());

        // Stopped: started only if it may be, and only by Distrobox, by ID,
        // and never so that Distrobox would make one.
        boxes.add("dev", "1a", "exited");
        assert_eq!(get_ready("1a", None, false), Err(Problem::Stopped));
        assert!(!boxes.log().iter().any(|asked| asked[0] == "distrobox"), "started unasked");
        assert_eq!(get_ready("1a", None, true), Ok(()));
        let started: Vec<_> = boxes.log().into_iter().filter(|asked| asked[0] == "distrobox").collect();
        assert_eq!(started, [["distrobox", "enter", "--no-tty", "--name", "1a", "--", "true", "-"]]);

        // One that is stopping is waited for, if it may be started.
        boxes.add("dev", "1a", "stopping");
        assert_eq!(get_ready("1a", None, false), Err(Problem::Stopped));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(400));
                boxes.add("dev", "1a", "exited");
            });
            assert_eq!(get_ready("1a", None, true), Ok(()));
        });

        boxes.add("dev", "1a", "broken");
        assert_eq!(get_ready("1a", None, true), Err(Problem::Failed("it would not start".into())));
        boxes.add_slow("dev", "1a", "exited", 20.0);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            stop.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        assert_eq!(prepare("dev", "1a", None, true, &cancel), Err(Problem::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(5));

        boxes.remove("1a");
        assert_eq!(get_ready("1a", None, true), Err(Problem::Missing));
        boxes.add("dev", "3c", "running");
        let new = BoxInfo { name: "dev".into(), id: "3c".into(), image: "fedora:43".into(), running: true };
        assert_eq!(get_ready("1a", None, true), Err(Problem::Recreated(new)), "another box took its name");

        boxes.add("dev", "1a", "exited");
        std::fs::remove_file(boxes.path().join("distrobox")).unwrap();
        assert_eq!(get_ready("1a", None, true), Err(Problem::NoDistrobox));
        assert!(!tree.path().join("ran").exists());
    }

    /// Names and arguments arrive as they are, whatever is in them, and the
    /// program gets the box's `PATH`, what indiEdit adds, and the session's
    /// variables, but not this computer's own.
    #[test]
    fn running() {
        let Some(boxes) = StandIn::new() else { return };
        boxes.add("dev", "1a", "running");
        assert_eq!(get_ready("1a", None, false), Ok(()));
        let tree = TempTree::new(&[]);
        for name in ["plain", "a b 'c' \"d\"", "$(touch PWNED) `x`;y", "-n", "é 漢字", "*"] {
            let dir = tree.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let awkward = ["a b", "", "-n", "--", "$HOME;`touch PWNED`$(touch PWNED)", "it's \"é\"", "*", "a\nb", "\\"];
            let mut request = Request::new(["sh", "-c", "pwd; printf '[%s]' \"$@\"; echo oops >&2; exit 3", "sh"], &dir);
            request.argv.extend(awkward.iter().map(OsString::from));
            let expected = format!("{}\n{}", dir.display(), awkward.map(|a| format!("[{a}]")).concat());
            assert_eq!(run_there(&request), (expected, "oops\n".into(), Some(3), Ending::Ran));
            assert!(!dir.join("PWNED").exists() && !tree.path().join("PWNED").exists());
        }

        let mut request = Request::new(["sh", "-c", "echo \"$PATH|$ADDED|$HOME|${CARGO_MANIFEST_DIR+passed}|${XDG_DATA_DIRS-none}|$IN_BOX|$CONTAINER_ID\""], tree.path());
        request.env.push(("ADDED".into(), "x \"y\" $z".into()));
        let (said, ..) = run_there(&request);
        // Whatever else this computer's profile adds for a login shell.
        let path = format!("{}/dev/bin:/usr/local/bin:/usr/bin:/bin", boxes.path().display());
        let said = said[said.find(&path).unwrap_or(0)..].to_string();
        let passed = if std::env::var_os("CARGO_MANIFEST_DIR").is_some() { "passed" } else { "" };
        assert_eq!(said, format!("{path}|x \"y\" $z|{}|{passed}|none|dev|dev\n", std::env::var("HOME").unwrap()));
        let asked = boxes.log().pop().unwrap();
        assert!(!asked.iter().any(|word| word.contains("\"y\"")), "a value was in Podman's arguments: {asked:?}");
        let user = unsafe { libc::getuid() }.to_string();
        assert_eq!(asked[1..4], ["--interactive", "--user", &user], "not run as the user");

        // A missing program, a missing folder, and Podman's own failure are
        // told apart.
        let (_, said, code, ending) = run_there(&Request::new(["no-such-program"], tree.path()));
        assert_eq!((code, ending), (Some(127), Ending::Ran), "{said}");
        assert_eq!(run_there(&Request::new(["true"], &tree.path().join("gone"))).3, Ending::NoFolder);
        boxes.add("dev", "1a", "exited");
        assert_eq!(run_there(&Request::new(["true"], tree.path())).3, Ending::NotStarted);
        boxes.remove("1a");
        assert_eq!(run_there(&Request::new(["true"], tree.path())).3, Ending::NotStarted);
    }

    /// Stopping reaches everything the program started, though it is out of
    /// Podman's reach, and says it was stopped whatever the exit code.
    #[test]
    fn stopping() {
        let Some(boxes) = StandIn::new() else { return };
        boxes.add("dev", "1a", "running");
        assert_eq!(get_ready("1a", None, false), Ok(()));
        for kill in [false, true] {
            let request = Request::new(["sh", "-c", "sleep 60 & echo $!; sleep 60 & echo $!; wait"], Path::new("/"));
            let (mut child, job) = execution::start(&dev(), &request, |c| {
                c.stdin(Stdio::null()).stdout(Stdio::piped());
            })
            .unwrap();
            let mut out = io::BufReader::new(child.stdout.take().unwrap());
            let mut pids = [String::new(), String::new()];
            for pid in &mut pids {
                io::BufRead::read_line(&mut out, pid).unwrap();
            }
            assert!(!job.was_stopped());
            if kill { job.kill() } else { job.stop() }
            assert_eq!(child.wait().unwrap().code(), Some(if kill { 137 } else { 143 }));
            assert!(job.was_stopped());
            assert_eq!(job.ended(), Ending::Ran);
            for pid in pids {
                let running = || std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())).is_ok_and(|s| !s.contains(") Z "));
                let started = Instant::now();
                while running() && started.elapsed() < Duration::from_secs(3) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(!running(), "left running");
            }
        }

        // Stopped before it had started: it doesn't.
        let tree = TempTree::new(&[]);
        let (mut command, inside) = command("1a", &Request::new(["touch", "ran"], tree.path()), false).unwrap();
        inside.signal(libc::SIGTERM, 0);
        assert_eq!(command.status().unwrap().code(), Some(143));
        assert!(!tree.path().join("ran").exists(), "ran though it was stopped");
        inside.ended();
        assert_eq!(records(), 0, "records are tidied up");
    }

    #[test]
    fn old_records_are_cleared() {
        let tree = TempTree::new(&["999999999-1", "999999999-2.socket", "999999999-3", "1-1", "other", "x-1"]);
        let old = std::time::SystemTime::now() - Duration::from_secs(3 * 24 * 60 * 60);
        for name in ["999999999-1", "999999999-2.socket", "1-1", "other", "x-1"] {
            std::fs::File::options().write(true).open(tree.path().join(name)).unwrap().set_modified(old).unwrap();
        }
        clear_old_records(tree.path());
        let mut left: Vec<_> = std::fs::read_dir(tree.path()).unwrap().flatten().map(|e| e.file_name()).collect();
        left.sort();
        assert_eq!(left, ["1-1", "999999999-3", "other", "x-1"], "not a running one's, a new one, or anything else");
    }

    /// The same folder by the name the box has it by.
    #[test]
    fn folder_names() {
        // As on Fedora Atomic: home is a link to var/home.
        let tree = TempTree::new(&["var/home/me/app/x.c", "srv/code/y.c"]);
        let at = |path: &str| tree.path().join(path);
        std::os::unix::fs::symlink("var/home", at("home")).unwrap();
        std::os::unix::fs::symlink(at("srv/code"), at("var/home/me/code")).unwrap();
        let mount = |path: PathBuf| serde_json::json!({ "Type": "bind", "Source": path, "Destination": path });
        let shared = |mounts: &[&str]| {
            let mut all: Vec<Value> = mounts.iter().map(|m| mount(at(m))).collect();
            all.push(serde_json::json!({ "Type": "bind", "Source": "/", "Destination": "/run/host" }));
            shared_folders(&serde_json::json!({ "Mounts": all }))
        };
        for (mounts, asked, there) in [
            (&["home/me"][..], "home/me/app", Some("home/me/app")),
            (&["home/me"], "var/home/me/app", Some("home/me/app")),
            (&["var/home/me"], "home/me/app", Some("var/home/me/app")),
            (&["home/me", "var/home/me"], "home/me/app", Some("home/me/app")),
            (&["home/me", "var/home/me"], "var/home/me/app", Some("var/home/me/app")),
            // A link in the home folder to a folder the box hasn't got.
            (&["home/me"], "home/me/code", None),
            (&["home/me"], "srv/code", None),
            (&["home/me", "srv/code"], "srv/code", Some("srv/code")),
        ] {
            assert_eq!(place_in(&shared(mounts), &at(asked)), there.map(at), "{asked} with {mounts:?}");
        }
    }

    #[test]
    fn variables_passed_on() {
        let all = ["DISPLAY", "PATH", "LD_LIBRARY_PATH", "LANG", "BASH_FUNC_x%%", "XDG_RUNTIME_DIR", "XDG_DATA_DIRS", "A*", "HOME", "GTK_PATH", ""];
        assert_eq!(passed_on(all.iter().map(OsString::from)), ["DISPLAY", "LANG", "XDG_RUNTIME_DIR"].map(OsString::from));
    }
}
