//! Go to File: open a file in the project (or the sidebar's folder) by typing
//! a few letters of its name or path, as Kate's Quick Open and BBEdit's
//! Open File by Name do.

use super::picker::Picker;
use crate::config::project;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The most files listed, so a huge folder cannot stall the editor.
const MAX_FILES: usize = 100_000;
/// The most shown at once.
const MAX_SHOWN: usize = 200;

/// The files in `root`, as paths from it: those Git knows of (tracked, or
/// new and not ignored) in a Git checkout, otherwise all but hidden ones;
/// less what the open project leaves out.
pub fn list_files(root: &Path) -> Vec<String> {
    let mut files = git_files(root).unwrap_or_else(|| walk(root));
    if let Some((project_root, exclusions)) = project::exclusions_for(root) {
        let base = project::normalize(root);
        files.retain(|f| {
            let full = base.join(f);
            !full.strip_prefix(&project_root).is_ok_and(|relative| exclusions.excludes(relative))
        });
    }
    files.sort();
    files.dedup();
    files
}

fn git_files(root: &Path) -> Option<Vec<String>> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "--cached", "--others", "--exclude-standard", "-z"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Some(
        text.split('\0')
            .filter(|f| !f.is_empty())
            // Tracked files since deleted, and submodules, are not files to open.
            .filter(|f| root.join(f).is_file())
            .take(MAX_FILES)
            .map(String::from)
            .collect(),
    )
}

fn walk(root: &Path) -> Vec<String> {
    walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.path().strip_prefix(root).ok().map(|p| p.to_string_lossy().to_string()))
        .take(MAX_FILES)
        .collect()
}

/// How well `query` matches `path` (higher is better), or none if its
/// letters do not all appear in it, in order. Letters at the start of the
/// file's name or of a word count most, then runs of letters together;
/// matching within the file name counts more than across folders, and
/// shorter paths win ties.
pub fn score(query: &str, path: &str) -> Option<i64> {
    let query: Vec<char> = query.chars().filter(|c| !c.is_whitespace() && *c != '/').flat_map(char::to_lowercase).collect();
    if query.is_empty() {
        return Some(0);
    }
    let chars: Vec<char> = path.chars().collect();
    let name_start = chars.iter().rposition(|c| *c == '/').map(|i| i + 1).unwrap_or(0);
    let length_penalty = chars.len() as i64 / 10;
    let in_name = best_alignment(&query, &chars[name_start..], 0).map(|s| {
        let name: String = chars[name_start..].iter().collect::<String>().to_lowercase();
        let typed: String = query.iter().collect();
        let whole = if name.starts_with(&typed) {
            25
        } else if name.contains(&typed) {
            12
        } else {
            0
        };
        s + 20 + whole
    });
    let anywhere = best_alignment(&query, &chars, name_start);
    in_name.max(anywhere).map(|s| s - length_penalty)
}

/// The best score of `query` laid over `text`, letter by letter in order;
/// `name_start` is where the file name begins (for its extra weight).
fn best_alignment(query: &[char], text: &[char], name_start: usize) -> Option<i64> {
    const NONE: i64 = i64::MIN / 4;
    let lower: Vec<char> = text.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let bonus = |i: usize| -> i64 {
        if i == name_start {
            return 12;
        }
        let Some(&before) = i.checked_sub(1).and_then(|b| text.get(b)) else { return 8 };
        let word_start = matches!(before, '_' | '-' | '.' | ' ') || (text[i].is_uppercase() && before.is_lowercase());
        if before == '/' {
            8
        } else if word_start {
            6
        } else {
            0
        }
    };
    // `previous[i]`: the best score with the letter before matched at i.
    let mut previous = vec![NONE; lower.len()];
    for (j, &wanted) in query.iter().enumerate() {
        let mut current = vec![NONE; lower.len()];
        let mut best_before = NONE;
        for i in 0..lower.len() {
            if lower[i] == wanted {
                let here = bonus(i) + 1;
                if j == 0 {
                    current[i] = here;
                } else {
                    let together = if i > 0 && previous[i - 1] > NONE { previous[i - 1] + 5 } else { NONE };
                    let best = best_before.max(together);
                    if best > NONE {
                        current[i] = best + here;
                    }
                }
            }
            best_before = best_before.max(previous[i]);
        }
        previous = current;
    }
    previous.into_iter().max().filter(|s| *s > NONE)
}

