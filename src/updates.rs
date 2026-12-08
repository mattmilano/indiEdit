//! Checking for a newer version of indiEdit.
//!
//! Indomitus Group's download server has a `latest.json` for each of its
//! applications, saying which version is the newest, where to get it and
//! what's new in it:
//!
//! ```json
//! {
//!   "version": "0.6.1",
//!   "url": "https://www.indomitusgroup.com/indiedit#download",
//!   "notes": "What's new, in a sentence or two."
//! }
//! ```
//!
//! indiEdit reads its own at most once a day (Preferences ▸ Files turns that
//! off), and whenever Help ▸ Check for Updates asks. Nothing is sent but the
//! request for the file, and nothing is downloaded or installed: a newer
//! version is offered, with a link to the page it can be had from.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Where indiEdit's latest.json is.
#[cfg_attr(test, allow(dead_code))]
pub const LATEST_URL: &str = "https://downloads.indomitusgroup.com/indiedit/latest.json";

/// Where a newer version is offered from when latest.json doesn't say, or
/// gives something other than a web address.
pub const DOWNLOAD_PAGE: &str = "https://www.indomitusgroup.com/indiedit#download";

/// How long after one automatic check the next is due.
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// How long a check may take before it is given up.
const TIME_ALLOWED: Duration = Duration::from_secs(20);

/// The most latest.json is read of: it is a few lines.
const MOST_BYTES: u64 = 64 * 1024;

/// What latest.json says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Latest {
    pub version: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub notes: String,
}

impl Latest {
    /// The page to get this version from: its `url`, if that is a web page.
    pub fn page(&self) -> &str {
        let url = self.url.trim();
        if url.starts_with("https://") || url.starts_with("http://") {
            url
        } else {
            DOWNLOAD_PAGE
        }
    }
}

/// The version of indiEdit running.
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Where latest.json is read from: INDIEDIT_UPDATE_URL when it's set (to try
/// a latest.json out before publishing it), otherwise [`LATEST_URL`].
#[cfg_attr(test, allow(dead_code))]
pub fn latest_url() -> String {
    std::env::var("INDIEDIT_UPDATE_URL")
        .ok()
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| LATEST_URL.to_string())
}

/// The numbers of a version, as in [0, 6, 1] for "0.6.1" (or "v0.6.1"); what
/// follows a "-" or "+" (0.7.0-beta) is left out. None if it isn't one.
fn numbers(version: &str) -> Option<Vec<u64>> {
    let version = version.trim().trim_start_matches(['v', 'V']);
    let core = version.split(['-', '+']).next().unwrap_or("");
    let numbers: Vec<u64> = core.split('.').map(|part| part.parse().ok()).collect::<Option<_>>()?;
    (!numbers.is_empty()).then_some(numbers)
}

/// Whether `candidate` is a later version than `current`: "0.10.0" is later
/// than "0.9.3", and "1.0" the same as "1.0.0". One that can't be read as a
/// version is never later.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (Some(a), Some(b)) = (numbers(candidate), numbers(current)) else { return false };
    let len = a.len().max(b.len());
    let padded = |v: &[u64]| (0..len).map(|i| v.get(i).copied().unwrap_or(0)).collect::<Vec<_>>();
    padded(&a) > padded(&b)
}

/// Read latest.json from `url`. This waits on the network (for up to 20
/// seconds), so it is to be run off the main thread, with
/// `gio::spawn_blocking`. The error is a sentence for the user.
///
/// Certificates are checked against the system's own, as the web browser's
/// are, and a proxy in HTTPS_PROXY or ALL_PROXY is used.
pub fn fetch(url: &str) -> Result<Latest, String> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    // Encryption by ring (Apache-2.0 and ISC). rustls now prefers aws-lc-rs,
    // for its post-quantum key exchange, but that is under the OpenSSL
    // license, which the GPL can't take, and a public version file has no
    // secret to keep from a future quantum computer.
    #[allow(deprecated)]
    let crypto = rustls::crypto::ring::default_provider();
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(std::sync::Arc::new(crypto))
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        // Over HTTPS only, every hop of a redirect included; plain HTTP
        // only to this computer (to try a latest.json out), and from there
        // no redirects at all.
        .https_only(!is_loopback(url))
        .max_redirects(if is_loopback(url) { 0 } else { 3 })
        .timeout_global(Some(TIME_ALLOWED))
        .user_agent(format!("indiEdit/{}", current_version()))
        .build()
        .into();
    let mut response = agent.get(url).call().map_err(describe)?;
    // (Only from this computer, where redirects aren't followed.)
    if response.status().is_redirection() {
        return Err("The address sends the request on elsewhere, which isn't followed from this computer.".to_string());
    }
    let text = response.body_mut().with_config().limit(MOST_BYTES).read_to_string().map_err(describe)?;
    let latest: Latest = serde_json::from_str(&text)
        .map_err(|e| format!("The server's answer isn't the version information expected ({e})."))?;
    if numbers(&latest.version).is_none() {
        return Err(format!("The server gives \u{201c}{}\u{201d} as the newest version, which isn't a version number.", latest.version));
    }
    Ok(latest)
}

