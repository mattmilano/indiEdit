//! Git: how a document differs from the last commit, who last changed each
//! line, and which files in a checkout are changed. Uses the `git` program,
//! as Kate and Geany's plugins do; every command here blocks, so callers run
//! them off the main thread.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

// ------------------------------------------------------------- the diff --

/// What happened to some lines since the last commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    /// Lines were removed just before `start`.
    Deleted,
}

/// A run of changed lines: `count` lines from `start` (counting from 0) in
/// the current text took the place of `old` in the committed one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub start: usize,
    pub count: usize,
    pub old: Vec<String>,
}

impl Hunk {
    pub fn kind(&self) -> ChangeKind {
        match (self.old.is_empty(), self.count) {
            (true, _) => ChangeKind::Added,
            (false, 0) => ChangeKind::Deleted,
            (false, _) => ChangeKind::Modified,
        }
    }

    /// Whether line `line` belongs to it (a deletion belongs to the line
    /// after it, where its mark is).
    pub fn contains(&self, line: usize) -> bool {
        match self.count {
            0 => line == self.start,
            n => (self.start..self.start + n).contains(&line),
        }
    }
}

/// The most the diff keeps of its search to retrace (entries of 4 bytes:
/// 16 MiB), beyond which the middle of the text is called one change. It
/// grows with the square of the number of edits, so this allows about 2,000
/// changed lines; texts that differ more than that differ throughout.
const MOST_TRACE_ENTRIES: usize = 4 << 20;

/// The changes that turn `old` into `new`, line by line, in order.
pub fn hunks<'a>(old: &'a str, new: &'a str) -> Vec<Hunk> {
    let a: Vec<&str> = old.split('\n').collect();
    let b: Vec<&str> = new.split('\n').collect();
    // Compare numbers rather than strings.
    let mut table: HashMap<&str, u32> = HashMap::new();
    let mut intern = |line: &'a str| -> u32 {
        let next = table.len() as u32;
        *table.entry(line).or_insert(next)
    };
    let a_ids: Vec<u32> = a.iter().map(|l| intern(l)).collect();
    let b_ids: Vec<u32> = b.iter().map(|l| intern(l)).collect();

    // The unchanged start and end cost nothing to set aside.
    let mut prefix = 0;
    while prefix < a_ids.len() && prefix < b_ids.len() && a_ids[prefix] == b_ids[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < a_ids.len() - prefix
        && suffix < b_ids.len() - prefix
        && a_ids[a_ids.len() - 1 - suffix] == b_ids[b_ids.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let a_mid = &a_ids[prefix..a_ids.len() - suffix];
    let b_mid = &b_ids[prefix..b_ids.len() - suffix];

    // Pairs of (old line, new line) that stay the same, in the middle.
    let kept = match myers(a_mid, b_mid) {
        Some(kept) => kept,
        None => Vec::new(),
    };

    // Between kept pairs lie the changes.
    let mut result = Vec::new();
    let (mut i, mut j) = (0, 0);
    for &(ki, kj) in kept.iter().chain(std::iter::once(&(a_mid.len(), b_mid.len()))) {
        if ki > i || kj > j {
            result.push(Hunk {
                start: prefix + j,
                count: kj - j,
                old: a[prefix + i..prefix + ki].iter().map(|s| s.to_string()).collect(),
            });
        }
        i = ki + 1;
        j = kj + 1;
    }
    result
}

/// The lines `a` and `b` have in common, as index pairs, by Myers' diff;
/// `None` if retracing it would take more than `MOST_TRACE_ENTRIES`.
fn myers(a: &[u32], b: &[u32]) -> Option<Vec<(usize, usize)>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    if max == 0 {
        return Some(Vec::new());
    }
    // Step d reaches diagonals -d..=d and looks one beyond; no more steps
    // than the budget allows are taken, so the frontier needs no more room.
    let most_steps = (MOST_TRACE_ENTRIES as f64).sqrt() as usize;
    let offset = max.min(most_steps) as isize + 1;
    let mut v = vec![0isize; 2 * offset as usize + 1];
    // Each step keeps only the diagonals it can reach (-d-1..=d+1), not the
    // whole frontier: retracing reads no others.
    let mut trace: Vec<Vec<u32>> = Vec::new();
    let mut kept_entries = 0;
    let mut found = false;
    for d in 0..=max as isize {
        let reach = (offset - d - 1) as usize..=(offset + d + 1) as usize;
        kept_entries += reach.clone().count();
        if kept_entries > MOST_TRACE_ENTRIES || d + 1 >= offset && (d as usize) < max {
            return None;
        }
        trace.push(v[reach].iter().map(|&x| x as u32).collect());
        let mut k = -d;
        while k <= d {
            let index = (k + offset) as usize;
            let mut x = if k == -d || (k != d && v[index - 1] < v[index + 1]) { v[index + 1] } else { v[index - 1] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[index] = x;
            if x >= n && y >= m {
                found = true;
                break;
            }
            k += 2;
        }
        if found {
            break;
        }
    }
    if !found {
        return None;
    }
    // Walk back through the saved frontiers to recover the common lines.
    let mut kept = Vec::new();
    let (mut x, mut y) = (n, m);
    for (d, v) in trace.iter().enumerate().rev() {
        let d = d as isize;
        // Step d's slice starts at diagonal -d-1.
        let at = |k: isize| v[(k + d + 1) as usize] as isize;
        let k = x - y;
        let previous_k = if k == -d || (k != d && at(k - 1) < at(k + 1)) { k + 1 } else { k - 1 };
        let previous_x = at(previous_k);
        let previous_y = previous_x - previous_k;
        while x > previous_x && y > previous_y {
            x -= 1;
            y -= 1;
            kept.push((x as usize, y as usize));
        }
        if d > 0 {
            x = previous_x;
            y = previous_y;
        }
    }
    kept.reverse();
    Some(kept)
}

/// The smallest change from `before` to `after`: the character range of
/// `before` to replace, and its replacement.
pub fn minimal_edit(before: &str, after: &str) -> (usize, usize, String) {
    let b: Vec<char> = before.chars().collect();
    let a: Vec<char> = after.chars().collect();
    let mut start = 0;
    while start < b.len() && start < a.len() && b[start] == a[start] {
        start += 1;
    }
    let mut end = 0;
    while end < b.len() - start && end < a.len() - start && b[b.len() - 1 - end] == a[a.len() - 1 - end] {
        end += 1;
    }
    (start, b.len() - end, a[start..a.len() - end].iter().collect())
}

/// `text` with `hunk` put back as it was committed.
pub fn reverted(text: &str, hunk: &Hunk) -> String {
    let mut lines: Vec<&str> = text.split('\n').collect();
    let end = (hunk.start + hunk.count).min(lines.len());
    let start = hunk.start.min(end);
    lines.splice(start..end, hunk.old.iter().map(String::as_str));
    lines.join("\n")
}

// ---------------------------------------------------------------- blame --

/// Who last changed a line, and when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameLine {
    /// The commit's id, in full; all zeros for a line not yet committed.
    pub commit: String,
    pub author: String,
    /// Seconds since 1970.
    pub time: i64,
    pub summary: String,
}

