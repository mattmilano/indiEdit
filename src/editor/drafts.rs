//! Unsaved work kept safe. While a document has changes not saved (an
//! untitled one, say), a copy of it is kept in indiEdit's configuration
//! folder, written as typing goes on; it is gone once the document is saved,
//! or closed with the user's say (Save or Don't Save). A copy left behind
//! means indiEdit ended without asking (a crash, a power cut, being killed),
//! and the next start gives the document back with its changes.

#[cfg(not(test))]
use crate::config::Settings;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub id: String,
    /// The file it is of, if it has been saved before.
    pub path: Option<PathBuf>,
    /// Its language (GtkSourceView's id), if it has one.
    pub language: Option<String>,
    pub text: String,
    /// Where the cursor was (a character offset).
    pub cursor: i32,
    /// When it was written (seconds since 1970), to give them back in order.
    pub written: u64,
    /// The hash of the file the changes were made to (see `disk`), so a file
    /// changed by another program since (a `git pull` before the restart)
    /// is noticed rather than silently reverted. None for drafts from
    /// before this was kept, and for untitled documents.
    #[serde(default)]
    pub base: Option<u64>,
}

/// Where drafts are kept.
pub fn folder() -> PathBuf {
    // Tests' drafts never reach the user's own folder.
    #[cfg(test)]
    return std::env::temp_dir().join(format!("indiedit-test-drafts-{}", std::process::id()));
    #[cfg(not(test))]
    Settings::config_dir().join("drafts")
}

/// In tests, drafts are kept only while a test asks for them, so the
/// documents other tests leave unsaved come back in none of theirs.
#[cfg(test)]
pub static TESTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether drafts are kept (always, but in tests).
pub fn keeping() -> bool {
    #[cfg(test)]
    return TESTING.load(Ordering::Relaxed);
    #[cfg(not(test))]
    true
}

/// A name for a new draft, not that of another.
pub fn new_id() -> String {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    format!("{}-{}-{}", now.as_secs(), std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed))
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn file_of(id: &str) -> PathBuf {
    folder().join(format!("{id}.json"))
}

/// Keep `draft`, readable by the user alone, replacing the one before
/// whole: written beside it, then put in its place.
pub fn save(draft: &Draft) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if !keeping() {
        return Ok(());
    }
    std::fs::create_dir_all(folder())?;
    let path = file_of(&draft.id);
    let part = path.with_extension("json.part");
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&part)?;
    file.write_all(serde_json::to_string(draft)?.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&part, &path)
}

/// Let the draft `id` go (its document was saved, or closed).
pub fn remove(id: &str) {
    let _ = std::fs::remove_file(file_of(id));
}

/// The drafts left behind, oldest first.
pub fn load_all() -> Vec<Draft> {
    if !keeping() {
        return Vec::new();
    }
    load_from(&folder())
}

fn load_from(folder: &Path) -> Vec<Draft> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut drafts: Vec<Draft> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|text| serde_json::from_str(&text).ok())
        .collect();
    drafts.sort_by(|a, b| (a.written, &a.id).cmp(&(b.written, &b.id)));
    drafts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_are_kept_and_given_back_in_order() {
        let dir = std::env::temp_dir().join(format!("indiedit-drafts-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let draft = |id: &str, written: u64| Draft {
            id: id.to_string(),
            path: None,
            language: Some("markdown".into()),
            text: format!("text of {id}"),
            cursor: 3,
            written,
            base: None,
        };
        for d in [draft("b", 20), draft("a", 10)] {
            std::fs::write(dir.join(format!("{}.json", d.id)), serde_json::to_string(&d).unwrap()).unwrap();
        }
        // Half written, or not a draft: passed over.
        std::fs::write(dir.join("c.json.part"), "{").unwrap();
        std::fs::write(dir.join("d.json"), "not json").unwrap();
        let loaded = load_from(&dir);
        assert_eq!(loaded, vec![draft("a", 10), draft("b", 20)]);
        assert_ne!(new_id(), new_id());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
