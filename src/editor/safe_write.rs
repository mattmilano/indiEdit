//! Writing a document's file so that a failure part way through (a full
//! disk, a quota, a file-size limit, a vanished network drive) can never
//! leave it half-written.
//!
//! GIO's `replace_contents` writes a temporary file beside the original and
//! renames it over the original when the stream is closed, but it closes the
//! stream after a failed write too, which renames the half-written file over
//! the original. And for some files GIO writes in place instead, truncating
//! the original first: one with more than one hard link, one that isn't the
//! user's, one in a folder the user can't write to, and one reached through a
//! symbolic link. So:
//!
//! - the data is written through GIO's replace stream, and on any error the
//!   stream is closed cancelled, which makes GIO delete the temporary file
//!   and leave the original as it was;
//! - a symbolic link is followed here, so the file it leads to is replaced
//!   in one step like any other (the link stays a link);
//! - a file GIO will write in place is first copied to a private backup, put
//!   back if the write fails, and the backup deleted once the save is done.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use gtk4::gio;
use gtk4::prelude::*;

/// Write `bytes` to the file at `path` (following symbolic links), creating
/// it if need be, so that on failure the file is as it was.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    #[cfg(test)]
    if FAIL_WRITES.with(|fail| fail.get()) {
        return Err(io::Error::other("no space left on the disk (a test)"));
    }
    let target = follow_links(path);
    let backup = if written_in_place(&target) { Some(Backup::of(&target)?) } else { None };
    match replace(&target, bytes) {
        Ok(()) => {
            if let Some(backup) = backup {
                backup.discard();
            }
            Ok(())
        }
        Err(e) => match backup {
            None => Err(e),
            Some(backup) => match backup.restore(&target) {
                Ok(()) => {
                    backup.discard();
                    Err(io::Error::new(e.kind(), format!("{e} (the file is as it was)")))
                }
                Err(_) => Err(io::Error::new(
                    e.kind(),
                    format!("{e}. The file may be incomplete: what it held before is kept in {}", backup.path.display()),
                )),
            },
        },
    }
}

#[cfg(test)]
thread_local! {
    static FAIL_WRITES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Make every write fail (or not), for tests of what failing saves do.
#[cfg(test)]
pub fn fail_writes_for_test(fail: bool) {
    FAIL_WRITES.with(|f| f.set(fail));
}

/// Replace the file at `target` through GIO, closing the stream cancelled on
/// any error so GIO drops its temporary file instead of renaming it over the
/// original.
fn replace(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let file = gio::File::for_path(target);
    let stream = file.replace(None, false, gio::FileCreateFlags::NONE, gio::Cancellable::NONE).map_err(to_io)?;
    let failure = match stream.write_all(bytes, gio::Cancellable::NONE) {
        Ok((written, None)) if written == bytes.len() => None,
        Ok((_, Some(e))) | Err(e) => Some(to_io(e)),
        Ok((written, None)) => Some(io::Error::new(
            io::ErrorKind::WriteZero,
            format!("only {written} of {} bytes could be written", bytes.len()),
        )),
    };
    if let Some(e) = failure {
        abandon(&stream);
        return Err(e);
    }
    stream.close(gio::Cancellable::NONE).map_err(to_io)?;
    Ok(())
}

/// Close `stream` without putting what was written in place of the file.
fn abandon(stream: &gio::FileOutputStream) {
    let cancelled = gio::Cancellable::new();
    cancelled.cancel();
    let _ = stream.close(Some(&cancelled));
}

fn to_io(e: gtk4::glib::Error) -> io::Error {
    io::Error::other(e.message().to_string())
}

/// The file `path` leads to through any symbolic links (a link to a file not
/// there yet leads to where that file would be).
fn follow_links(path: &Path) -> PathBuf {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return path.to_path_buf();
    }
    if let Ok(resolved) = fs::canonicalize(path) {
        return resolved;
    }
    let mut at = path.to_path_buf();
    for _ in 0..40 {
        match fs::read_link(&at) {
            Ok(next) if next.is_absolute() => at = next,
            Ok(next) => at = at.parent().map(|p| p.join(&next)).unwrap_or(next),
            Err(_) => break,
        }
    }
    at
}

