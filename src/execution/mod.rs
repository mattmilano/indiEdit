//! The one place that starts programs for a project, and stops them: its
//! builds, terminals, language servers, debuggers and scripts. Everything
//! else asks this module, naming where to run with a [`Target`] passed in
//! each call (never kept in a global: two open projects can differ).
//!
//! Git does not come through here. It reads the same files wherever it
//! runs, and its hardening is written for this computer (`editor::git`).
//!
//! # What was measured in real boxes (December 2026)
//!
//! With rootless Podman 4.9.3, crun and Distrobox 1.7.0, in a box sharing
//! this computer's process list (Distrobox's default) and in one with its
//! own (`--unshare-process`), both Ubuntu 24.04; starting and stopping were
//! also measured in plain Fedora 41 and Alpine 3.20 containers.
//!
//! Protocols (clangd, GDB, 1 MB of every byte value):
//!
//! - `podman exec -i` carries them unchanged. clangd's `initialize` took
//!   65 to 90 ms, and GDB stopped at a breakpoint, evaluated `a+b` and ran
//!   to the end as on this computer. One `podman exec` costs about 100 ms.
//! - `distrobox enter --no-tty` does not, and must never be given a file
//!   name or a command: it ends in `eval`, in a shell on *this computer*,
//!   so a file called `$(touch PWNED)` ran `touch` here. It is only used
//!   with fixed words, to get a box ready (`-- true`).
//!
//! Starting:
//!
//! - `podman exec` runs as root unless told otherwise, and files a build
//!   made would not be the user's: always give `--user`.
//! - It passes nothing of this process's environment. `--env NAME`, with no
//!   value, takes the value from there and keeps it out of the process list.
//! - With a terminal, Podman keeps Ctrl-P for itself unless `--detach-keys`
//!   is empty. Resizing, Ctrl-C, Ctrl-Z, colours and the exit code are then
//!   right.
//! - Exit code 125 is Podman's own for a box that is missing, and it gives
//!   255 for one that is stopped, so neither can also mean something else.
//!   A missing program is 127.
//!
//! Stopping:
//!
//! - Ending the `podman exec` process ends Podman only: 2 of 2 programs in
//!   the box ran on, and SIGTERM then gave exit code 0, a success. Programs
//!   are stopped from inside the box, by process group.
//! - The program Podman starts does not lead its group (its `$$` is not the
//!   group), and in a box with its own process list the group reads as 0.
//!   So the start line makes a group of its own with `setsid`, and writes
//!   down the group it finds itself in. Stopping it that way left nothing
//!   running in all four containers, in 150 to 250 ms, and gave 143 for
//!   SIGTERM and 137 for SIGKILL.
//! - `kill -TERM -- "-GROUP"` is refused by Debian's and Ubuntu's `sh`, and
//!   complained about by Alpine's; `kill -TERM "-GROUP"` works in all.
//! - Closing a terminal ends Podman but leaves the shell and what it runs in
//!   the box, so the shell's group is sent SIGHUP from inside, as the kernel
//!   does on this computer.
//! - A program that ends when its input closes (language servers, debuggers)
//!   does so in a box too, even when Podman is killed.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};

/// Where a program runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Target {
    /// This computer.
    #[default]
    Host,
}

/// A program to run.
pub struct Request<'a> {
    /// The program and its arguments.
    pub argv: Vec<OsString>,
    /// The folder it runs in.
    pub dir: &'a Path,
    /// Variables to add to its environment.
    pub env: Vec<(OsString, OsString)>,
}

impl<'a> Request<'a> {
    pub fn new<A: Into<OsString>>(argv: impl IntoIterator<Item = A>, dir: &'a Path) -> Self {
        Request { argv: argv.into_iter().map(Into::into).collect(), dir, env: Vec::new() }
    }
}

/// A program that was started, for stopping it and all it started.
#[derive(Clone, Debug)]
pub struct Job {
    /// Its process group on this computer.
    group: i32,
}

impl Job {
    /// Ask it and everything it started to end (SIGTERM).
    pub fn stop(&self) {
        self.signal(libc::SIGTERM);
    }

    /// End it and everything it started at once (SIGKILL).
    pub fn kill(&self) {
        self.signal(libc::SIGKILL);
    }

    fn signal(&self, signal: i32) {
        if self.group > 0 {
            unsafe {
                libc::killpg(self.group, signal);
            }
        }
    }
}

