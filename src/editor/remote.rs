//! Remote files: documents on SFTP, FTP, SMB, WebDAV and other servers that
//! GIO reaches (through GVfs). A remote document is copied to a cache folder
//! and edited there like any other; saving it sends it back. The server's
//! version tag (its etag) is kept, so a document changed on the server in
//! the meantime is not overwritten without asking.

use gio::prelude::*;
use gtk4::prelude::TextBufferExt;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A document copied from a server.
#[derive(Clone, Debug, PartialEq)]
pub struct Remote {
    pub uri: String,
    /// The server's version of the file when it was copied or last sent.
    pub etag: Option<String>,
}

type Notifier = Box<dyn Fn(&str)>;

thread_local! {
    static OPEN: RefCell<HashMap<PathBuf, Remote>> = RefCell::new(HashMap::new());
    static CACHE_ROOT: RefCell<PathBuf> = RefCell::new(
        crate::execution::host::user_folder("XDG_CACHE_HOME", ".cache").unwrap_or_else(std::env::temp_dir).join("indiedit").join("remote")
    );
    static NOTIFY: RefCell<Option<Notifier>> = const { RefCell::new(None) };
}

/// Where copies of remote documents are kept.
pub fn cache_root() -> PathBuf {
    CACHE_ROOT.with(|r| r.borrow().clone())
}

/// Keep copies in `root` instead (for tests).
#[cfg(test)]
pub fn use_cache_root(root: PathBuf) {
    CACHE_ROOT.with(|r| r.replace(root));
}

/// Report brief news (a document sent to its server) through `notify`.
pub fn set_notifier(notify: impl Fn(&str) + 'static) {
    NOTIFY.with(|n| n.replace(Some(Box::new(notify))));
}

fn notify(text: &str) {
    NOTIFY.with(|n| {
        if let Some(notify) = n.borrow().as_ref() {
            notify(text);
        }
    });
}

/// Whether `uri` names a place on another machine (not a local file).
pub fn is_remote_uri(uri: &str) -> bool {
    match uri.split_once("://") {
        Some((scheme, _)) => !scheme.is_empty() && scheme != "file",
        None => false,
    }
}

/// The copy of the document at `uri`: in the cache folder, under its scheme,
/// server and path, keeping its name (and so its language).
pub fn cache_path(uri: &str) -> Option<PathBuf> {
    let parsed = glib::Uri::parse(uri, glib::UriFlags::NONE).ok()?;
    let (user, host, port) = (parsed.userinfo(), parsed.host(), parsed.port());
    let authority = {
        let mut a = String::new();
        // The user's name, never a password written into the address.
        if let Some(user) = user.as_deref().and_then(|u| u.split(':').next()).filter(|u| !u.is_empty()) {
            a.push_str(user);
            a.push('@');
        }
        match host.as_deref() {
            // An IPv6 address, bracketed as in a URI.
            Some(host) if host.contains(':') => a.push_str(&format!("[{}]", host)),
            host => a.push_str(host.unwrap_or("")),
        }
        if port > 0 {
            a.push_str(&format!(":{}", port));
        }
        if a.is_empty() {
            "_".to_string()
        } else {
            a.replace('/', "_")
        }
    };
    // A server named "." or ".." would climb out of its scheme's folder.
    if authority == "." || authority == ".." {
        return None;
    }
    let mut path = cache_root().join(parsed.scheme().as_str()).join(authority);
    for part in parsed.path().split('/').filter(|p| !p.is_empty() && *p != "." && *p != "..") {
        path.push(part);
    }
    Some(path)
}