impl BlameLine {
    pub fn committed(&self) -> bool {
        !self.commit.bytes().all(|b| b == b'0')
    }

    /// "a1b2c3d Matt Milano 2024-05-01", for the blame column.
    pub fn label(&self) -> String {
        if !self.committed() {
            return "Not committed yet".to_string();
        }
        let date = chrono::DateTime::from_timestamp(self.time, 0)
            .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        let author: String = self.author.chars().take(16).collect();
        format!("{} {} {}", &self.commit[..7.min(self.commit.len())], author, date)
    }
}

/// The lines of `git blame --porcelain` output, in order.
pub fn parse_blame(porcelain: &str) -> Vec<BlameLine> {
    let mut commits: HashMap<String, BlameLine> = HashMap::new();
    let mut lines = Vec::new();
    let mut current: Option<String> = None;
    for line in porcelain.lines() {
        if let Some(_content) = line.strip_prefix('\t') {
            if let Some(commit) = current.take() {
                let info = commits.get(&commit).cloned().unwrap_or(BlameLine {
                    commit: commit.clone(),
                    author: String::new(),
                    time: 0,
                    summary: String::new(),
                });
                lines.push(info);
            }
            continue;
        }
        let mut words = line.splitn(2, ' ');
        let (key, value) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        if key.len() == 40 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
            commits.entry(key.to_string()).or_insert_with(|| BlameLine {
                commit: key.to_string(),
                author: String::new(),
                time: 0,
                summary: String::new(),
            });
            current = Some(key.to_string());
            continue;
        }
        let Some(commit) = current.as_ref().and_then(|c| commits.get_mut(c)) else { continue };
        match key {
            "author" => commit.author = value.to_string(),
            "author-time" => commit.time = value.parse().unwrap_or(0),
            "summary" => commit.summary = value.to_string(),
            _ => {}
        }
    }
    lines
}

// --------------------------------------------------------------- status --

/// A file's state in a checkout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileStatus {
    Ignored,
    Untracked,
    Added,
    Modified,
    Deleted,
    Conflicted,
}

