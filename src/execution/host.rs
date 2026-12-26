//! This computer, when indiEdit runs in a Flatpak. The Flatpak brings its own
//! system files: it has no compilers, no Git, no Podman, and not the user's
//! shell. All of those are outside, and are run there by Flatpak's
//! `flatpak-spawn --host` (which the Flatpak has to be allowed to use, so it
//! contains nothing). Installed as an ordinary package, indiEdit runs
//! programs directly, and nothing here changes that.
//!
//! # What was measured (December 2026)
//!
//! With Flatpak 1.14.6, from inside a real Flatpak, though not with GNOME's
//! runtime:
//!
//! - Input, output, arguments, folders and exit codes come through as they
//!   are (1 MB of every byte value; names with quotes, `$` and newlines),
//!   and one start costs about 5 ms.
//! - A missing program or folder is exit code 1, like any failure, so a line
//!   of shell starts programs here too, and tells them apart.
//! - Ending `flatpak-spawn` doesn't end what it started: SIGTERM reached
//!   only the program itself (2 of 2 it had started ran on, and the exit
//!   code said it was stopped), and SIGKILL nothing, with or without
//!   `--watch-bus`. Signalled out there by its process group, as in a box,
//!   nothing was left, in 7 to 16 ms.
//! - Variables can be passed through a file nobody else sees (`--env-fd`)
//!   rather than among the arguments, which everybody does.
//! - A terminal has to be left to the program: when VTE makes it
//!   `flatpak-spawn`'s own, as it does by itself, the shell outside has no
//!   job control, no Ctrl-Z and no `/dev/tty` (so `sudo` can't ask for a
//!   password). With `VTE_PTY_NO_CTTY`, Flatpak gives it to the program, and
//!   those work, with resizing, Ctrl-C and closing. Only its name isn't
//!   known there (`tty` says "not a tty"); `tmux` and `podman exec -it`
//!   don't mind.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

#[cfg(test)]
thread_local! {
    /// A stand-in for `flatpak-spawn`, for the tests of this thread.
    pub(crate) static STAND_IN: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// The program that reaches the computer outside, in a Flatpak.
fn spawner() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(stand_in) = STAND_IN.with(|s| s.borrow().clone()) {
        return Some(stand_in);
    }
    static FLATPAK: OnceLock<bool> = OnceLock::new();
    FLATPAK.get_or_init(|| Path::new("/.flatpak-info").exists()).then(|| PathBuf::from("flatpak-spawn"))
}

/// Whether indiEdit runs in a Flatpak, and so apart from this computer's
/// programs and system files.
pub fn is_outside() -> bool {
    spawner().is_some()
}

/// `program`, run on this computer in `dir` with `env` added to its
/// environment. Its arguments can be added to what is returned.
pub fn command(program: impl AsRef<OsStr>, dir: &Path, env: &[(OsString, OsString)]) -> Command {
    use std::os::unix::process::CommandExt;
    let Some(spawner) = spawner() else {
        let mut command = Command::new(program);
        command.current_dir(dir).envs(env.iter().map(|(name, value)| (name, value)));
        return command;
    };
    let mut command = Command::new(spawner);
    let mut folder = OsString::from("--directory=");
    folder.push(there(dir));
    command.arg("--host").arg(folder).current_dir("/");
    if !env.is_empty() {
        match variables(env) {
            Ok(file) => {
                command.arg(format!("--env-fd={}", file.as_raw_fd()));
                // Open in the program started, and in no other.
                unsafe {
                    command.pre_exec(move || match libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) {
                        -1 => Err(io::Error::last_os_error()),
                        _ => Ok(()),
                    });
                }
            }
            Err(e) => log::warn!("Variables could not be passed on: {e}"),
        }
    }
    command.arg(program);
    command
}

