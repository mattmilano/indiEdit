//! Programs that a signal from here doesn't reach: those in a box, and, when
//! indiEdit runs in a Flatpak, those on the computer outside. Each writes
//! down its process group when it starts, and is stopped from where it runs.
//! What was measured of both is at the top of [`super`] and [`super::host`].

use super::{boxes, host};
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// How long telling a program to stop may take.
const REACH_LIMIT: Duration = Duration::from_secs(20);

/// The line that starts a program: it goes to the folder, writes down the
/// process group it is in, and becomes the program. Its arguments are where
/// to write, the folder, and the program with its own; nothing is pasted
/// into the text.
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

/// Signals a group, as the user.
const SIGNAL: &str = r#"kill "-$1" "-$2""#;

/// Tells a terminal's shell, and what it has in front, that the terminal
/// has gone, as the kernel does when one closes on this computer.
const HANG_UP: &str = r#"read -r l < "/proc/$1/stat" || exit 0
set -- "$1" ${l##*) }
kill -HUP "-$1"; kill -CONT "-$1"
[ "$7" -gt 1 ] && [ "$7" != "$1" ] && kill -HUP "-$7"
exit 0"#;

/// Where a program runs, out of reach.
#[derive(Debug)]
pub enum Place {
    /// In the box `id`, as `user`.
    Box { id: String, user: String },
    /// On this computer, outside the Flatpak indiEdit is in.
    Computer,
}

impl Place {
    /// What runs a line of shell there: the line and its arguments are to be
    /// added.
    fn shell(&self) -> Option<Command> {
        match self {
            Place::Box { id, user } => {
                let mut command = host::command(boxes::podman()?, Path::new("/"), &[]);
                command.args(["exec", "--user", user, id, "/bin/sh", "-c"]);
                Some(command)
            }
            Place::Computer => {
                let mut command = host::command("/bin/sh", Path::new("/"), &[]);
                command.arg("-c");
                Some(command)
            }
        }
    }
}

/// How a program came to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// It ran (its exit code is its own), or was stopped.
    Ran,
    /// The folder it was to run in isn't there.
    NoFolder,
    /// It could not be started: the box is gone, say, or has stopped.
    NotStarted,
}

/// What stopping a program out of reach needs.
#[derive(Debug)]
pub struct Recorded {
    place: Place,
    /// Where the start line writes down its process group.
    record: PathBuf,
    stopped: AtomicBool,
    ended: Arc<AtomicBool>,
}

impl Recorded {
    /// For a program about to start, which writes down its group in
    /// `folder`.
    pub fn new(place: Place, folder: &Path) -> Recorded {
        Recorded { place, record: folder.join(new_name()), stopped: AtomicBool::new(false), ended: Arc::default() }
    }

    /// The command that starts `argv` in `dir`, on a terminal or on pipes.
    pub fn line(&self, dir: &Path, argv: &[OsString], on_terminal: bool) -> Vec<OsString> {
        let mut line: Vec<OsString> = if on_terminal {
            ["/bin/sh", "-c", START, "indiedit"].map(OsString::from).to_vec()
        } else {
            ["/bin/sh", "-c", OWN_GROUP, "indiedit", START].map(OsString::from).to_vec()
        };
        line.extend([self.record.clone().into(), dir.into()]);
        line.extend_from_slice(argv);
        line
    }

    /// Send `signal` to the program and all it started, from where it runs.
    /// `client` is the process group here that started it, ended if it
    /// can't be reached.
    pub fn signal(&self, signal: i32, client: i32) {
        self.stopped.store(true, Ordering::Relaxed);
        let name = if signal == libc::SIGKILL { "KILL" } else { "TERM" };
        self.reach(&[SIGNAL, "indiedit", name], client);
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
        let Some(mut command) = self.place.shell() else { return };
        command.args(script).arg(group.to_string());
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
                            Ok(None) if started.elapsed() < REACH_LIMIT => std::thread::sleep(Duration::from_millis(20)),
                            _ => break false,
                        }
                    };
                    if !reached && !ended.load(Ordering::Relaxed) {
                        log::warn!("A program could not be told to stop");
                        end_client(client);
                    }
                });
            }
            Err(e) => {
                log::warn!("A program could not be told to stop: {e}");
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

impl Drop for Recorded {
    /// Nobody waited for the program (its terminal closed): tidy up, unless
    /// it hasn't started, when the record is what keeps it from starting.
    fn drop(&mut self) {
        if !self.ended.load(Ordering::Relaxed) && std::fs::read_to_string(&self.record).is_ok_and(|r| r.trim().parse::<i32>().is_ok()) {
            let _ = std::fs::remove_file(&self.record);
        }
    }
}

/// A name no other record has, nor one left by an indiEdit that crashed: in
/// a Flatpak, each has the same few process IDs.
pub fn new_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    static STARTED: OnceLock<u128> = OnceLock::new();
    let started = STARTED
        .get_or_init(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|t| t.as_nanos()).unwrap_or(0));
    format!("{}-{started:x}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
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