/// Whether `url` is on this computer (http://127.0.0.1, localhost, [::1]).
fn is_loopback(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = if host.starts_with('[') { host.split(']').next().unwrap_or("").trim_start_matches('[') } else { host.split(':').next().unwrap_or("") };
    host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// What went wrong, as a sentence.
fn describe(error: ureq::Error) -> String {
    match error {
        ureq::Error::RequireHttpsOnly(_) => "The version information isn't offered over a secure connection (HTTPS).".to_string(),
        ureq::Error::TooManyRedirects => "The server sent the request on elsewhere too many times.".to_string(),
        ureq::Error::StatusCode(404) => "The server has no version information for indiEdit.".to_string(),
        ureq::Error::StatusCode(code) => format!("The server answered with error {code}."),
        ureq::Error::Timeout(_) => "The server didn't answer in time.".to_string(),
        ureq::Error::HostNotFound => "The server couldn't be found. Is the computer online?".to_string(),
        ureq::Error::ConnectionFailed => "The server couldn't be reached. Is the computer online?".to_string(),
        ureq::Error::BodyExceedsLimit(_) => "The server's answer is far longer than version information is.".to_string(),
        other => format!("{other}."),
    }
}

/// Seconds since 1970, now.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// What is remembered between checks. It's kept in update-check.json beside
/// the settings rather than in settings.toml, which the Preferences window
/// writes whole from what it read when it opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// When latest.json was last read, in seconds since 1970.
    pub last_check: Option<u64>,
    /// A newer version the user chose to skip, which the automatic check
    /// doesn't offer again.
    pub skipped: Option<String>,
}