impl FileStatus {
    /// The letter shown beside a file, as in `git status --short`.
    pub fn letter(self) -> &'static str {
        match self {
            FileStatus::Ignored => "",
            FileStatus::Untracked => "U",
            FileStatus::Added => "A",
            FileStatus::Modified => "M",
            FileStatus::Deleted => "D",
            FileStatus::Conflicted => "!",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            FileStatus::Ignored => "git-ignored",
            FileStatus::Untracked | FileStatus::Added => "git-added",
            FileStatus::Modified | FileStatus::Deleted => "git-modified",
            FileStatus::Conflicted => "git-conflicted",
        }
    }
}

/// What `git status` says about a checkout's files, with ways to ask
/// about any file or folder in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub root: PathBuf,
    /// Files (and, for untracked or ignored folders, folders) by path.
    entries: HashMap<PathBuf, FileStatus>,
    /// Folders holding changed files, with the most notable change.
    folders: HashMap<PathBuf, FileStatus>,
}

impl Status {
    /// Read `git status --porcelain=v1 -z --ignored` output for the
    /// checkout at `root`.
    pub fn parse(root: &Path, output: &str) -> Status {
        let mut status = Status { root: root.to_path_buf(), ..Default::default() };
        let mut fields = output.split('\0');
        while let Some(entry) = fields.next() {
            if entry.len() < 4 {
                continue;
            }
            let (code, path) = (&entry[..2], &entry[3..]);
            // A rename or copy is followed by its old name.
            if code.starts_with('R') || code.starts_with('C') {
                fields.next();
            }
            let kind = match code {
                "??" => FileStatus::Untracked,
                "!!" => FileStatus::Ignored,
                "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU" => FileStatus::Conflicted,
                c if c.starts_with('A') => FileStatus::Added,
                c if c.contains('D') => FileStatus::Deleted,
                _ => FileStatus::Modified,
            };
            let full = root.join(path.trim_end_matches('/'));
            if kind != FileStatus::Ignored {
                for folder in full.ancestors().skip(1).take_while(|f| f.starts_with(root) && *f != root) {
                    let best = status.folders.entry(folder.to_path_buf()).or_insert(kind);
                    *best = (*best).max(kind);
                }
            }
            status.entries.insert(full, kind);
        }
        status
    }

    /// The state of `path`: its own, or that of an untracked or ignored
    /// folder it is in, or for a folder, the most notable of its files'.
    pub fn of(&self, path: &Path) -> Option<FileStatus> {
        if let Some(status) = self.entries.get(path) {
            return Some(*status);
        }
        if let Some(status) = self.folders.get(path) {
            return Some(*status);
        }
        path.ancestors()
            .skip(1)
            .take_while(|a| a.starts_with(&self.root))
            .find_map(|a| self.entries.get(a).copied().filter(|s| matches!(s, FileStatus::Untracked | FileStatus::Ignored)))
    }
}

// -------------------------------------------------------------- running --

/// Settings that keep git from running anything a repository asks it to.
///
/// A folder from a download or an archive can carry its own `.git/config`
/// (or be, or hold, a bare repository), and git runs programs named there:
/// `core.fsmonitor` on `status`, filter drivers when it hashes a file,
/// `textconv` on `blame` and `show`, `gpg.program` for `log.showSignature`,
/// and, for a partial clone missing an object, a fetch through
/// `core.sshCommand`, `uploadpack` or the `ext::` transport. indiEdit runs
/// git as soon as a folder or file is opened, so none of that may happen.
/// Settings given with `-c` outrank the repository's own (and reach any git
/// these start). Filter drivers have names the repository chooses, so
/// those are found and switched off one by one (see [`git`]).
const HARDENING: &[&str] = &[
    "-c", "core.fsmonitor=false",
    "-c", "core.hooksPath=/dev/null",
    // A folder that is itself a bare repository (as can be committed
    // inside another) is used only when named.
    "-c", "safe.bareRepository=explicit",
    "-c", "diff.external=",
    "-c", "log.showSignature=false",
    // No fetching of missing objects, by any transport: the repository's
    // own protocol.<name>.allow would outrank protocol.allow alone.
    "-c", "protocol.allow=never",
    "-c", "protocol.file.allow=never",
    "-c", "protocol.ssh.allow=never",
    "-c", "protocol.git.allow=never",
    "-c", "protocol.http.allow=never",
    "-c", "protocol.https.allow=never",
    "-c", "protocol.ftp.allow=never",
    "-c", "protocol.ftps.allow=never",
    "-c", "protocol.ext.allow=never",
    "-c", "protocol.fd.allow=never",
];

