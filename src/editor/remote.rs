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
        dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("indiedit").join("remote")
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
        if let Some(user) = user {
            a.push_str(&user);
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
    let mut recent = recent_locations();
    recent.retain(|u| u != uri);
    recent.insert(0, uri.to_string());
    recent.truncate(12);
    let file = recent_locations_file();
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&recent) {
        let _ = std::fs::write(file, text);
    }
}

/// "notes.txt on example.org", for messages.
pub fn describe(uri: &str) -> String {
    let file = gio::File::for_uri(uri);
    let name = file.basename().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| uri.to_string());
    match glib::Uri::parse(uri, glib::UriFlags::NONE).ok().and_then(|u| u.host()) {
        Some(host) if !host.is_empty() => format!("{} on {}", name, host),
        _ => name,
    }
}

/// Explain `error` from reaching `uri` in a sentence.
pub fn explain(uri: &str, error: &glib::Error) -> String {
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

/// Copy the document at `file` into the cache, returning the copy's path.
pub async fn fetch(file: &gio::File) -> Result<PathBuf, glib::Error> {
    let uri = file.uri().to_string();
    let path = cache_path(&uri).ok_or_else(|| glib::Error::new(gio::IOErrorEnum::InvalidFilename, &format!("{} is not a location indiEdit can open", uri)))?;
    let (contents, etag) = file.load_contents_future().await?;
    let write = || -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, &contents)
    };
    write().map_err(|e| glib::Error::new(gio::IOErrorEnum::Failed, &format!("The copy could not be kept: {}", e)))?;
    remember(&path, Remote { uri, etag: etag.map(|e| e.to_string()) });
    Ok(path)
}

/// Why sending a document back failed.
#[derive(Debug)]
pub enum SendError {
    /// Changed on the server since it was copied.
    Changed,
    Failed(String),
}

/// Send the copy at `path` back to its server. Unless `overwrite`, fails
/// with [`SendError::Changed`] if the server's file changed meanwhile.
pub async fn send(path: &Path, overwrite: bool) -> Result<(), SendError> {
    let Some(remote) = lookup(path) else { return Err(SendError::Failed("not a remote document".into())) };
    let contents = std::fs::read(path).map_err(|e| SendError::Failed(e.to_string()))?;
    let file = gio::File::for_uri(&remote.uri);
    let etag = if overwrite { None } else { remote.etag.clone() };
    match file
        .replace_contents_future(contents, etag.as_deref(), false, gio::FileCreateFlags::NONE)
        .await
    {
        Ok((_, new_etag)) => {
            let etag = Some(new_etag.to_string()).filter(|e| !e.is_empty());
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

fn send_and_report(editor: &super::EditorView, path: &Path, overwrite: bool, remote: Remote) {
    let target = editor.downgrade();
    let path = path.to_path_buf();
    glib::MainContext::default().spawn_local(async move {
        let result = send(&path, overwrite).await;
        let Some(editor) = target.upgrade() else { return };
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
                    SendError::Changed => {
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
                        (
                            format!("{} changed on the server since it was opened, so it was not replaced. Your changes are kept here.", what),
                            vec![theirs, overwrite],
                        )
                    }
                    SendError::Failed(reason) => (
                        format!("{} was saved on this computer but not sent to the server: {}", what, reason),
                        vec![retry],
                    ),
                };
                editor.show_banner(&message, actions);
            }
        }
    });
}

/// Put the server's version of `editor`'s document in place of the copy
/// being edited (whose changes are dropped).
fn take_servers(editor: &super::EditorView) {
    let Some(path) = editor.file_path() else { return };
    let Some(remote) = lookup(&path) else { return };
    let target = editor.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let file = gio::File::for_uri(&remote.uri);
        let result = fetch(&file).await;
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