/// The location a cache copy is of, if `path` is one.
pub fn uri_for_cache(path: &Path) -> Option<String> {
    let relative = path.strip_prefix(cache_root()).ok()?;
    let mut parts = relative.components().map(|c| c.as_os_str().to_string_lossy().to_string());
    let scheme = parts.next()?;
    let authority = parts.next()?;
    let rest: Vec<String> = parts.collect();
    if rest.is_empty() {
        return None;
    }
    let (user, host_port) = match authority.rsplit_once('@') {
        Some((user, host)) => (Some(user.to_string()), host.to_string()),
        None => (None, authority.clone()),
    };
    let host_port = if host_port == "_" { String::new() } else { host_port };
    // "host", "host:2222", "[::1]" or "[::1]:2222".
    let (host, port) = match host_port.rfind(':') {
        Some(colon) if !host_port[..colon].contains(':') || host_port[..colon].ends_with(']') => {
            match host_port[colon + 1..].parse::<i32>() {
                Ok(port) => (host_port[..colon].to_string(), port),
                Err(_) => (host_port.clone(), -1),
            }
        }
        _ => (host_port.clone(), -1),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
    let path = format!("/{}", rest.join("/"));
    Some(
        glib::Uri::join(
            glib::UriFlags::NONE,
            Some(&scheme),
            user.as_deref(),
            Some(&host),
            port,
            &path,
            None,
            None,
        )
        .to_string(),
    )
}

/// Note that `path` is the copy of the document at `uri` (for tests).
#[cfg(test)]
pub fn remember_for_test(path: &Path, uri: &str) {
    remember(path, Remote { uri: uri.to_string(), etag: None });
}

/// Whether `path` is the copy of a remote document.
pub fn is_cache_path(path: &Path) -> bool {
    path.starts_with(cache_root())
}

/// The remote document whose copy is at `path`, if it is open.
pub fn lookup(path: &Path) -> Option<Remote> {
    OPEN.with(|o| o.borrow().get(path).cloned())
}

/// Forget which documents are open, as a restart does (for tests).
#[cfg(test)]
pub fn forget_open_for_test() {
    OPEN.with(|o| o.borrow_mut().clear());
}

fn remember(path: &Path, remote: Remote) {
    OPEN.with(|o| o.borrow_mut().insert(path.to_path_buf(), remote));
}

/// The location `path` stands for when it is in GVfs's own folder of mounts
/// (`/run/user/1000/gvfs/sftp:host=...`), where reading through it would be
/// slow: as a URI, to copy it instead. None for an ordinary path.
pub fn uri_for_mount_path(path: &Path) -> Option<String> {
    let in_mounts = path.components().any(|c| c.as_os_str() == "gvfs")
        && path.to_string_lossy().contains("/gvfs/");
    if !in_mounts {
        return None;
    }
    let uri = gio::File::for_path(path).uri().to_string();
    is_remote_uri(&uri).then_some(uri)
}

/// `typed` as a location: URIs as they are, `user@host:path` (as scp and
/// rsync write it) as SFTP, and anything else as a local path.
pub fn location(typed: &str) -> String {
    let typed = typed.trim();
    if typed.contains("://") {
        return typed.to_string();
    }
    if let Some((login, path)) = typed.split_once(':') {
        let host_like = !login.is_empty() && !login.contains('/') && !login.contains(' ') && login.len() > 1;
        if host_like {
            let path = if path.starts_with('/') { path.to_string() } else if path.starts_with('~') {
                format!("/{}", path)
            } else {
                // Relative to the home folder, as with scp.
                format!("/~/{}", path)
            };
            return format!("sftp://{}{}", login, glib::Uri::escape_string(&path, Some("/~"), false));
        }
    }
    gio::File::for_path(typed).uri().to_string()
}

fn recent_locations_file() -> PathBuf {
    crate::config::Settings::config_dir().join("recent_locations.json")
}

/// The remote locations opened lately, newest first.
pub fn recent_locations() -> Vec<String> {
    std::fs::read_to_string(recent_locations_file())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Put `uri` first among the recent locations.
pub fn remember_location(uri: &str) {
    let uri = &without_password(uri);
    let mut recent = recent_locations();
    recent.retain(|u| u != uri);
    recent.insert(0, uri.to_string());
    recent.truncate(12);
    let file = recent_locations_file();
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&recent) {
        let _ = crate::config::write_file(&file, &text);
    }
}

/// "notes.txt on example.org", for messages.
pub fn describe(uri: &str) -> String {
    let file = gio::File::for_uri(uri);
    let name = file.basename().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| without_password(uri));
    match glib::Uri::parse(uri, glib::UriFlags::NONE).ok().and_then(|u| u.host()) {
        Some(host) if !host.is_empty() => format!("{} on {}", name, host),
        _ => name,
    }
}