/// The indexes of `files` matching `query`, best first, at most `limit`.
pub fn rank(query: &str, files: &[String], limit: usize) -> Vec<usize> {
    let mut found: Vec<(i64, usize)> = files.iter().enumerate().filter_map(|(i, f)| score(query, f).map(|s| (s, i))).collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| files[a.1].cmp(&files[b.1])));
    found.truncate(limit);
    found.into_iter().map(|(_, i)| i).collect()
}

pub struct GoToFile {
    picker: Rc<Picker>,
    root: PathBuf,
    files: RefCell<Vec<String>>,
    /// Files to show first while nothing is typed (open and recent ones).
    first: Vec<String>,
    shown: RefCell<Vec<String>>,
    loaded: std::cell::Cell<bool>,
    on_open: Box<dyn Fn(PathBuf)>,
}

impl GoToFile {
    /// A Go to File window over `parent` for the files in `root`; `first`
    /// (open and recent files) come first before anything is typed.
    pub fn new(
        parent: &impl IsA<gtk4::Window>,
        root: &Path,
        first: &[PathBuf],
        on_open: impl Fn(PathBuf) + 'static,
    ) -> Rc<Self> {
        let folder = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let picker = Picker::new(parent, "Go to File", &format!("File in {}", folder));
        let first = first
            .iter()
            .filter_map(|p| p.strip_prefix(root).ok().map(|r| r.to_string_lossy().to_string()))
            .collect();
        let finder = Rc::new(GoToFile {
            picker: picker.clone(),
            root: root.to_path_buf(),
            files: RefCell::new(Vec::new()),
            first,
            shown: RefCell::new(Vec::new()),
            loaded: std::cell::Cell::new(false),
            on_open: Box::new(on_open),
        });
        let weak = Rc::downgrade(&finder);
        picker.connect_query(move |text| {
            if let Some(finder) = weak.upgrade() {
                finder.filter(text);
            }
        });
        let weak = Rc::downgrade(&finder);
        picker.connect_choose(move |index| {
            if let Some(finder) = weak.upgrade() {
                finder.open(index);
            }
        });
        picker.keep_alive(finder.clone());
        picker.set_status("Listing files\u{2026}");
        let weak = Rc::downgrade(&finder);
        let root = root.to_path_buf();
        glib::MainContext::default().spawn_local(async move {
            let files = gio::spawn_blocking(move || list_files(&root)).await.unwrap_or_default();
            let Some(finder) = weak.upgrade() else { return };
            finder.files.replace(files);
            finder.loaded.set(true);
            finder.filter(&finder.picker.query());
        });
        finder
    }

    pub fn present(&self) {
        self.picker.present();
    }

    /// Show the files matching `query`.
    pub fn filter(&self, query: &str) {
        let files = self.files.borrow();
        let shown: Vec<String> = if query.trim().is_empty() {
            let known: std::collections::HashSet<&String> = files.iter().collect();
            let first = self.first.iter().filter(|f| known.contains(f) || !self.loaded.get());
            let rest = files.iter().filter(|f| !self.first.contains(f));
            first.chain(rest).take(MAX_SHOWN).cloned().collect()
        } else {
            rank(query, &files, MAX_SHOWN).into_iter().map(|i| files[i].clone()).collect()
        };
        let rows = shown.iter().map(|f| row(f).upcast()).collect();
        let total = files.len();
        drop(files);
        if self.loaded.get() {
            self.picker.set_status(&match (query.trim().is_empty(), shown.len()) {
                (_, 0) if total == 0 => "No files here".to_string(),
                (_, 0) => "No file matches".to_string(),
                (true, _) => format!("{} files", total),
                (false, n) if n >= MAX_SHOWN => format!("The best {} matches", n),
                (false, 1) => "1 match".to_string(),
                (false, n) => format!("{} matches", n),
            });
        }
        self.shown.replace(shown);
        self.picker.set_rows(rows, Some(0));
    }

    fn open(&self, index: usize) {
        let Some(file) = self.shown.borrow().get(index).cloned() else { return };
        self.picker.close();
        (self.on_open)(self.root.join(file));
    }

    #[cfg(test)]
    pub fn loaded(&self) -> bool {
        self.loaded.get()
    }