/// `env` in a file of memory, as `--env-fd` reads it.
fn variables(env: &[(OsString, OsString)]) -> io::Result<std::fs::File> {
    let fd = unsafe { libc::memfd_create(c"indiedit-environment".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    for (name, value) in env {
        file.write_all(name.as_bytes())?;
        file.write_all(b"=")?;
        file.write_all(value.as_bytes())?;
        file.write_all(b"\0")?;
    }
    file.rewind()?;
    Ok(file)
}

/// What a terminal starts to run `argv` on this computer.
pub fn in_terminal(argv: Vec<OsString>) -> Vec<OsString> {
    let Some(spawner) = spawner() else { return argv };
    let version = unsafe {
        vte4::ffi::vte_get_major_version() * 10_000 + vte4::ffi::vte_get_minor_version() * 100 + vte4::ffi::vte_get_micro_version()
    };
    // What VTE tells the programs in it, which stops at `flatpak-spawn`.
    let mut all: Vec<OsString> = vec![
        spawner.into(),
        "--host".into(),
        "--env=TERM=xterm-256color".into(),
        "--env=COLORTERM=truecolor".into(),
        format!("--env=VTE_VERSION={version}").into(),
    ];
    all.extend(argv);
    all
}

/// The environment programs on this computer have: the session's. In a
/// Flatpak, indiEdit's own is another.
pub fn environment() -> BTreeMap<OsString, OsString> {
    fn ask() -> BTreeMap<OsString, OsString> {
        let said = command("env", Path::new("/"), &[]).arg("-0").stdin(Stdio::null()).output();
        let said = match said {
            Ok(output) if output.status.success() => output.stdout,
            Ok(output) => {
                log::warn!("Programs outside the Flatpak can't be run: {}", String::from_utf8_lossy(&output.stderr).trim());
                Vec::new()
            }
            Err(e) => {
                log::warn!("flatpak-spawn could not be run: {e}");
                Vec::new()
            }
        };
        said.split(|b| *b == 0)
            .filter_map(|line| {
                let at = line.iter().position(|b| *b == b'=').filter(|at| *at > 0)?;
                Some((OsString::from_vec(line[..at].to_vec()), OsString::from_vec(line[at + 1..].to_vec())))
            })
            .collect()
    }
    if !is_outside() {
        return std::env::vars_os().collect();
    }
    #[cfg(test)]
    if STAND_IN.with(|s| s.borrow().is_some()) {
        return ask();
    }
    static SESSION: OnceLock<BTreeMap<OsString, OsString>> = OnceLock::new();
    SESSION.get_or_init(ask).clone()
}

/// One of the variables of [`environment`].
pub fn variable(name: &str) -> Option<OsString> {
    if is_outside() { environment().get(OsStr::new(name)).cloned() } else { std::env::var_os(name) }
}

// -------------------------------------------------------------- Names --

/// Whether a Flatpak has its own in place of this computer's `path`, and
/// this computer's under `/run/host`.
fn has_its_own(path: &Path) -> bool {
    let mut parts = path.components();
    parts.next() == Some(Component::RootDir)
        && matches!(parts.next(), Some(Component::Normal(first))
            if ["usr", "etc", "bin", "sbin", "lib", "lib32", "lib64"].iter().any(|own| first == *own))
}

/// This computer's file `path` by the name it has here, if it is here.
pub fn here(path: &Path) -> Option<PathBuf> {
    if !is_outside() || !has_its_own(path) {
        return Some(path.to_path_buf());
    }
    let inside = Path::new("/run/host").join(path.strip_prefix("/").unwrap_or(path));
    inside.exists().then_some(inside)
}

/// What this computer calls the file that is `path` here.
pub fn there(path: &Path) -> PathBuf {
    if is_outside() {
        if let Ok(rest) = path.strip_prefix("/run/host") {
            let outside = Path::new("/").join(rest);
            if has_its_own(&outside) {
                return outside;
            }
        }
    }
    path.to_path_buf()
}

// ------------------------------------------------------------ Folders --

/// The user's folder `variable` (`XDG_CONFIG_HOME`, say) for programs on
/// this computer, `usual` in the home folder when not set. A Flatpak has
/// others for its own program; indiEdit uses the same ones either way, so
/// that settings, drafts and unsent changes don't depend on how it was
/// installed.
pub fn user_folder(variable: &str, usual: &str) -> Option<PathBuf> {
    let set = if is_outside() { std::env::var_os(format!("HOST_{variable}")) } else { std::env::var_os(variable) };
    set.map(PathBuf::from).filter(|folder| folder.is_absolute()).or_else(|| Some(dirs::home_dir()?.join(usual)))
}

/// Have GTK find this computer's themes, and GtkSourceView the user's own
/// color schemes and languages. Both look in the Flatpak's data folder, so
/// that gets links to them. To be done before GTK starts.
pub fn link_styles() {
    let (Some(here), Some(there)) = (std::env::var_os("XDG_DATA_HOME").map(PathBuf::from), user_folder("XDG_DATA_HOME", ".local/share")) else {
        return;
    };
    if !is_outside() || here == there || std::fs::create_dir_all(&here).is_err() {
        return;
    }
    for (name, original) in [("themes", PathBuf::from("/run/host/usr/share/themes")), ("gtksourceview-5", there.join("gtksourceview-5"))] {
        // (Kept, if there is something by that name.)
        let _ = std::os::unix::fs::symlink(original, here.join(name));
    }
}

/// A folder of indiEdit's own for the session, that only the user can look
/// into, and that programs outside have too, by the same name.
pub fn session_folder() -> io::Result<PathBuf> {
    let mut dir = glib::user_runtime_dir();
    if is_outside() {
        // The part of the session's folder a Flatpak shares.
        if let Some(id) = std::env::var_os("FLATPAK_ID") {
            dir = dir.join("app").join(id);
        }
    }
    let dir = dir.join("indiedit");
    super::make_private(&dir)?;
    Ok(dir)
}

/// A stand-in for `flatpak-spawn`, for the tests of one thread: what it
/// starts is on this computer all the same, but out of its reach, and with
/// the session's variables rather than indiEdit's, as measured above.
#[cfg(test)]
pub(crate) mod stand_in {
    use super::*;
    use crate::ui::test_support::TempTree;

    const SPAWN: &str = r#"#!/usr/bin/env -S python3 -I
import json, os, signal, sys
here = os.path.dirname(os.path.abspath(__file__))
args, env, folder = sys.argv[1:], {"MARK": "outside", "SHELL": "/bin/bash"}, "/"
for name in ("PATH", "HOME", "LANG", "XDG_RUNTIME_DIR"):
    if name in os.environ:
        env[name] = os.environ[name]
with open(here + "/log", "a") as f:
    f.write(json.dumps(args) + "\n")
if args.pop(0) != "--host":
    sys.exit("not for the host")
while args[0].startswith("--"):
    option, _, value = args.pop(0).partition("=")
    if option == "--directory":
        folder = value
    elif option == "--env":
        name, _, value = value.partition("=")
        env[name] = value
    elif option == "--env-fd":
        with os.fdopen(int(value), "rb") as f:
            for line in f.read().split(b"\0")[:-1]:
                name, _, value = line.partition(b"=")
                env[name.decode()] = value.decode()
    else:
        sys.exit("unknown option " + option)
if os.path.exists(here + "/refused"):
    print("Portal call failed: org.freedesktop.DBus.Error.ServiceUnknown", file=sys.stderr)
    sys.exit(1)
read, write = os.pipe()
pid = os.fork()
if pid == 0:
    os.close(read)
    os.setsid()
    try:
        os.chdir(folder)
        os.set_inheritable(write, False)
        os.execvpe(args[0], args, env)
    except OSError as e:
        os.write(write, str(e).encode())
        os._exit(1)
os.close(write)
problem = os.read(read, 1000)
if problem:
    print("Portal call failed: Failed to start command:", problem.decode(), file=sys.stderr)
    sys.exit(1)
signal.signal(signal.SIGTERM, lambda *_: os.kill(pid, signal.SIGTERM))
code = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
os._exit(128 - code if code < 0 else code)
"#;

    /// As if in a Flatpak, on this thread, for as long as this is kept.
    pub(crate) struct Outside {
        tree: TempTree,
    }

    impl Outside {
        /// None where Python isn't installed.
        pub(crate) fn new() -> Option<Outside> {
            if !Command::new("python3").arg("--version").output().is_ok_and(|o| o.status.success()) {
                eprintln!("skipped: needs python3");
                return None;
            }
            let tree = TempTree::new(&["log"]);
            tree.write_program("flatpak-spawn", SPAWN);
            let spawn = tree.path().join("flatpak-spawn");
            STAND_IN.with(|s| s.replace(Some(spawn)));
            Some(Outside { tree })
        }

        /// Have everything refused, as without the permission to run
        /// programs outside.
        pub(crate) fn refuse(&self) {
            self.tree.write("refused", "");
        }

        /// What was asked for, each with its arguments.
        pub(crate) fn log(&self) -> Vec<Vec<String>> {
            let text = std::fs::read_to_string(self.tree.path().join("log")).unwrap();
            text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
        }
    }

    impl Drop for Outside {
        fn drop(&mut self) {
            STAND_IN.with(|s| s.replace(None));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stand_in::Outside;
    use super::*;
    use crate::execution::{self, Ending, Request, Target};
    use crate::ui::test_support::TempTree;
    use std::io::{BufRead, BufReader};

    fn run(request: &Request) -> (String, String, Option<i32>, Ending) {
        let (child, job) = execution::start(&Target::Host, request, |c| {
            c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        })
        .unwrap();
        let said = child.wait_with_output().unwrap();
        let ending = job.ended();
        (String::from_utf8_lossy(&said.stdout).into(), String::from_utf8_lossy(&said.stderr).into(), said.status.code(), ending)
    }

    /// Whatever is in names, arguments and variables, a program outside gets
    /// it as it is, with the session's environment, and no value is among
    /// the arguments others can see.
    #[test]
    fn programs_outside_a_flatpak() {
        let Some(outside) = Outside::new() else { return };
        let tree = TempTree::new(&[]);
        for name in ["plain", "a b 'c' \"d\"", "$(touch PWNED) `x`;y", "-n", "\u{e9} \u{6f22}", "*", "--env=X=1"] {
            let dir = tree.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let awkward = ["a b", "", "-n", "--", "$HOME;`touch PWNED`", "it's \"\u{e9}\"", "a\nb", "\\", "--host"];
            let mut request = Request::new(["sh", "-c", "pwd; printf '[%s]' \"$@\"; echo \"$ADDED $MARK\"; echo oops >&2; exit 3", "sh"], &dir);
            request.argv.extend(awkward.iter().map(OsString::from));
            request.env.push(("ADDED".into(), "x \"y\" $z\n\u{e9}".into()));
            let expected = format!("{}\n{}x \"y\" $z\n\u{e9} outside\n", dir.display(), awkward.map(|a| format!("[{a}]")).concat());
            assert_eq!(run(&request), (expected, "oops\n".into(), Some(3), Ending::Ran));
        }
        assert!(!outside.log().iter().flatten().any(|word| word.contains("$z")), "a value was among the arguments");
        let said = command("pwd", tree.path(), &[]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&said.stdout).trim_end(), tree.path().to_str().unwrap());

        // What can go wrong is told apart.
        assert_eq!(run(&Request::new(["no-such-program"], tree.path())).2, Some(127));
        let gone = tree.path().join("gone");
        let ending = run(&Request::new(["true"], &gone)).3;
        assert_eq!(ending.problem(&Target::Host, &gone).unwrap(), format!("there is no folder {}", gone.display()));
        outside.refuse();
        assert_eq!(run(&Request::new(["true"], tree.path())).3, Ending::NotStarted);
        assert_eq!(environment(), BTreeMap::new());
    }

    /// Stopping reaches all that a program started, though ending
    /// `flatpak-spawn` wouldn't.
    #[test]
    fn stopping_outside_a_flatpak() {
        let Some(_outside) = Outside::new() else { return };
        for kill in [false, true] {
            let request = Request::new(["sh", "-c", "sleep 60 & echo $!; sleep 60 & echo $!; wait"], Path::new("/"));
            let (mut child, job) = execution::start(&Target::Host, &request, |c| {
                c.stdin(Stdio::null()).stdout(Stdio::piped());
            })
            .unwrap();
            let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
            let pids = [out.next().unwrap().unwrap(), out.next().unwrap().unwrap()];
            if kill { job.kill() } else { job.stop() }
            assert_eq!(child.wait().unwrap().code(), Some(if kill { 137 } else { 143 }));
            assert!(job.was_stopped());
            assert_eq!(job.ended(), Ending::Ran);
            for pid in pids {
                let running = || std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z "));
                let started = std::time::Instant::now();
                while running() && started.elapsed().as_secs() < 3 {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                assert!(!running(), "left running");
            }
        }
    }

    /// The session's programs, shell and folders are found, not the
    /// Flatpak's own.
    #[test]
    fn finding_things_outside_a_flatpak() {
        let sh = execution::programs::which("sh").unwrap();
        let native = environment();
        let Some(outside) = Outside::new() else { return };
        assert!(is_outside());
        assert_eq!(environment().get(OsStr::new("MARK")), Some(&"outside".into()));
        assert!(!environment().contains_key(OsStr::new("CARGO_MANIFEST_DIR")) || !native.contains_key(OsStr::new("CARGO_MANIFEST_DIR")));
        assert_eq!(variable("SHELL"), Some("/bin/bash".into()));
        assert_eq!(execution::programs::which("sh"), Some(sh));
        assert_eq!(execution::programs::which("no-such-program"), None);
        assert!(outside.log().iter().any(|asked| asked.contains(&"no-such-program".to_string())), "looked for in here");

        let start = execution::in_terminal(&Target::Host, &Request::new(["bash", "-l"], Path::new(""))).unwrap();
        assert!(start.leave_terminal, "the shell would have no job control");
        let argv: Vec<String> = start.argv.iter().map(|a| a.to_string_lossy().to_string()).collect();
        assert!(argv[0].ends_with("flatpak-spawn") && argv[2] == "--env=TERM=xterm-256color", "{argv:?}");
        assert_eq!(argv[argv.len() - 3..], [std::env::current_dir().unwrap().to_str().unwrap(), "bash", "-l"]);
    }

    /// System files are this computer's, by the names they have in a
    /// Flatpak, and by their own to programs outside.
    #[test]
    fn names_outside_a_flatpak() {
        for path in ["/usr/include/stdio.h", "/home/me/x.c"] {
            assert_eq!(here(Path::new(path)).as_deref(), Some(Path::new(path)));
            assert_eq!(there(Path::new(path)), Path::new(path));
        }
        let Some(_outside) = Outside::new() else { return };
        assert_eq!(here(Path::new("/home/me/x.c")), Some("/home/me/x.c".into()));
        assert_eq!(here(Path::new("/usrlocal/x.c")), Some("/usrlocal/x.c".into()));
        // (There is no /run/host where the tests run.)
        assert_eq!(here(Path::new("/usr/include/no-such-file.h")), None, "taken for the Flatpak's own");
        assert_eq!(there(Path::new("/run/host/usr/include/stdio.h")), Path::new("/usr/include/stdio.h"));
        assert_eq!(there(Path::new("/run/host/etc/fstab")), Path::new("/etc/fstab"));
        assert_eq!(there(Path::new("/home/me/x.c")), Path::new("/home/me/x.c"));
        assert_eq!(there(Path::new("/run/host/monitor")), Path::new("/run/host/monitor"));
    }

    /// Two runs never give a program the same record, even with the same
    /// process ID, as in a Flatpak: a record left by a crash would keep the
    /// next program from starting.
    #[test]
    fn records_have_their_own_names() {
        let names: std::collections::BTreeSet<String> = (0..100).map(|_| execution::recorded::new_name()).collect();
        assert_eq!(names.len(), 100);
        let started = names.first().unwrap().split('-').nth(1).unwrap().to_string();
        assert!(u128::from_str_radix(&started, 16).unwrap() > 1 << 60, "nothing of when this indiEdit started: {started}");
    }
}