/// `text` as it may be shown, with the password written into `uri` (if
/// any) taken out: the address in full, and the password alone, which an
/// error from GVfs may repeat. Only the user name is ever shown.
pub fn shown(text: &str, uri: &str) -> String {
    let clean = without_password(uri);
    if clean == uri {
        return text.to_string();
    }
    let mut text = text.replace(uri, &clean);
    let rest = uri.split_once("://").map_or("", |(_, rest)| rest);
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    if let Some((_, password)) = authority.rsplit_once('@').and_then(|(info, _)| info.split_once(':')) {
        let decoded = glib::Uri::unescape_string(password, None::<&str>).map(|p| p.to_string());
        for form in [Some(password.to_string()), decoded].into_iter().flatten().filter(|p| !p.is_empty()) {
            text = text.replace(&form, "\u{2022}\u{2022}\u{2022}");
        }
    }
    text
}

/// Explain `error` from reaching `uri` in a sentence (without any password
/// written into `uri`).
pub fn explain(uri: &str, error: &glib::Error) -> String {
    shown(&explain_raw(uri, error), uri)
}

fn explain_raw(uri: &str, error: &glib::Error) -> String {
    if error.matches(gio::IOErrorEnum::NotSupported) && is_remote_uri(uri) {
        let scheme = uri.split("://").next().unwrap_or("");
        format!(
            "indiEdit reaches {}:// locations through GVfs, which is not available here (install gvfs-backends).",
            scheme
        )
    } else if error.matches(gio::IOErrorEnum::NotFound) {
        format!("There is no {}.", uri)
    } else if error.matches(gio::IOErrorEnum::PermissionDenied) {
        format!("Permission to {} was refused.", uri)
    } else {
        error.message().to_string()
    }
}

