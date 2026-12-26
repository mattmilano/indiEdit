//! Helpers shared by the UI tests.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A throwaway directory tree, removed when dropped.
pub(crate) struct TempTree {
    root: PathBuf,
}

impl TempTree {
    /// Create a fresh directory containing the given (empty) files. Paths are
    /// relative and may include subdirectories, which are created as needed.
    pub(crate) fn new(files: &[&str]) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "indiedit-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create temp dir");

        let tree = Self { root };
        for file in files {
            tree.write(file, "");
        }
        tree
    }

    pub(crate) fn path(&self) -> &Path {
        &self.root
    }

    /// Write `content` to the relative path `rel`, creating parent directories.
    pub(crate) fn write(&self, rel: &str, content: &str) {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dirs");
        }
        std::fs::write(path, content).expect("write test file");
    }

    /// Write a program (a script) to the relative path `rel`.
    pub(crate) fn write_program(&self, rel: &str, script: &str) {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).expect("create parent dirs");
        write_program(&path, script);
    }
}

/// Write a program (a script). Another process does, as a file can't be run
/// ("Text file busy") while it is open for writing, and a program another
/// test starts just then has open, for a moment, all that this one has.
pub(crate) fn write_program(path: &Path, script: &str) {
    use std::io::Write;
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "rm -f -- \"$1\" && cat > \"$1\" && chmod 755 -- \"$1\"", "sh"]).arg(path);
    let mut child = command.stdin(std::process::Stdio::piped()).spawn().expect("start sh");
    child.stdin.take().unwrap().write_all(script.as_bytes()).expect("write test program");
    assert!(child.wait().unwrap().success(), "could not write {}", path.display());
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