/// Start `request`'s program in a process group of its own, so that
/// stopping it also stops whatever it started. `pipes` says where its input
/// and output go.
pub fn start(target: &Target, request: &Request, pipes: impl FnOnce(&mut Command)) -> io::Result<(Child, Job)> {
    use std::os::unix::process::CommandExt;
    let mut command = command(target, request)?;
    pipes(&mut command);
    let child = command.process_group(0).spawn()?;
    let job = Job { group: child.id() as i32 };
    Ok((child, job))
}

fn command(target: &Target, request: &Request) -> io::Result<Command> {
    let (program, args) = request.argv.split_first().ok_or_else(|| io::Error::other("nothing to run"))?;
    match target {
        Target::Host => {
            let mut command = Command::new(program);
            command.args(args).current_dir(request.dir).envs(request.env.iter().map(|(name, value)| (name, value)));
            Ok(command)
        }
    }
}

/// What a terminal starts, for a program that is typed to.
pub struct InTerminal {
    pub argv: Vec<OsString>,
}

impl InTerminal {
    /// The job, once the terminal has started it as process `pid`. A
    /// terminal starts its program in a new session, so its process is also
    /// its process group's.
    pub fn started(self, pid: i32) -> Job {
        Job { group: pid }
    }
}

/// How a terminal starts `request`'s program. The terminal itself sets the
/// folder on this computer.
pub fn in_terminal(target: &Target, request: &Request) -> InTerminal {
    match target {
        Target::Host => InTerminal { argv: request.argv.clone() },
    }
}

/// Run a short command to find something out, and return what it said.
/// None if it could not be run. Waits for it.
pub fn probe(target: &Target, argv: &[&str]) -> Option<Output> {
    match target {
        Target::Host => {
            let (program, args) = argv.split_first()?;
            Command::new(program).args(args).stdin(Stdio::null()).output().ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::process::ExitStatusExt;

    fn output(request: &Request) -> (String, Option<i32>) {
        let (mut child, _) = start(&Target::Host, request, |c| {
            c.stdin(Stdio::null()).stdout(Stdio::piped());
        })
        .unwrap();
        let mut text = String::new();
        child.stdout.take().unwrap().read_to_string(&mut text).unwrap();
        (text, child.wait().unwrap().code())
    }

    /// On this computer a program is started as it is: its arguments, its
    /// folder, and the environment indiEdit has with what is added to it.
    #[test]
    fn on_this_computer() {
        let tree = crate::ui::test_support::TempTree::new(&[]);
        let dir = tree.path().canonicalize().unwrap();
        let awkward = ["a b", "", "-n", "$HOME;`x`", "it's \"é\""];
        let mut request = Request::new(["/bin/sh", "-c", "pwd; printf '[%s]' \"$@\"; echo; echo \"$ADDED\"; exit 3", "sh"], &dir);
        request.argv.extend(awkward.iter().map(OsString::from));
        request.env.push(("ADDED".into(), "x y".into()));
        let expected = format!("{}\n{}\nx y\n", dir.display(), awkward.map(|a| format!("[{a}]")).concat());
        assert_eq!(output(&request), (expected, Some(3)));
        assert_eq!(in_terminal(&Target::Host, &request).argv, request.argv);
        assert!(start(&Target::Host, &Request::new(Vec::<OsString>::new(), &dir), |_| {}).is_err());
        assert!(start(&Target::Host, &Request::new(["/no/such/program"], &dir), |_| {}).is_err());
        let said = probe(&Target::Host, &["/bin/sh", "-c", "echo one; echo two >&2; exit 4"]).unwrap();
        assert_eq!((said.stdout.as_slice(), said.stderr.as_slice(), said.status.code()), (&b"one\n"[..], &b"two\n"[..], Some(4)));
        assert!(probe(&Target::Host, &["/no/such/program"]).is_none());
    }

    /// Stopping reaches the program's whole group, politely or not.
    #[test]
    fn stopping_on_this_computer() {
        for (kill, signal) in [(false, libc::SIGTERM), (true, libc::SIGKILL)] {
            let request = Request::new(["/bin/sh", "-c", "sleep 60 & echo $!; wait"], Path::new("/"));
            let (mut child, job) = start(&Target::Host, &request, |c| {
                c.stdout(Stdio::piped());
            })
            .unwrap();
            let mut out = io::BufReader::new(child.stdout.take().unwrap());
            let mut pid = String::new();
            io::BufRead::read_line(&mut out, &mut pid).unwrap();
            if kill { job.kill() } else { job.stop() }
            assert_eq!(child.wait().unwrap().signal(), Some(signal));
            // The pipe closes only once the child process is gone as well.
            assert_eq!(out.read_to_string(&mut String::new()).unwrap(), 0);
        }
    }
}