impl State {
    fn file() -> PathBuf {
        crate::config::Settings::config_dir().join("update-check.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::file()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let file = Self::file();
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let written = serde_json::to_string_pretty(self).map_err(|e| e.to_string()).and_then(|text| crate::config::write_file(&file, &text).map_err(|e| e.to_string()));
        if let Err(e) = written {
            log::warn!("Could not save {}: {}", file.display(), e);
        }
    }

    /// Whether an automatic check is due at `now` (seconds since 1970): a day
    /// after the last, or straight away if the clock has gone back since.
    pub fn check_due(&self, now: u64) -> bool {
        match self.last_check {
            None => true,
            Some(last) => now < last || now - last >= CHECK_EVERY.as_secs(),
        }
    }

    /// Whether the automatic check offers `latest` to indiEdit `current`:
    /// it's later, and not the version the user chose to skip.
    pub fn offers(&self, latest: &Latest, current: &str) -> bool {
        is_newer(&latest.version, current) && self.skipped.as_deref() != Some(latest.version.as_str())
    }
}

/// For tests: answer one request on a local port with `status` and `body`,
/// giving the address of latest.json there, and (from the thread) the
/// request that came.
#[cfg(test)]
pub(crate) fn serve_once(status: &str, body: &str) -> (String, std::thread::JoinHandle<String>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/indiedit/latest.json", listener.local_addr().unwrap());
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut buf = [0u8; 1024];
        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = stream.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            request.extend_from_slice(&buf[..n]);
        }
        stream.write_all(reply.as_bytes()).unwrap();
        String::from_utf8_lossy(&request).into_owned()
    });
    (url, handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latest(version: &str) -> Latest {
        Latest { version: version.to_string(), url: String::new(), notes: String::new() }
    }

    #[test]
    fn later_versions() {
        assert!(is_newer("0.6.1", "0.6.0"));
        assert!(is_newer("0.10.0", "0.9.3"), "by number, not by text");
        assert!(is_newer("1.0", "0.99.99"));
        assert!(is_newer("v0.7.0", "0.6.1"));
        assert!(is_newer("0.7.0-beta", "0.6.1"));
        assert!(!is_newer("0.6.1", "0.6.1"));
        assert!(!is_newer("1.0", "1.0.0"));
        assert!(!is_newer("0.6.0", "0.6.1"));
        assert!(!is_newer("0.7.0-beta", "0.7.0"));
        assert!(!is_newer("soon", "0.6.1"));
        assert!(!is_newer("", "0.6.1"));
        assert!(!is_newer("0.7.x", "0.6.1"));
    }

    #[test]
    fn checks_once_a_day() {
        let day = 24 * 60 * 60;
        assert!(State::default().check_due(1_000_000));
        let state = State { last_check: Some(1_000_000), skipped: None };
        assert!(!state.check_due(1_000_000 + day - 1));
        assert!(state.check_due(1_000_000 + day));
        assert!(state.check_due(999_000), "the clock went back");
    }

    #[test]
    fn skipped_versions_are_not_offered() {
        let state = State { last_check: None, skipped: Some("0.7.0".to_string()) };
        assert!(!state.offers(&latest("0.7.0"), "0.6.1"));
        assert!(state.offers(&latest("0.7.1"), "0.6.1"), "a later one is");
        assert!(!State::default().offers(&latest("0.6.1"), "0.6.1"));
    }

    #[test]
    fn download_page() {
        let mut l = latest("0.7.0");
        assert_eq!(l.page(), DOWNLOAD_PAGE);
        l.url = "https://www.indomitusgroup.com/indiedit#download".to_string();
        assert_eq!(l.page(), "https://www.indomitusgroup.com/indiedit#download");
        l.url = "file:///etc/passwd".to_string();
        assert_eq!(l.page(), DOWNLOAD_PAGE, "only a web page is opened");
    }

    #[test]
    fn reads_the_format_of_the_other_applications() {
        // indiPDF's, as published.
        let text = r#"{
  "version": "2.6.1",
  "url": "https://www.indomitusgroup.com/indipdf#download",
  "notes": "indiPDF 2.6.1 draws pages at your screen's full resolution."
}"#;
        let l: Latest = serde_json::from_str(text).unwrap();
        assert_eq!(l.version, "2.6.1");
        assert_eq!(l.page(), "https://www.indomitusgroup.com/indipdf#download");
        assert!(l.notes.starts_with("indiPDF 2.6.1"));
        // Only the version is needed.
        let l: Latest = serde_json::from_str(r#"{"version": "0.7.0"}"#).unwrap();
        assert_eq!((l.url.as_str(), l.notes.as_str()), ("", ""));
    }

    #[test]
    fn only_https_leaves_this_computer() {
        assert_eq!(fetch("http://example.invalid/latest.json").unwrap_err(), "The version information isn't offered over a secure connection (HTTPS).");
        assert!(is_loopback("http://127.0.0.1:8000/x") && is_loopback("http://localhost/x") && is_loopback("http://[::1]:80/x"));
        assert!(!is_loopback("http://127.0.0.1.example.com/x") && !is_loopback("https://127.0.0.1/x") && !is_loopback("http://10.0.0.1/x"));
        assert!(!is_loopback("http://localhost@evil.example/x"), "a user name isn't the host");
        // A redirect from this computer (to plain HTTP elsewhere) isn't followed.
        let (url, server) = serve_once("302 Found\r\nLocation: http://example.invalid/latest.json", "");
        assert_eq!(fetch(&url).unwrap_err(), "The address sends the request on elsewhere, which isn't followed from this computer.");
        server.join().unwrap();
    }

    #[test]
    fn fetches_over_http() {
        let (url, server) = serve_once("200 OK", r#"{"version": "9.9.9", "url": "https://example.org/", "notes": "Everything."}"#);
        let got = fetch(&url).expect("read");
        assert_eq!(got, Latest { version: "9.9.9".into(), url: "https://example.org/".into(), notes: "Everything.".into() });
        let request = server.join().unwrap();
        assert!(request.starts_with("GET /indiedit/latest.json HTTP/1.1\r\n"), "{request}");
        // It says what's asking, and nothing more about the computer.
        assert!(request.to_ascii_lowercase().contains(&format!("user-agent: indiedit/{}\r\n", current_version())), "{request}");
        assert!(!request.to_ascii_lowercase().contains("cookie"));
    }

    #[test]
    fn says_what_went_wrong() {
        let (url, server) = serve_once("404 Not Found", "nothing here");
        assert_eq!(fetch(&url).unwrap_err(), "The server has no version information for indiEdit.");
        server.join().unwrap();

        let (url, server) = serve_once("200 OK", "<html>a web page</html>");
        assert!(fetch(&url).unwrap_err().starts_with("The server's answer isn't the version information expected"));
        server.join().unwrap();

        let (url, server) = serve_once("200 OK", r#"{"version": "latest"}"#);
        assert!(fetch(&url).unwrap_err().contains("isn't a version number"));
        server.join().unwrap();

        // Nothing listening.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert!(fetch(&format!("http://127.0.0.1:{port}/latest.json")).is_err());
    }
}