    #[cfg(test)]
    pub fn rows(&self) -> Vec<String> {
        self.shown.borrow().clone()
    }

    /// Type `query` (filtering now, not after the search field's pause).
    #[cfg(test)]
    pub fn set_query(&self, query: &str) {
        self.picker.set_query(query);
        self.filter(query);
    }

    #[cfg(test)]
    pub fn choose(&self, index: usize) {
        self.open(index);
    }

    #[cfg(test)]
    pub fn status(&self) -> String {
        self.picker.status()
    }
}

fn row(file: &str) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    row.set_margin_start(6);
    row.set_margin_end(6);
    row.set_margin_top(4);
    row.set_margin_bottom(4);
    let icon = gtk4::Image::from_icon_name("text-x-generic-symbolic");
    icon.set_pixel_size(16);
    row.append(&icon);
    let (folder, name) = match file.rsplit_once('/') {
        Some((folder, name)) => (folder, name),
        None => ("", file),
    };
    let label = gtk4::Label::new(None);
    label.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(name)));
    label.set_xalign(0.0);
    row.append(&label);
    let place = gtk4::Label::new(Some(folder));
    place.add_css_class("dim-label");
    place.set_xalign(0.0);
    place.set_hexpand(true);
    place.set_ellipsize(pango::EllipsizeMode::Start);
    row.append(&place);
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    fn best(query: &str, files: &[&str]) -> Vec<String> {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        rank(query, &files, 10).into_iter().map(|i| files[i].clone()).collect()
    }

    #[test]
    fn ranking() {
        // The file's own name, whole, beats the letters scattered.
        assert_eq!(best("view", &["src/ui/preview.rs", "docs/overview.md", "src/editor/view.rs"])[0], "src/editor/view.rs");
        // Word starts in the name: main_window for "mw", snippet_view for "sv".
        assert_eq!(best("mw", &["src/main.rs", "src/ui/main_window.rs", "make/whatever.txt"])[0], "src/ui/main_window.rs");
        assert_eq!(best("sv", &["src/editor/view.rs", "src/editor/snippet_view.rs", "src/ui/search.rs"])[0], "src/editor/snippet_view.rs");
        assert_eq!(best("SpellView", &["src/spellView.ts", "src/spell/view.ts"])[0], "src/spellView.ts");
        // Folders count too, when the name alone does not match.
        assert_eq!(best("ui/tabs", &["src/editor/tabs.rs", "src/ui/tabs.rs"])[0], "src/ui/tabs.rs");
        assert_eq!(best("edmod", &["src/editor/mod.rs", "src/ui/mod.rs"]), ["src/editor/mod.rs"]);
        // Letters out of order, or missing, do not match.
        assert!(best("zz", &["src/main.rs"]).is_empty());
        assert!(best("nmai", &["src/main.rs"]).is_empty());
        assert_eq!(score("", "anything"), Some(0));
        // Shorter wins a tie.
        assert_eq!(best("readme", &["docs/old/README.md", "README.md"])[0], "README.md");
    }

    #[test]
    fn listing() {
        let dir = std::env::temp_dir().join(format!("indiedit-gotofile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for f in ["src/main.rs", "src/lib.rs", ".hidden/x", "target/debug/out", "notes.txt"] {
            let path = dir.join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        // Not a Git checkout: everything but hidden files.
        assert_eq!(list_files(&dir), ["notes.txt", "src/lib.rs", "src/main.rs", "target/debug/out"]);
        // A project leaving out target.
        let mut project = crate::config::Project::create(&dir, "t");
        project.exclude = vec!["target".into()];
        project::register(&project);
        assert_eq!(list_files(&dir), ["notes.txt", "src/lib.rs", "src/main.rs"]);
        assert_eq!(list_files(&dir.join("src")), ["lib.rs", "main.rs"]);
        project::unregister(&project.root());
        // A Git checkout: what Git ignores is left out.
        let git = |args: &[&str]| std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().is_ok_and(|o| o.status.success());
        if git(&["init", "-q"]) {
            std::fs::write(dir.join(".gitignore"), "target/\n").unwrap();
            // Git decides: hidden files it is not told to ignore are listed.
            assert_eq!(list_files(&dir), [".gitignore", ".hidden/x", "notes.txt", "src/lib.rs", "src/main.rs"]);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
