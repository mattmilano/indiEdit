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
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