/// Whether GIO will write the existing file at `target` in place (rather
/// than through a temporary file): it has other hard links, or it isn't the
/// user's (so a new file couldn't be given its owner), or its folder can't
/// be written to.
fn written_in_place(target: &Path) -> bool {
    let Ok(meta) = fs::metadata(target) else { return false };
    if !meta.is_file() {
        return false;
    }
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    let folder_writable = target.parent().is_some_and(|folder| {
        let Ok(folder) = std::ffi::CString::new(folder.as_os_str().as_encoded_bytes()) else { return false };
        // SAFETY: a valid NUL-terminated path; access only reads it.
        unsafe { libc::access(folder.as_ptr(), libc::W_OK) == 0 }
    });
    meta.nlink() > 1 || (meta.uid() != me && me != 0) || !folder_writable
}

/// A private copy of a file's contents, kept while the file is written in
/// place.
struct Backup {
    path: PathBuf,
}

impl Backup {
    fn folder() -> PathBuf {
        crate::execution::host::user_folder("XDG_CACHE_HOME", ".cache").unwrap_or_else(std::env::temp_dir).join("indiedit").join("save-backups")
    }

    /// Copy the file at `target`. Without a copy nothing is written: the
    /// write could not be undone.
    fn of(target: &Path) -> io::Result<Backup> {
        let refuse = |e: io::Error| {
            io::Error::new(e.kind(), format!("a copy of the file could not be kept while saving it ({e}), so nothing was written"))
        };
        let folder = Self::folder();
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder).map_err(refuse)?;
        let name = target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let path = folder.join(format!("{stamp}-{}-{name}", std::process::id()));
        let mut copy = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).map_err(refuse)?;
        let copied = fs::File::open(target).and_then(|mut original| io::copy(&mut original, &mut copy)).and_then(|_| copy.sync_all());
        if let Err(e) = copied {
            let _ = fs::remove_file(&path);
            return Err(refuse(e));
        }
        Ok(Backup { path })
    }

    /// Put the copy back into `target`, in place (keeping its links).
    fn restore(&self, target: &Path) -> io::Result<()> {
        let saved = fs::read(&self.path)?;
        let mut file = fs::OpenOptions::new().write(true).truncate(true).open(target)?;
        file.write_all(&saved)?;
        file.sync_all()
    }

    fn discard(self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    /// Run [`write`] in a child process whose files may grow to `limit`
    /// bytes at most (as a full disk or a quota would stop it), writing
    /// `size` bytes to `path`; returns whether the write reported success.
    fn write_with_limit(path: &Path, size: usize, limit: u64, cache: &Path) -> bool {
        use std::os::unix::process::CommandExt;
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", "editor::safe_write::tests::limited_writer", "--nocapture", "--test-threads=1"])
            .env("INDIEDIT_LIMITED_WRITE", path)
            .env("INDIEDIT_LIMITED_SIZE", size.to_string())
            .env("XDG_CACHE_HOME", cache);
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            child.pre_exec(move || {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                let rlimit = libc::rlimit { rlim_cur: limit, rlim_max: limit };
                libc::setrlimit(libc::RLIMIT_FSIZE, &rlimit);
                Ok(())
            });
        }
        let out = child.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("limited writer ran"), "the child test didn't run: {text}");
        text.contains("write: ok")
    }

    /// The child's half of [`write_with_limit`]; does nothing on its own.
    #[test]
    fn limited_writer() {
        let (Ok(path), Ok(size)) = (std::env::var("INDIEDIT_LIMITED_WRITE"), std::env::var("INDIEDIT_LIMITED_SIZE")) else {
            return;
        };
        println!("limited writer ran");
        let bytes = vec![b'n'; size.parse().unwrap()];
        match write(Path::new(&path), &bytes) {
            Ok(()) => println!("write: ok"),
            Err(e) => println!("write: failed: {e}"),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("indiedit-safe-write-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_failed_save_leaves_the_file_as_it_was() {
        let dir = scratch("atomic");
        let file = dir.join("notes.txt");
        let original = vec![b'o'; 50_000];
        fs::write(&file, &original).unwrap();
        // 200 KB can't be written where files stop at 100 KB.
        assert!(!write_with_limit(&file, 200_000, 100_000, &dir.join("cache")));
        assert_eq!(fs::read(&file).unwrap(), original, "the original was damaged");
        // Only the file is left, and the child's cache folder if something
        // in it made one (GLib does on some systems): no temporary file.
        let mut left: Vec<String> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert!(left == ["notes.txt"] || left == ["cache", "notes.txt"], "left behind: {left:?}");
        let backups = dir.join("cache/indiedit/save-backups");
        assert!(fs::read_dir(&backups).map_or(true, |mut b| b.next().is_none()), "a backup was left behind");
        // Within the limit it saves.
        assert!(write_with_limit(&file, 60_000, 100_000, &dir.join("cache")));
        assert_eq!(fs::read(&file).unwrap(), vec![b'n'; 60_000]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_save_in_place_is_undone() {
        // Hard-linked, so written in place to keep the links.
        let dir = scratch("inplace");
        let file = dir.join("notes.txt");
        let original = vec![b'o'; 50_000];
        fs::write(&file, &original).unwrap();
        fs::hard_link(&file, dir.join("other-name.txt")).unwrap();
        let cache = dir.join("cache");
        assert!(written_in_place(&file));
        assert!(!write_with_limit(&file, 200_000, 100_000, &cache));
        assert_eq!(fs::read(&file).unwrap(), original, "the original was damaged");
        assert_eq!(fs::read(dir.join("other-name.txt")).unwrap(), original, "the link was broken");
        assert_eq!(fs::read_dir(cache.join("indiedit/save-backups")).unwrap().count(), 0, "the backup was kept");
        // Saved, it stays linked, and the backup goes.
        assert!(write_with_limit(&file, 60_000, 100_000, &cache));
        assert_eq!(fs::read(dir.join("other-name.txt")).unwrap(), vec![b'n'; 60_000]);
        assert_eq!(fs::metadata(&file).unwrap().nlink(), 2);
        assert_eq!(fs::read_dir(cache.join("indiedit/save-backups")).unwrap().count(), 0);
        let folder = fs::metadata(cache.join("indiedit/save-backups")).unwrap();
        assert_eq!(folder.permissions().mode() & 0o777, 0o700, "backups are the user's alone");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_through_a_symbolic_link() {
        let dir = scratch("symlink");
        fs::create_dir_all(dir.join("real")).unwrap();
        let target = dir.join("real/notes.txt");
        let original = vec![b'o'; 50_000];
        fs::write(&target, &original).unwrap();
        let link = dir.join("link.txt");
        std::os::unix::fs::symlink("real/notes.txt", &link).unwrap();
        // A failure leaves the file it leads to as it was...
        assert!(!write_with_limit(&link, 200_000, 100_000, &dir.join("cache")));
        assert_eq!(fs::read(&target).unwrap(), original, "the original was damaged");
        // ...and a save writes it, keeping the link a link.
        write(&link, b"through the link\n").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&target).unwrap(), b"through the link\n");
        // A link to a file not there yet creates it.
        std::os::unix::fs::symlink("real/new.txt", dir.join("dangling.txt")).unwrap();
        write(&dir.join("dangling.txt"), b"new\n").unwrap();
        assert_eq!(fs::read(dir.join("real/new.txt")).unwrap(), b"new\n");
        assert!(fs::symlink_metadata(dir.join("dangling.txt")).unwrap().file_type().is_symlink());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_keeps_permissions() {
        let dir = scratch("modes");
        for mode in [0o600, 0o755, 0o640] {
            let file = dir.join(format!("f{mode:o}"));
            fs::write(&file, "before").unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
            write(&file, b"after").unwrap();
            assert_eq!(fs::read(&file).unwrap(), b"after");
            assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, mode);
        }
        // A new file is created.
        write(&dir.join("new.txt"), b"hello").unwrap();
        assert_eq!(fs::read(dir.join("new.txt")).unwrap(), b"hello");
        let _ = fs::remove_dir_all(&dir);
    }
}