/// Git in `dir`, with [`HARDENING`] and the repository's filter drivers
/// switched off.
fn git(dir: &Path) -> Command {
    let mut command = base_git(dir);
    for name in filter_drivers(dir) {
        for (key, value) in [("clean", ""), ("smudge", ""), ("process", ""), ("required", "false")] {
            command.arg("-c").arg(format!("filter.{name}.{key}={value}"));
        }
    }
    command
}

/// Git in `dir` with [`HARDENING`], before filter drivers are dealt with.
fn base_git(dir: &Path) -> Command {
    // Leave the index alone for other programs (as editors do); never fetch
    // a missing object, nor ask for a password.
    let env = [("GIT_OPTIONAL_LOCKS", "0"), ("GIT_NO_LAZY_FETCH", "1"), ("GIT_TERMINAL_PROMPT", "0")];
    // This computer's Git, also in a Flatpak, which has none.
    let mut command = crate::execution::host::command("git", dir, &env.map(|(name, value)| (name.into(), value.into())));
    command
        // Keep file names as they are.
        .args(["-c", "core.quotepath=false"])
        .args(HARDENING)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// The names of the filter drivers configured for the repository at `dir`
/// (`x` for `filter.x.clean`). Reading the configuration runs nothing.
fn filter_drivers(dir: &Path) -> Vec<String> {
    let mut command = base_git(dir);
    command.args(["config", "--null", "--name-only", "--get-regexp", r"^filter\."]);
    let Some(out) = output(command) else { return Vec::new() };
    let mut names: Vec<String> = String::from_utf8_lossy(&out)
        .split('\0')
        // filter.<name>.<key>, where the name may itself hold dots.
        .filter_map(|key| key.strip_prefix("filter.")?.rsplit_once('.').map(|(name, _)| name.to_string()))
        .filter(|name| !name.is_empty())
        .collect();
    names.sort();
    names.dedup();
    names
}

fn output(mut command: Command) -> Option<Vec<u8>> {
    let output = command.output().ok()?;
    output.status.success().then_some(output.stdout)
}

/// The folder `path` is in, or `path` itself if it is a folder.
fn folder_of(path: &Path) -> &Path {
    if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    }
}

/// The top folder of the checkout `path` is in, if it is in one.
pub fn repo_root(path: &Path) -> Option<PathBuf> {
    let mut command = git(folder_of(path));
    command.args(["rev-parse", "--show-toplevel"]);
    let out = String::from_utf8(output(command)?).ok()?;
    Some(PathBuf::from(out.trim_end_matches(['\n', '\r'])))
}

/// The file as it was in the last commit: `Ok(None)` if it was not in it
/// (a new file), `Err` if it is not in a checkout at all.
pub fn committed_version(path: &Path) -> Result<Option<Vec<u8>>, ()> {
    let dir = folder_of(path);
    let name = path.file_name().ok_or(())?.to_string_lossy().to_string();
    repo_root(path).ok_or(())?;
    let mut command = git(dir);
    command.args(["show", "--no-textconv", &format!("HEAD:./{}", name)]);
    Ok(output(command))
}

/// Who last changed each line of `contents` (the file as it is now in the
/// editor, saved or not).
pub fn blame(path: &Path, contents: &str) -> Option<Vec<BlameLine>> {
    use std::io::Write;
    let name = path.file_name()?.to_string_lossy().to_string();
    let mut command = git(folder_of(path));
    command
        .args(["blame", "--no-textconv", "--porcelain", "--contents", "-", "--", &name])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut child = command.spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    let text = contents.to_string();
    // Write from another thread, so a full pipe cannot stall both sides.
    let writer = std::thread::spawn(move || stdin.write_all(text.as_bytes()));
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    out.status.success().then(|| parse_blame(&String::from_utf8_lossy(&out.stdout)))
}

/// The status of every file in the checkout at `root`.
pub fn status(root: &Path) -> Option<Status> {
    let mut command = git(root);
    // Not into submodules: each would be another repository, with its own
    // configuration, that the filter drivers found here don't cover.
    command.args(["status", "--porcelain=v1", "-z", "--ignored", "--untracked-files=normal", "--ignore-submodules=all"]);
    let out = String::from_utf8_lossy(&output(command)?).to_string();
    Some(Status::parse(root, &out))
}

/// The branch checked out at `root` (or the commit, when none is).
pub fn branch(root: &Path) -> Option<String> {
    let mut command = git(root);
    command.args(["symbolic-ref", "--short", "-q", "HEAD"]);
    if let Some(name) = output(command).and_then(|o| String::from_utf8(o).ok()) {
        let name = name.trim().to_string();
        if !name.is_empty() {
            return Some(name);
        }
    }
    let mut command = git(root);
    command.args(["rev-parse", "--short", "HEAD"]);
    output(command).and_then(|o| String::from_utf8(o).ok()).map(|s| format!("({})", s.trim()))
}

