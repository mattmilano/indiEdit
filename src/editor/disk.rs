//! Noticing when a file changes on disk underneath the editor.
//!
//! When a document is opened or saved, the editor records the file's
//! [`DiskState`]: its metadata stamp and a hash of its bytes. Later checks
//! compare against that. A differing stamp alone is not a change, since
//! `touch` or a checkout of identical content alters it too; only different
//! bytes are. This module is UI-free and unit-tested.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Cheap-to-read identity of a file version: modification time, size, and
/// inode (another program saving by writing a new file and renaming it over
/// the old one changes the inode even when time and size match).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    mtime_ns: i128,
    size: u64,
    inode: u64,
    device: u64,
}

impl Stamp {
    /// The stamp of the file at `path`, following symbolic links, or `None`
    /// if there is no file there.
    pub fn of(path: &Path) -> Option<Stamp> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Stamp {
            mtime_ns: meta.mtime() as i128 * 1_000_000_000 + meta.mtime_nsec() as i128,
            size: meta.size(),
            inode: meta.ino(),
            device: meta.dev(),
        })
    }
}

/// What the editor last read from, or wrote to, a document's file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskState {
    /// `None` once the file has been found missing.
    pub stamp: Option<Stamp>,
    pub hash: u64,
}

impl DiskState {
    /// The state of a file just written with `bytes`.
    pub fn written(path: &Path, bytes: &[u8]) -> DiskState {
        DiskState { stamp: Stamp::of(path), hash: content_hash(bytes) }
    }
}

/// Read a file and record its state. The stamp is taken before reading, so a
/// change that lands during the read shows up as a stamp mismatch on the
/// next check rather than being missed.
pub fn read(path: &Path) -> io::Result<(Vec<u8>, DiskState)> {
    let stamp = Stamp::of(path);
    let bytes = std::fs::read(path)?;
    let hash = content_hash(&bytes);
    Ok((bytes, DiskState { stamp, hash }))
}

pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// How the file on disk compares with what the editor last read or wrote.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    /// Same stamp, or a new stamp but the same bytes.
    Unchanged(DiskState),
    /// The file is gone (deleted, or moved away).
    Missing,
    /// Different bytes, already read so the caller need not read again.
    Modified(Vec<u8>, DiskState),
}

/// Compare the file at `path` with `known`. A file that exists but cannot be
/// read (permissions, say) reports as unchanged: nothing useful can be done
/// with it, and it is better not to raise an alarm.
pub fn compare(path: &Path, known: &DiskState) -> Change {
    let stamp = Stamp::of(path);
    if stamp.is_none() {
        return Change::Missing;
    }
    if stamp == known.stamp {
        return Change::Unchanged(*known);
    }
    match read(path) {
        Ok((_, state)) if state.hash == known.hash => Change::Unchanged(state),
        Ok((bytes, state)) => Change::Modified(bytes, state),
        Err(_) => Change::Unchanged(*known),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::TempTree;

    /// A temporary directory holding `name` with `content`.
    fn file(name: &str, content: &str) -> (TempTree, std::path::PathBuf) {
        let tree = TempTree::new(&[]);
        tree.write(name, content);
        let path = tree.path().join(name);
        (tree, path)
    }

    #[test]
    fn unchanged_file() {
        let (_dir, path) = file("a.txt", "one");
        let (_, known) = read(&path).unwrap();
        assert_eq!(compare(&path, &known), Change::Unchanged(known));
    }

    #[test]
    fn new_stamp_with_same_bytes_is_not_a_change() {
        let (dir, path) = file("a.txt", "one");
        let (_, known) = read(&path).unwrap();
        // Rewriting identical content through a new file changes the inode.
        std::fs::remove_file(&path).unwrap();
        dir.write("a.txt", "one");
        match compare(&path, &known) {
            Change::Unchanged(state) => {
                assert_eq!(state.hash, known.hash);
                assert_ne!(state.stamp, known.stamp, "the stamp should be refreshed");
            }
            other => panic!("expected Unchanged, got {other:?}"),
        }
    }

    #[test]
    fn different_bytes_are_a_change() {
        let (dir, path) = file("a.txt", "one");
        let (_, known) = read(&path).unwrap();
        dir.write("a.txt", "two, longer");
        match compare(&path, &known) {
            Change::Modified(bytes, state) => {
                assert_eq!(bytes, b"two, longer");
                assert_eq!(state.hash, content_hash(b"two, longer"));
            }
            other => panic!("expected Modified, got {other:?}"),
        }
    }

    #[test]
    fn deleted_file_is_missing() {
        let (_dir, path) = file("a.txt", "one");
        let (_, known) = read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(compare(&path, &known), Change::Missing);
    }

    #[test]
    fn written_state_matches_a_later_read() {
        let (_dir, path) = file("a.txt", "saved");
        let written = DiskState::written(&path, b"saved");
        assert_eq!(compare(&path, &written), Change::Unchanged(written));
    }
}