/// Make sure the server `file` is on is connected (asking for a password
/// through `operation` if it needs one).
pub async fn mount(file: &gio::File, operation: Option<&gio::MountOperation>) -> Result<(), glib::Error> {
    if !is_remote_uri(&file.uri()) {
        return Ok(());
    }
    match file.mount_enclosing_volume_future(gio::MountMountFlags::NONE, operation).await {
        Ok(()) => Ok(()),
        // Connected already, or a kind of location that needs no connecting.
        Err(e) if e.matches(gio::IOErrorEnum::AlreadyMounted) || e.matches(gio::IOErrorEnum::NotSupported) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Whether `file` is a folder.
pub async fn is_folder(file: &gio::File) -> Result<bool, glib::Error> {
    let info = file
        .query_info_future(
            gio::FILE_ATTRIBUTE_STANDARD_TYPE,
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await?;
    Ok(info.file_type() == gio::FileType::Directory)
}

/// A document copied from its server, or kept from before.
#[derive(Debug, PartialEq, Eq)]
pub enum Fetched {
    /// A fresh copy of the server's version.
    Fresh(PathBuf),
    /// The copy here holds changes saved but never sent to the server (the
    /// sending failed, and indiEdit was closed since): it is kept, not
    /// replaced by the server's version.
    Unsent(PathBuf),
}

impl Fetched {
    pub fn path(&self) -> &Path {
        match self {
            Fetched::Fresh(path) | Fetched::Unsent(path) => path,
        }
    }
}

/// Copy the document at `file` into the cache, unless the copy there has
/// changes the server never got (see [`Fetched::Unsent`]).
pub async fn fetch(file: &gio::File) -> Result<Fetched, glib::Error> {
    fetch_keeping(file, true).await
}

/// [`fetch`], or with `keep_unsent` false, the server's version in place of
/// any copy here (the user chose it over theirs).
async fn fetch_keeping(file: &gio::File, keep_unsent: bool) -> Result<Fetched, glib::Error> {
    let uri = without_password(&file.uri());
    let path = cache_path(&uri).ok_or_else(|| glib::Error::new(gio::IOErrorEnum::InvalidFilename, &format!("{} is not a location indiEdit can open", uri)))?;
    let (contents, etag) = file.load_contents_future().await?;
    let etag = etag.map(|e| e.to_string()).filter(|e| !e.is_empty());
    if let Some(here) = std::fs::read(&path).ok().filter(|_| keep_unsent) {
        let unsent = match synced().get(&key(&path)) {
            // Changed here since the server last had it.
            Some(known) => known.hash != hash(&here),
            // A copy from before this was kept: unsent if it differs.
            None => here != contents.as_ref(),
        };
        if unsent {
            let known = synced().get(&key(&path)).cloned();
            remember(&path, Remote { uri, etag: known.and_then(|k| k.etag) });
            return Ok(Fetched::Unsent(path));
        }
    }
    write_copy(&path, &contents).map_err(|e| glib::Error::new(gio::IOErrorEnum::Failed, &format!("The copy could not be kept: {}", e)))?;
    record_synced(&path, &uri, etag.clone(), &contents);
    remember(&path, Remote { uri, etag });
    Ok(Fetched::Fresh(path))
}

/// Write a copy of a server's file, readable by the user alone, in folders
/// only the user can enter (a copy of a private file stays private).
fn write_copy(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let root = cache_root();
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&root)?;
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(parent)?;
    }
    // Written beside it and renamed over it, so that a failure part way
    // (a full disk) leaves the old copy, which synced.json describes,
    // rather than half a copy that would look like unsent changes.
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let part = path.with_file_name(format!(".{name}.indiedit-part"));
    let _ = std::fs::remove_file(&part);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part)
        .and_then(|mut file| {
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            file.write_all(contents)?;
            file.sync_all()
        })
        .and_then(|_| std::fs::rename(&part, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written
}

/// `uri` without a password written into it (`sftp://me:secret@host/x` is
/// `sftp://me@host/x`): GVfs keeps the connection, and nothing indiEdit
/// writes down should hold the password.
pub fn without_password(uri: &str) -> String {
    let Some((scheme, rest)) = uri.split_once("://") else { return uri.to_string() };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    match authority.rsplit_once('@') {
        Some((userinfo, host)) if userinfo.contains(':') => {
            let user = userinfo.split(':').next().unwrap_or("");
            format!("{scheme}://{user}@{host}{tail}")
        }
        _ => uri.to_string(),
    }
}

/// What the server had, as far as indiEdit knows, for a copy: so changes
/// saved here but never sent are known for what they are after a restart.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Synced {
    uri: String,
    etag: Option<String>,
    hash: u64,
}

fn hash(bytes: &[u8]) -> u64 {
    super::disk::content_hash(bytes)
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

fn synced_file() -> PathBuf {
    cache_root().join("synced.json")
}

fn synced() -> HashMap<String, Synced> {
    std::fs::read_to_string(synced_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Note that the server has `contents` for the copy at `path`.
fn record_synced(path: &Path, uri: &str, etag: Option<String>, contents: &[u8]) {
    let mut all = synced();
    all.insert(key(path), Synced { uri: without_password(uri), etag, hash: hash(contents) });
    if let Ok(text) = serde_json::to_vec_pretty(&all) {
        if let Err(e) = write_copy(&synced_file(), &text) {
            log::warn!("Could not note what was sent: {}", e);
        }
    }
}

/// Why sending a document back failed.
#[derive(Debug)]
pub enum SendError {
    /// Changed on the server since it was copied.
    Changed,
    /// The server keeps no version to check, and indiEdit has no record of
    /// what it had: whether it changed can't be told.
    Unverified,
    Failed(String),
}

/// Forget the server's version tag for `path`, as a server that gives none
/// would leave it (for tests).
#[cfg(test)]
pub fn forget_etag_for_test(path: &Path) {
    if let Some(remote) = lookup(path) {
        remember(path, Remote { etag: None, ..remote });
    }
}

thread_local! {
    /// Documents being sent, each with whether another save of it waits to
    /// be sent after (see `send_and_report`).
    static SENDING: RefCell<HashMap<PathBuf, bool>> = RefCell::new(HashMap::new());
}

#[cfg(test)]
thread_local! {
    static HOLD_SENDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static HELD_SENDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many sends are being held (for tests).
#[cfg(test)]
pub fn held_sends_for_test() -> usize {
    HELD_SENDS.with(|h| h.get())
}

/// Hold every send once it has read the copy, until let go, as a slow
/// connection would (for tests).
#[cfg(test)]
pub fn hold_sends_for_test(hold: bool) {
    HOLD_SENDS.with(|h| h.set(hold));
}

/// Send the copy at `path` back to its server. Unless `overwrite`, fails
/// with [`SendError::Changed`] if the server's file changed meanwhile.
///
/// What is recorded as the server's is what was sent, not the copy as it
/// is when the server answers: the copy may have been saved again while
/// this was on its way, and that later version is not on the server.
pub async fn send(path: &Path, overwrite: bool) -> Result<(), SendError> {
    let Some(remote) = lookup(path) else { return Err(SendError::Failed("not a remote document".into())) };
    let contents = std::fs::read(path).map_err(|e| SendError::Failed(e.to_string()))?;
    #[cfg(test)]
    {
        HELD_SENDS.with(|h| h.set(h.get() + 1));
        while HOLD_SENDS.with(|h| h.get()) {
            glib::timeout_future(std::time::Duration::from_millis(5)).await;
        }
        HELD_SENDS.with(|h| h.set(h.get() - 1));
    }
    let file = gio::File::for_uri(&remote.uri);
    let etag = if overwrite { None } else { remote.etag.clone() };
    // A server that gives no version tag (some FTP and WebDAV ones) can't
    // refuse a replacement for being out of date: compare what it has now
    // with what it last had, as far as indiEdit knows, before replacing it.
    if !overwrite && etag.is_none() {
        let known = synced().get(&key(path)).map(|s| s.hash);
        match file.load_contents_future().await {
            Ok((now, _)) => match known {
                Some(known) if known == hash(&now) => {}
                Some(_) => return Err(SendError::Changed),
                None => return Err(SendError::Unverified),
            },
            Err(e) if e.matches(gio::IOErrorEnum::NotFound) => return Err(SendError::Changed),
            Err(e) => return Err(SendError::Failed(explain(&remote.uri, &e))),
        }
    }
    match file
        .replace_contents_future(contents.clone(), etag.as_deref(), false, gio::FileCreateFlags::NONE)
        .await
    {
        Ok((_, new_etag)) => {
            let etag = Some(new_etag.to_string()).filter(|e| !e.is_empty());
            record_synced(path, &remote.uri, etag.clone(), &contents);
            remember(path, Remote { uri: remote.uri, etag });
            Ok(())
        }
        Err((_, e)) if e.matches(gio::IOErrorEnum::WrongEtag) => Err(SendError::Changed),
        Err((_, e)) => Err(SendError::Failed(explain(&remote.uri, &e))),
    }
}

/// A remote document was saved to its copy: send it back, telling the user
/// how that went. Shown as changed again, with a way to retry, if it did not
/// get there.
pub fn saved(editor: &super::EditorView, path: &Path) {
    let Some(remote) = lookup(path) else { return };
    send_and_report(editor, path, false, remote);
}

/// Send `path`'s copy and say how it went. One send at a time for each
/// document: a save made while one is on its way is sent after it, from the
/// copy as it is then and against the server's new version, so neither is
/// taken for the other nor mistaken for a change on the server.
fn send_and_report(editor: &super::EditorView, path: &Path, overwrite: bool, remote: Remote) {
    let busy = SENDING.with(|sending| {
        let mut sending = sending.borrow_mut();
        match sending.get_mut(path) {
            Some(waiting) => {
                *waiting = true;
                true
            }
            None => {
                sending.insert(path.to_path_buf(), false);
                false
            }
        }
    });
    if busy {
        return;
    }
    let target = editor.downgrade();
    let path = path.to_path_buf();
    glib::MainContext::default().spawn_local(async move {
        let mut overwrite = overwrite;
        loop {
            let result = send(&path, overwrite).await;
            overwrite = false;
            // Another save came while this was sent: send that too, unless
            // this failed (the document is then shown unsent, to try again).
            let again = SENDING.with(|sending| {
                let mut sending = sending.borrow_mut();
                let again = result.is_ok() && sending.get(&path).copied().unwrap_or(false);
                if again {
                    sending.insert(path.clone(), false);
                } else {
                    sending.remove(&path);
                }
                again
            });
            report_send(target.upgrade(), &path, &remote, result);
            if !again {
                break;
            }
        }
    });
}

/// Say how sending `path`'s copy went, in `editor` if it is still open.
fn report_send(editor: Option<super::EditorView>, path: &Path, remote: &Remote, result: Result<(), SendError>) {
    let Some(editor) = editor else { return };
    let path = path.to_path_buf();
    let remote = remote.clone();
    let what = describe(&remote.uri);
    match result {
        Ok(()) => {
            editor.hide_banner();
            notify(&format!("Sent {}", what));
        }
        Err(error) => {
            // Not on the server yet: closing must still ask.
            if let Some(buffer) = editor.text_buffer() {
                buffer.set_modified(true);
            }
            let retry_path = path.clone();
            let retry_remote = remote.clone();
            let retry: super::view::BannerAction = (
                "Try Again".to_string(),
                Box::new(move |editor: &super::EditorView| send_and_report(editor, &retry_path, false, retry_remote.clone())),
            );
            let (message, actions) = match error {
                SendError::Changed | SendError::Unverified => {
                    let over_path = path.clone();
                    let over_remote = remote.clone();
                    let overwrite: super::view::BannerAction = (
                        "Replace It".to_string(),
                        Box::new(move |editor: &super::EditorView| send_and_report(editor, &over_path, true, over_remote.clone())),
                    );
                    let theirs: super::view::BannerAction = (
                        "Use the Server\u{2019}s".to_string(),
                        Box::new(|editor: &super::EditorView| take_servers(editor)),
                    );
                    let message = match error {
                        SendError::Unverified => format!(
                            "{} was not replaced: its server keeps no version to check, so indiEdit can't tell whether it \
                             changed there since it was opened. Your changes are kept here.",
                            what
                        ),
                        _ => format!("{} changed on the server since it was opened, so it was not replaced. Your changes are kept here.", what),
                    };
                    (message, vec![theirs, overwrite])
                }
                SendError::Failed(reason) => (
                    format!("{} was saved on this computer but not sent to the server: {}", what, reason),
                    vec![retry],
                ),
            };
            editor.show_banner(&message, actions);
        }
    }
}

/// Say that `editor`'s document holds changes saved here but never sent to
/// its server, offering to send them or to take the server's version.
pub fn offer_unsent(editor: &super::EditorView) {
    let Some(path) = editor.file_path() else { return };
    let Some(remote) = lookup(&path) else { return };
    let what = describe(&remote.uri);
    let send_path = path.clone();
    let send: super::view::BannerAction = (
        "Send Them".to_string(),
        Box::new(move |editor: &super::EditorView| send_and_report(editor, &send_path, false, remote.clone())),
    );
    let theirs: super::view::BannerAction = (
        "Use the Server\u{2019}s".to_string(),
        Box::new(|editor: &super::EditorView| take_servers(editor)),
    );
    editor.show_banner(
        &format!("Changes to {what} were saved on this computer but never sent to the server. They are kept here."),
        vec![send, theirs],
    );
}

/// Put the server's version of `editor`'s document in place of the copy
/// being edited (whose changes are dropped).
fn take_servers(editor: &super::EditorView) {
    let Some(path) = editor.file_path() else { return };
    let Some(remote) = lookup(&path) else { return };
    let target = editor.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let file = gio::File::for_uri(&remote.uri);
        let result = fetch_keeping(&file, false).await;
        let Some(editor) = target.upgrade() else { return };
        match result {
            Ok(_) => {
                editor.hide_banner();
                if let Err(e) = editor.reload() {
                    editor.show_banner(&format!("The server\u{2019}s version could not be shown: {}", e), Vec::new());
                }
            }
            Err(e) => editor.show_banner(&format!("The server\u{2019}s version could not be fetched: {}", explain(&remote.uri, &e)), Vec::new()),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy written when the disk fills part way is the old copy still,
    /// whole, not the start of the new one. Measured in a child process
    /// whose files may not grow past a limit, as a full disk stops them.
    #[test]
    fn a_failed_copy_keeps_the_old_one() {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::process::CommandExt;
        let root = std::env::temp_dir().join(format!("indiedit-remote-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        use_cache_root(root.clone());
        let copy = root.join("sftp/host/notes.md");
        write_copy(&copy, b"the old copy\n").unwrap();

        let write = |size: usize| {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args(["--exact", "editor::remote::tests::limited_copy_writer", "--nocapture", "--test-threads=1"])
                .env("INDIEDIT_LIMITED_ROOT", &root)
                .env("INDIEDIT_LIMITED_COPY", &copy)
                .env("INDIEDIT_LIMITED_SIZE", size.to_string());
            // SAFETY: only async-signal-safe calls between fork and exec.
            unsafe {
                child.pre_exec(|| {
                    libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                    let limit = libc::rlimit { rlim_cur: 4096, rlim_max: 4096 };
                    libc::setrlimit(libc::RLIMIT_FSIZE, &limit);
                    Ok(())
                });
            }
            let out = String::from_utf8_lossy(&child.output().unwrap().stdout).to_string();
            assert!(out.contains("copy writer ran"), "the child test didn't run: {out}");
            out.contains("write: ok")
        };
        assert!(!write(100_000), "past the limit, the write fails");
        assert_eq!(std::fs::read(&copy).unwrap(), b"the old copy\n");
        assert_eq!(std::fs::read_dir(copy.parent().unwrap()).unwrap().count(), 1, "nothing left beside it");
        assert!(write(100), "within it, it is written");
        assert_eq!(std::fs::read(&copy).unwrap(), vec![b'n'; 100]);
        assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The child's half of [`a_failed_copy_keeps_the_old_one`].
    #[test]
    fn limited_copy_writer() {
        let (Ok(root), Ok(copy), Ok(size)) = (
            std::env::var("INDIEDIT_LIMITED_ROOT"),
            std::env::var("INDIEDIT_LIMITED_COPY"),
            std::env::var("INDIEDIT_LIMITED_SIZE"),
        ) else {
            return;
        };
        println!("copy writer ran");
        use_cache_root(PathBuf::from(root));
        match write_copy(Path::new(&copy), &vec![b'n'; size.parse().unwrap()]) {
            Ok(()) => println!("write: ok"),
            Err(e) => println!("write: failed: {e}"),
        }
    }

    /// Nothing shown about a location gives away a password written into
    /// its address: not the address, nor an error that repeats it.
    #[test]
    fn passwords_are_never_shown() {
        let uri = "sftp://me:hunter%32@example.com/notes.txt";
        let error = glib::Error::new(gio::IOErrorEnum::NotFound, "nothing at sftp://me:hunter%32@example.com/notes.txt");
        let failed = glib::Error::new(gio::IOErrorEnum::Failed, "login failed for me with password hunter2");
        for text in [
            explain(uri, &error),
            explain(uri, &failed),
            shown(&format!("{uri} could not be opened"), uri),
            describe(uri),
            describe("sftp://me:hunter%32@example.com"),
        ] {
            assert!(!text.contains("hunter"), "{text}");
        }
        assert_eq!(explain(uri, &error), "There is no sftp://me@example.com/notes.txt.");
        assert_eq!(explain(uri, &failed), "login failed for me with password \u{2022}\u{2022}\u{2022}");
        assert_eq!(shown("untouched", "sftp://me@example.com/x"), "untouched");
    }

    #[test]
    fn passwords_are_never_kept() {
        let root = std::env::temp_dir().join("indiedit-remote-passwords");
        use_cache_root(root.clone());
        let copy = cache_path("sftp://alice:s3cret@host:2222/home/alice/x.txt").unwrap();
        assert!(!copy.to_string_lossy().contains("s3cret"), "{}", copy.display());
        assert_eq!(copy, root.join("sftp/alice@host:2222/home/alice/x.txt"));
        assert_eq!(without_password("ftp://alice:s3cret@host/a/b?c#d"), "ftp://alice@host/a/b?c#d");
        assert_eq!(without_password("sftp://alice@host/x"), "sftp://alice@host/x");
        assert_eq!(without_password("dav://host/x:y@z"), "dav://host/x:y@z", "only the part before the path");
    }

    #[test]
    fn a_server_named_dot_dot_stays_inside() {
        use_cache_root(std::env::temp_dir().join("indiedit-remote-dots"));
        assert_eq!(cache_path("sftp://../x"), None);
        assert_eq!(cache_path("sftp://./x"), None);
        assert_eq!(cache_path("sftp://%2e%2e/x"), None);
    }

    #[test]
    fn cache_paths() {
        let root = std::env::temp_dir().join("indiedit-remote-paths");
        use_cache_root(root.clone());
        let path = cache_path("sftp://matt@example.org:2222/home/matt/notes%20v2.txt").unwrap();
        assert_eq!(path, root.join("sftp/matt@example.org:2222/home/matt/notes v2.txt"));
        assert_eq!(uri_for_cache(&path).as_deref(), Some("sftp://matt@example.org:2222/home/matt/notes%20v2.txt"));
        let plain = cache_path("ftp://example.org/pub/README").unwrap();
        assert_eq!(uri_for_cache(&plain).as_deref(), Some("ftp://example.org/pub/README"));
        let v6 = cache_path("sftp://[::1]:2222/srv/a.txt").unwrap();
        assert_eq!(uri_for_cache(&v6).as_deref(), Some("sftp://[::1]:2222/srv/a.txt"));
        let local = cache_path("file:///tmp/x.txt").unwrap();
        assert_eq!(local, root.join("file/_/tmp/x.txt"));
        assert_eq!(uri_for_cache(&local).as_deref(), Some("file:///tmp/x.txt"));
        // Nothing climbs out of the cache.
        assert!(cache_path("sftp://h/a/../../../etc/passwd").unwrap().starts_with(&root));
        assert!(is_cache_path(&path));
        assert!(!is_cache_path(Path::new("/tmp/x.txt")));
        assert_eq!(uri_for_cache(Path::new("/tmp/x.txt")), None);
        assert!(is_remote_uri("sftp://h/x"));
        assert!(!is_remote_uri("file:///x"));
        assert!(!is_remote_uri("/x"));
        assert_eq!(describe("sftp://example.org/srv/www/index.html"), "index.html on example.org");
        assert_eq!(uri_for_mount_path(Path::new("/home/matt/notes.txt")), None);
        assert_eq!(location("sftp://example.org/x"), "sftp://example.org/x");
        assert_eq!(location("matt@example.org:/srv/www/index.html"), "sftp://matt@example.org/srv/www/index.html");
        assert_eq!(location("example.org:notes.txt"), "sftp://example.org/~/notes.txt");
        assert_eq!(location("/tmp/a b.txt"), "file:///tmp/a%20b.txt");
    }
}