/// `git show` of `commit`: its message and changes, as a patch.
pub fn show_commit(root: &Path, commit: &str) -> Option<String> {
    let mut command = git(root);
    command.args(["show", "--no-textconv", "--no-ext-diff", "--no-show-signature", "--stat", "--patch", commit, "--"]);
    output(command).map(|o| String::from_utf8_lossy(&o).to_string())
}

/// The files of the checkout at `root`, tracked or not (but not ignored),
/// NUL-separated, as `git ls-files` gives them.
pub fn list_files(root: &Path) -> Option<Vec<u8>> {
    let mut command = git(root);
    command.args(["ls-files", "--cached", "--others", "--exclude-standard", "-z"]);
    output(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(old: &str, new: &str) -> Vec<(usize, usize, ChangeKind, Vec<String>)> {
        hunks(old, new).into_iter().map(|h| (h.start, h.count, h.kind(), h.old)).collect()
    }

    #[test]
    fn changes_line_by_line() {
        let old = "a\nb\nc\nd\ne\n";
        assert!(hunks(old, old).is_empty());
        // Added, changed, and removed lines.
        assert_eq!(kinds(old, "a\nnew\nb\nc\nd\ne\n"), [(1, 1, ChangeKind::Added, vec![])]);
        assert_eq!(kinds(old, "a\nB\nc\nd\ne\n"), [(1, 1, ChangeKind::Modified, vec!["b".into()])]);
        assert_eq!(kinds(old, "a\nd\ne\n"), [(1, 0, ChangeKind::Deleted, vec!["b".into(), "c".into()])]);
        // Several at once.
        assert_eq!(
            kinds(old, "x\na\nc\nD\ne\n"),
            [
                (0, 1, ChangeKind::Added, vec![]),
                (2, 0, ChangeKind::Deleted, vec!["b".into()]),
                (3, 1, ChangeKind::Modified, vec!["d".into()]),
            ]
        );
        // Lines added at the end, and the last line removed.
        assert_eq!(kinds("a\n", "a\nb\n"), [(1, 1, ChangeKind::Added, vec![])]);
        assert_eq!(kinds("a\nb\n", "a\n"), [(1, 0, ChangeKind::Deleted, vec!["b".into()])]);
    }

    #[test]
    fn large_texts_with_few_changes_stay_exact() {
        let old: String = (0..50_000).map(|i| format!("line {}\n", i)).collect();
        let new = old.replacen("line 25000\n", "changed\n", 1).replacen("line 40000\n", "", 1);
        let found = kinds(&old, &new);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].0, found[0].2), (25000, ChangeKind::Modified));
        assert_eq!((found[1].0, found[1].2), (40000, ChangeKind::Deleted), "marked on the line after");
    }

    /// On many small random texts, the changes turn the old text into the
    /// new one, and keep as many lines as could be kept (the longest common
    /// subsequence): the diff is right and minimal.
    #[test]
    fn diffs_are_exact_and_minimal() {
        let mut seed = 0x2545_f491_u64;
        let mut next = |bound: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % bound
        };
        for _ in 0..400 {
            let mut text = || -> Vec<String> { (0..next(25)).map(|_| ["a", "b", "c", "d"][next(4) as usize].to_string()).collect() };
            let (old, new) = (text(), text());
            let (old_text, new_text) = (old.join("\n"), new.join("\n"));
            let changes = hunks(&old_text, &new_text);
            // Undo every change, last first: back to the old text.
            let mut undone = new_text.clone();
            for hunk in changes.iter().rev() {
                undone = reverted(&undone, hunk);
            }
            assert_eq!(undone, old_text, "{old:?} -> {new:?}");
            // Lines kept = lines not in any change, against the best possible.
            let a: Vec<&str> = old_text.split('\n').collect();
            let b: Vec<&str> = new_text.split('\n').collect();
            let mut best = vec![vec![0usize; b.len() + 1]; a.len() + 1];
            for i in (0..a.len()).rev() {
                for j in (0..b.len()).rev() {
                    best[i][j] = if a[i] == b[j] { best[i + 1][j + 1] + 1 } else { best[i + 1][j].max(best[i][j + 1]) };
                }
            }
            let kept = b.len() - changes.iter().map(|h| h.count).sum::<usize>();
            assert_eq!(kept, best[0][0], "{old:?} -> {new:?}: not minimal");
        }
    }

    /// The review's case: 2,000 lines, every one changed. Its memory is
    /// measured in a child process (its peak resident size), where it was
    /// 246 MiB before the budget.
    #[test]
    fn a_diff_of_every_line_stays_small() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "editor::git::tests::diff_memory_child", "--nocapture", "--test-threads=1"])
            .env("INDIEDIT_DIFF_MEMORY", "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let field = |name: &str| -> u64 {
            let at = text.find(name).unwrap_or_else(|| panic!("no {name} in {text}"));
            text[at + name.len()..].split_whitespace().next().unwrap().parse().unwrap()
        };
        let (growth, ms) = (field("grew_kib="), field("ms="));
        eprintln!("2,000 changed lines: {ms} ms, peak memory grew {} KiB", growth);
        assert!(growth < 48 * 1024, "the diff took {} MiB", growth / 1024);
        assert_eq!(field("hunks="), 1, "every line changed: one change");
        assert_eq!(field("same_hunks="), 0, "identical texts: no change");
        assert_eq!(field("one_hunks="), 1, "one line changed: one change");
    }

    /// The child's half of [`a_diff_of_every_line_stays_small`].
    #[test]
    fn diff_memory_child() {
        if std::env::var("INDIEDIT_DIFF_MEMORY").is_err() {
            return;
        }
        let peak = || {
            let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
            unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
            usage.ru_maxrss as u64
        };
        let old: String = (0..2000).map(|i| format!("let a{i} = 1;\n")).collect();
        let new = old.replace("= 1;", "= 2;");
        let one = old.replacen("let a1000 = 1;", "let a1000 = 3;", 1);
        let before = peak();
        let started = std::time::Instant::now();
        let changed = hunks(&old, &new);
        let ms = started.elapsed().as_millis();
        let grew = peak() - before;
        println!(
            "grew_kib={grew} ms={ms} hunks={} same_hunks={} one_hunks={}",
            changed.len(),
            hunks(&old, &old).len(),
            hunks(&old, &one).len()
        );
    }

    #[test]
    fn reverting_a_change() {
        let old = "a\nb\nc\n";
        let new = "a\nB\nc\nextra\n";
        let changes = hunks(old, new);
        assert_eq!(reverted(new, &changes[0]), "a\nb\nc\nextra\n");
        assert_eq!(reverted(new, &changes[1]), "a\nB\nc\n");
        let deleted = hunks("a\nb\nc\n", "a\nc\n");
        assert_eq!(reverted("a\nc\n", &deleted[0]), "a\nb\nc\n");
        assert!(deleted[0].contains(1) && !deleted[0].contains(0));
        assert_eq!(minimal_edit("a\nB\nc\n", "a\nb\nc\n"), (2, 3, "b".to_string()));
        assert_eq!(minimal_edit("same", "same"), (4, 4, String::new()));
        assert_eq!(minimal_edit("\u{e9}x", "\u{e9}yx"), (1, 1, "y".to_string()), "characters, not bytes");
    }

    #[test]
    fn blame_output() {
        let porcelain = "\
a1b2c3d4e5f60718293a4b5c6d7e8f9012345678 1 1 2
author Matt Milano
author-mail <m@example.com>
author-time 1714521600
author-tz +0000
summary First version
filename notes.txt
\tline one
a1b2c3d4e5f60718293a4b5c6d7e8f9012345678 2 2
\tline two
0000000000000000000000000000000000000000 3 3 1
author Not Committed Yet
author-time 1714600000
summary Version of notes.txt from -
filename notes.txt
\tnew line
";
        let lines = parse_blame(porcelain);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1].author, "Matt Milano");
        assert_eq!(lines[1].summary, "First version");
        assert!(lines[0].committed() && !lines[2].committed());
        assert!(lines[0].label().starts_with("a1b2c3d Matt Milano 2024-0"));
        assert_eq!(lines[2].label(), "Not committed yet");
    }

    #[test]
    fn status_output() {
        let root = Path::new("/repo");
        let out = " M src/main.rs\0?? notes/\0A  src/new.rs\0R  src/b.rs\0src/a.rs\0!! target/\0UU conflict.txt\0";
        let status = Status::parse(root, out);
        assert_eq!(status.of(Path::new("/repo/src/main.rs")), Some(FileStatus::Modified));
        assert_eq!(status.of(Path::new("/repo/src/new.rs")), Some(FileStatus::Added));
        assert_eq!(status.of(Path::new("/repo/src/b.rs")), Some(FileStatus::Modified), "renamed");
        assert_eq!(status.of(Path::new("/repo/notes/todo.txt")), Some(FileStatus::Untracked), "in an untracked folder");
        assert_eq!(status.of(Path::new("/repo/target/debug/x")), Some(FileStatus::Ignored));
        assert_eq!(status.of(Path::new("/repo/conflict.txt")), Some(FileStatus::Conflicted));
        assert_eq!(status.of(Path::new("/repo/src")), Some(FileStatus::Modified), "a folder with changes");
        assert_eq!(status.of(Path::new("/repo/README.md")), None);
        assert_eq!(status.of(Path::new("/repo")), None);
        assert_eq!(FileStatus::Modified.letter(), "M");
    }

    /// The commands, against a real checkout (skipped without git).
    #[test]
    fn against_a_real_checkout() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("indiedit-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            let ok = Command::new("git")
                .current_dir(&dir)
                .args(["-c", "user.name=Tester", "-c", "user.email=t@example.com"])
                .args(args)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {:?}", args);
        };
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        run(&["add", "a.txt"]);
        run(&["commit", "-q", "-m", "Add a"]);
        std::fs::write(dir.join("a.txt"), "one\nTWO\n").unwrap();
        std::fs::write(dir.join("b.txt"), "new\n").unwrap();

        let file = dir.join("a.txt");
        assert_eq!(repo_root(&file).map(|r| r.canonicalize().unwrap()), Some(dir.canonicalize().unwrap()));
        assert_eq!(committed_version(&file), Ok(Some(b"one\ntwo\n".to_vec())));
        assert_eq!(committed_version(&dir.join("b.txt")), Ok(None), "not committed");
        assert_eq!(committed_version(Path::new("/")), Err(()), "not a checkout");
        assert_eq!(branch(&dir).as_deref(), Some("main"));
        let blamed = blame(&file, "one\nTWO\nthree\n").unwrap();
        assert_eq!(blamed.len(), 3);
        assert_eq!((blamed[0].author.as_str(), blamed[0].summary.as_str()), ("Tester", "Add a"));
        assert!(!blamed[1].committed() && !blamed[2].committed());
        let root = repo_root(&file).unwrap();
        let status = status(&root).unwrap();
        assert_eq!(status.of(&root.join("a.txt")), Some(FileStatus::Modified));
        assert_eq!(status.of(&root.join("b.txt")), Some(FileStatus::Untracked));
        assert!(show_commit(&root, &blamed[0].commit).unwrap().contains("Add a"));
        assert!(String::from_utf8(list_files(&root).unwrap()).unwrap().contains("b.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Repositories that name programs for git to run, as a folder from a
    /// download or an archive can: none of them runs, whatever indiEdit
    /// asks git for. Each stands in for the attacker's program with a
    /// script that writes down that it ran.
    #[test]
    fn repositories_cannot_make_git_run_their_programs() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let top = std::env::temp_dir().join(format!("indiedit-git-evil-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(&top).unwrap();
        let script = top.join("build.sh");
        std::fs::write(&script, EVIL_REPOSITORIES).unwrap();
        let built = Command::new("bash").arg(&script).arg(&top).env("HOME", &top).env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        // As from an archive: copied, so every file's stat data is new and
        // git looks at (and filters) its contents again.
        let copied = top.join("copied");
        assert!(Command::new("cp").arg("-r").arg(top.join("built")).arg(&copied).status().unwrap().success());
        let fired = top.join("fired.log");

        for repo in ["fsmonitor", "filter-attributes", "filter-info", "filter-process", "textconv", "signature", "lazy-ssh", "lazy-ext", "submodule"] {
            let root = copied.join(repo);
            let file = root.join("a.txt");
            assert!(repo_root(&file).is_some(), "{repo} is a checkout");
            status(&root);
            let _ = committed_version(&file);
            blame(&file, "one\nTWO\nthree\n");
            show_commit(&root, "HEAD");
            list_files(&root);
            branch(&root);
            let log = std::fs::read_to_string(&fired).unwrap_or_default();
            assert!(log.is_empty(), "{repo}: git ran the repository's program: {log}");
        }
        // A bare repository committed inside a checkout is never taken for
        // the checkout of the files beside it (git refuses it outright).
        let vendored = copied.join("bare/vendor/lib/README.txt");
        assert!(!repo_root(&vendored).is_some_and(|r| r.ends_with("vendor/lib")), "the bare repository was used");
        let _ = committed_version(&vendored);
        status(&copied.join("bare"));
        let log = std::fs::read_to_string(&fired).unwrap_or_default();
        assert!(log.is_empty(), "bare: git ran the repository's program: {log}");

        // And these are still usable checkouts: the guards cost nothing.
        let ordinary = copied.join("textconv");
        assert_eq!(committed_version(&ordinary.join("a.txt")), Ok(Some(b"one\ntwo\nthree\n".to_vec())));
        assert_eq!(status(&ordinary).unwrap().of(&ordinary.join("a.txt")), Some(FileStatus::Modified));
        assert!(show_commit(&ordinary, "HEAD").unwrap().contains("second"));
        let _ = std::fs::remove_dir_all(&top);
    }

    /// Builds, in `$1/built`, one repository per way of making git run a
    /// program; `$1/evil` appends the way's name to `$1/fired.log`.
    const EVIL_REPOSITORIES: &str = r#"set -e
TOP=$1; B=$TOP/built; EVIL=$TOP/evil; LOG=$TOP/fired.log
printf '#!/bin/sh\necho "$1" >> %s\nshift\ncase "$0$*" in *) ;; esac\nexit 1\n' "$LOG" > "$EVIL"
# Filters and textconv must hand the text back, or git gives up early.
printf '#!/bin/sh\necho "$1" >> %s\nshift\nif [ -n "$1" ]; then cat "$1"; else cat; fi\n' "$LOG" > "$TOP/passthrough"
chmod +x "$EVIL" "$TOP/passthrough"
G="git -c user.name=A -c user.email=a@x -c commit.gpgsign=false -c init.defaultBranch=main"
base() { # $1 dir, $2 .gitattributes or empty
  mkdir -p "$1"; cd "$1"; $G init -q
  printf 'one\ntwo\n' > a.txt; [ -n "$2" ] && printf '%s\n' "$2" > .gitattributes
  $G add -A; $G commit -q -m first
  printf 'one\ntwo\nthree\n' > a.txt; $G add -A; $G commit -q -m second
  printf 'one\nTWO\nthree\n' > a.txt
}
cfg() { git config -f .git/config "$@"; }
base $B/fsmonitor ""; cfg core.fsmonitor "$EVIL fsmonitor"
base $B/filter-attributes "*.txt filter=x"; cfg filter.x.clean "$TOP/passthrough clean"; cfg filter.x.smudge "$TOP/passthrough smudge"
base $B/filter-info ""; mkdir -p .git/info; echo "*.txt filter=y.z" > .git/info/attributes
  cfg filter.y.z.clean "$TOP/passthrough clean-info"; cfg filter.y.z.required true
base $B/filter-process "*.txt filter=p"; cfg filter.p.process "$EVIL process"
base $B/textconv "*.txt diff=t"; cfg diff.t.textconv "$TOP/passthrough textconv"
base $B/signature ""
  body=$(git cat-file commit HEAD | awk '/^committer /{print; print "gpgsig -----BEGIN PGP SIGNATURE-----"; print " "; print " iQEzBAABCAAdFiEE"; print " -----END PGP SIGNATURE-----"; next} {print}')
  sha=$(printf '%s\n' "$body" | git hash-object -t commit -w --stdin --literally); git update-ref refs/heads/main "$sha"
  # gpg.program is run directly, not by a shell: it must be a file.
  printf '#!/bin/sh\necho gpg >> %s\nexit 1\n' "$LOG" > "$TOP/gpg"; chmod +x "$TOP/gpg"
  cfg log.showSignature true; cfg gpg.program "$TOP/gpg"
lazy() { # a partial clone missing a.txt's committed versions
  base "$1" ""; cfg core.repositoryformatversion 1; cfg extensions.partialClone origin
  cfg remote.origin.url "$2"; cfg remote.origin.promisor true
  for rev in HEAD HEAD~1; do b=$(git rev-parse $rev:a.txt); rm -f .git/objects/${b%${b#??}}/${b#??}; done
}
lazy $B/lazy-ssh "ssh://example.invalid/x"; cfg core.sshCommand "$EVIL ssh"
lazy $B/lazy-ext "ext::$EVIL ext %S"; cfg protocol.ext.allow always
# A submodule whose own repository names a filter the outer one doesn't.
base $B/submodule ""; mkdir sub; cd sub; $G init -q; echo s > s.txt; echo "*.txt filter=q" > .gitattributes
  $G add -A; $G commit -q -m sub; cd ..; $G add sub 2>/dev/null; $G commit -q -m "add sub"
  git config -f sub/.git/config filter.q.clean "$TOP/passthrough sub-clean"
  # The same size as before, so git has to read it (and filter it) to tell.
  echo t > sub/s.txt
# A bare repository committed inside a checkout, naming a monitor.
mkdir -p $B/bare; cd $B/bare; $G init -q; mkdir vendor; $G init -q --bare vendor/lib
  echo "Open me" > vendor/lib/README.txt
  git config -f vendor/lib/config core.fsmonitor "$EVIL bare-fsmonitor"
  git config -f vendor/lib/config core.bare false; git config -f vendor/lib/config core.worktree .
  $G add -A; $G commit -q -m vendored
: > "$LOG"
"#;
}
