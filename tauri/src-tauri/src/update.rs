//! Newer versions of Syphon: finding one, fetching its installer and handing over to Setup.
//! The words people see are the C# app's (`UpdateDownloadWindow`, `BackgroundUpdater`, `MainWindow.Platform`).
//!
//! Each release publishes `updates/latest.json` on the project's website. It names the installer, its size,
//! its SHA-256 and a signature made with the project's update key (`tauri signer`). An installer is run only
//! once all three match. The public half of that key is `updater.pub`; while it is empty nothing is offered.

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const FEED: &str = "https://haggaimakungo.github.io/syphon/updates/latest.json";
const RELEASES: &str = "https://github.com/HaggaiMakungo/syphon/releases";
pub const PUBLIC_KEY: &str = include_str!("../updater.pub");
const LARGEST: u64 = 2_000_000_000;
/// Where a release download may go on its way to the file.
pub const GITHUB: &[&str] = &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];
/// How often a running Syphon looks again, as the C# app did.
pub const EVERY: Duration = Duration::from_secs(12 * 60 * 60);

const INVALID: &str = "Invalid update metadata.";
const NOT_OURS: &str = "The update is not a matching Syphon release asset.";
const TOO_BIG: &str = "The update exceeded its expected size.";
const WRONG_SIZE: &str = "The update response does not match its expected size.";
const INTEGRITY: &str = "Update integrity check failed. Your installed version has not changed.";
const OUTSIDE: &str = "The update redirected outside GitHub's release service.";
const REDIRECTS: &str = "Too many update redirects.";
const CANCELLED: &str = "Update download cancelled. Your other downloads continue.";
const TIMED_OUT: &str = "The update download timed out. Your installed version has not changed; retry when the connection is available.";
const NO_CHECK: &str = "Syphon could not check for updates. Try again later.";
const NO_NEWER: &str = "No newer compatible release was found.";

#[derive(Deserialize)]
struct Feed {
    version: String,
    url: String,
    size: u64,
    sha256: String,
    signature: String,
    #[serde(default)]
    notes: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub version: semver::Version,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub signature: String,
    pub notes: String,
}

impl Offer {
    pub fn tag(&self) -> String {
        format!("v{}", self.version)
    }

    pub fn page(&self) -> String {
        format!("{RELEASES}/tag/{}", self.tag())
    }

    fn file_name(&self) -> String {
        format!("Syphon-Setup-{}-win-x64.exe", self.version)
    }
}

/// The feed's offer, if it is newer than `current` and not the version the person chose to skip.
pub fn read_feed(text: &str, current: &semver::Version, skipped: Option<&str>) -> Result<Option<Offer>, String> {
    let feed: Feed = serde_json::from_str(text).map_err(|_| INVALID)?;
    let version = semver::Version::parse(feed.version.trim().trim_start_matches('v')).map_err(|_| INVALID)?;
    let offer = Offer { version, url: feed.url, size: feed.size, sha256: feed.sha256.to_ascii_lowercase(), signature: feed.signature, notes: feed.notes };
    if offer.size == 0 || offer.size > LARGEST || offer.sha256.len() != 64 || !offer.sha256.bytes().all(|b| b.is_ascii_hexdigit()) || offer.signature.trim().is_empty() {
        return Err(INVALID.into());
    }
    if offer.url != format!("{RELEASES}/download/{}/{}", offer.tag(), offer.file_name()) {
        return Err(NOT_OURS.into());
    }
    let skipped = skipped.is_some_and(|s| s.trim_start_matches('v') == offer.version.to_string());
    Ok((offer.version > *current && !skipped).then_some(offer))
}

/// `tauri signer` writes both halves as base64 of minisign's own text.
fn unwrap_text(base64_text: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(base64_text.trim()).ok()?;
    String::from_utf8(bytes).ok()
}

/// Whether this copy can check signatures at all.
pub fn can_verify(key: &str) -> bool {
    unwrap_text(key).is_some_and(|text| minisign_verify::PublicKey::decode(&text).is_ok())
}

/// Size, SHA-256 and signature of a downloaded installer, all against the offer.
pub fn check_file(path: &Path, offer: &Offer, key: &str) -> Result<(), String> {
    let public = unwrap_text(key).and_then(|t| minisign_verify::PublicKey::decode(&t).ok()).ok_or(INTEGRITY)?;
    let signature = unwrap_text(&offer.signature).and_then(|t| minisign_verify::Signature::decode(&t).ok()).ok_or(INTEGRITY)?;
    let mut verifier = public.verify_stream(&signature).map_err(|_| INTEGRITY)?;
    let mut sha = Sha256::new();
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let (mut buffer, mut size) = (vec![0; 1 << 20], 0u64);
    loop {
        let read = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        size += read as u64;
        sha.update(&buffer[..read]);
        verifier.update(&buffer[..read]);
    }
    let hex: String = sha.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if size != offer.size || hex != offer.sha256 || verifier.finalize().is_err() {
        return Err(INTEGRITY.into());
    }
    Ok(())
}

/// A client whose redirects stay on `hosts`; `None` allows any (tests only).
pub fn client(hosts: Option<&'static [&'static str]>) -> reqwest::Client {
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            attempt.error(REDIRECTS)
        } else if hosts.is_some_and(|hosts| !attempt.url().host_str().is_some_and(|h| hosts.contains(&h))) {
            attempt.error(OUTSIDE)
        } else {
            attempt.follow()
        }
    });
    reqwest::Client::builder()
        .redirect(policy)
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .user_agent(concat!("Syphon/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("an HTTP client")
}

fn network(error: reqwest::Error) -> String {
    if error.is_timeout() {
        return TIMED_OUT.into();
    }
    // A redirect refused by the policy carries the policy's own words.
    let text = format!("{error:?}");
    [OUTSIDE, REDIRECTS].into_iter().find(|m| text.contains(m)).map_or_else(|| error.to_string(), String::from)
}

pub async fn fetch_feed(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let response = client.get(url).send().await.map_err(network)?.error_for_status().map_err(network)?;
    response.text().await.map_err(network)
}

/// Downloads the offer's installer into `dir` and checks it. A part file never counts as the installer.
pub async fn fetch_installer(client: &reqwest::Client, offer: &Offer, key: &str, dir: &Path, cancel: &CancellationToken, progress: impl Fn(u64)) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let done = dir.join(offer.file_name());
    if done.is_file() && check_file(&done, offer, key).is_ok() {
        progress(offer.size);
        return Ok(done);
    }
    let _ = std::fs::remove_file(&done);
    let part = dir.join(format!("{}.part", offer.file_name()));
    let result = async {
        let mut response = client.get(&offer.url).send().await.map_err(network)?.error_for_status().map_err(network)?;
        if response.content_length().is_some_and(|length| length != offer.size) {
            return Err(WRONG_SIZE.to_string());
        }
        let mut file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        let mut received = 0u64;
        loop {
            let chunk = tokio::select! {
                _ = cancel.cancelled() => return Err(CANCELLED.to_string()),
                chunk = response.chunk() => chunk.map_err(network)?,
            };
            let Some(chunk) = chunk else { break };
            received += chunk.len() as u64;
            if received > offer.size {
                return Err(TOO_BIG.into());
            }
            file.write_all(&chunk).map_err(|e| e.to_string())?;
            progress(received);
        }
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        if received != offer.size {
            return Err(WRONG_SIZE.into());
        }
        check_file(&part, offer, key)?;
        std::fs::rename(&part, &done).map_err(|e| e.to_string())?;
        Ok(done.clone())
    }
    .await;
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// Setup's arguments for a quiet update of the copy in `root`, which then opens again as it was.
pub fn setup_args(root: &Path, machine: bool, open: bool) -> String {
    format!(
        "/S /UPDATE /NS /R /ARGS {} {} /D={}",
        if open { "--open" } else { "--background" },
        if machine { "/AllUsers" } else { "/CurrentUser" },
        root.display()
    )
}

/// Whether the copy in `root` is installed for everyone, which needs administrator approval to change.
pub fn machine_wide(root: &Path) -> bool {
    let root = root.to_string_lossy().to_lowercase();
    ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .any(|folder| root.starts_with(&format!("{}\\", folder.to_lowercase().trim_end_matches('\\'))))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    Idle,
    Checking,
    Available,
    Downloading,
    Ready,
    Failed,
    Installing,
}

struct Inner {
    phase: Phase,
    offer: Option<Offer>,
    file: Option<PathBuf>,
    received: u64,
    message: String,
    cancel: Option<CancellationToken>,
}

/// What the app knows about updates, shared by the timer, the tray and the windows.
pub struct Updates {
    inner: Mutex<Inner>,
    current: semver::Version,
    key: &'static str,
    feed: String,
    hosts: Option<&'static [&'static str]>,
    dir: PathBuf,
    notify: Box<dyn Fn(Value) + Send + Sync>,
}

impl Updates {
    pub fn new(feed: &str, key: &'static str, hosts: Option<&'static [&'static str]>, dir: PathBuf, notify: impl Fn(Value) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner { phase: Phase::Idle, offer: None, file: None, received: 0, message: String::new(), cancel: None }),
            current: semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("the package version"),
            key,
            feed: feed.into(),
            hosts,
            dir,
            notify: Box::new(notify),
        })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn view(&self) -> Value {
        let inner = self.inner();
        let phase = format!("{:?}", inner.phase).to_lowercase();
        let offer = inner.offer.as_ref();
        json!({
            "phase": phase,
            "current": self.current.to_string(),
            "version": offer.map(|o| o.version.to_string()),
            "tag": offer.map(Offer::tag),
            "page": offer.map(Offer::page),
            "notes": offer.map(|o| o.notes.clone()),
            "received": inner.received,
            "total": offer.map(|o| o.size),
            "message": inner.message,
        })
    }

    fn set(&self, change: impl FnOnce(&mut Inner)) {
        change(&mut self.inner());
        (self.notify)(self.view());
    }

    /// Looks for a newer release. `manual` also reports "nothing newer" and failures in words.
    pub async fn check(&self, skipped: Option<String>, manual: bool) -> Value {
        if !can_verify(self.key) {
            self.set(|i| i.message = if manual { NO_CHECK.into() } else { String::new() });
            return self.view();
        }
        {
            let mut inner = self.inner();
            // A download or a ready installer is not thrown away by a timer.
            if matches!(inner.phase, Phase::Checking | Phase::Downloading | Phase::Ready | Phase::Installing) {
                drop(inner);
                return self.view();
            }
            inner.phase = Phase::Checking;
        }
        // The windows learn a new check began, so a prompt put off until then can come back.
        (self.notify)(self.view());
        let client = client(None);
        let found = fetch_feed(&client, &self.feed).await.and_then(|text| read_feed(&text, &self.current, if manual { None } else { skipped.as_deref() }));
        self.set(|i| match found {
            Ok(Some(offer)) => {
                i.phase = Phase::Available;
                i.message = format!("Syphon {} is available", offer.tag());
                i.offer = Some(offer);
            }
            Ok(None) => {
                i.phase = Phase::Idle;
                i.offer = None;
                i.message = if manual { NO_NEWER.into() } else { String::new() };
            }
            Err(_) => {
                i.phase = if i.offer.is_some() { Phase::Available } else { Phase::Idle };
                i.message = if manual { NO_CHECK.into() } else { String::new() };
            }
        });
        self.view()
    }

    /// Fetches and checks the installer for the current offer.
    pub async fn download(&self) -> Value {
        let (offer, cancel) = {
            let mut inner = self.inner();
            let Some(offer) = inner.offer.clone().filter(|_| matches!(inner.phase, Phase::Available | Phase::Failed)) else {
                drop(inner);
                return self.view();
            };
            let cancel = CancellationToken::new();
            inner.phase = Phase::Downloading;
            inner.received = 0;
            inner.message = "Downloading update…".into();
            inner.cancel = Some(cancel.clone());
            (offer, cancel)
        };
        (self.notify)(self.view());
        let client = client(self.hosts);
        let last = Mutex::new(std::time::Instant::now());
        let result = fetch_installer(&client, &offer, self.key, &self.dir, &cancel, |received| {
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            self.inner().received = received;
            // Twice a second is enough for a progress bar.
            if last.elapsed() >= Duration::from_millis(500) {
                *last = std::time::Instant::now();
                (self.notify)(self.view());
            }
        })
        .await;
        self.set(|i| {
            i.cancel = None;
            match result {
                Ok(file) => {
                    i.phase = Phase::Ready;
                    i.received = offer.size;
                    i.file = Some(file);
                    i.message = "Update verified. Preparing installation…".into();
                }
                Err(why) => {
                    i.phase = Phase::Failed;
                    i.message = if why == CANCELLED { why } else { format!("Update could not finish. {why}") };
                }
            }
        });
        self.view()
    }

    pub fn cancel(&self) {
        if let Some(cancel) = self.inner().cancel.take() {
            cancel.cancel();
        }
    }

    /// "Remind me later": the offer stays, the prompt goes until the next check.
    pub fn later(&self) {
        self.set(|i| {
            if i.phase == Phase::Available {
                i.message.clear();
            }
        });
    }

    /// Forgets the offer, after the person chose to skip it.
    pub fn forget(&self) {
        self.cancel();
        self.set(|i| {
            i.phase = Phase::Idle;
            i.offer = None;
            i.file = None;
            i.message.clear();
        });
    }

    /// Starts Setup on the verified installer. The caller quits Syphon straight after, so Setup can replace it.
    pub fn install(&self, root: &Path, open: bool) -> Result<(), String> {
        let (file, offer) = {
            let inner = self.inner();
            match (&inner.file, &inner.offer, inner.phase) {
                (Some(file), Some(offer), Phase::Ready) => (file.clone(), offer.clone()),
                _ => return Err("Download the update first.".into()),
            }
        };
        // Checked again: the file sat in a temporary folder since it was downloaded.
        if let Err(why) = check_file(&file, &offer, self.key) {
            self.set(|i| {
                i.phase = Phase::Failed;
                i.file = None;
                i.message = format!("Update could not finish. {why}");
            });
            return Err(why);
        }
        start_setup(&file, &setup_args(root, machine_wide(root), open)).map_err(|e| format!("Update could not finish. {e}"))?;
        self.set(|i| {
            i.phase = Phase::Installing;
            i.message = "Update verified. Windows may now ask for administrator approval. Syphon stays open if approval is declined.".into();
        });
        Ok(())
    }
}

#[cfg(windows)]
fn start_setup(file: &Path, args: &str) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // As this user: Setup asks for approval itself when the copy is installed for everyone.
    std::process::Command::new(file).raw_arg(args).env("__COMPAT_LAYER", "RunAsInvoker").spawn().map(drop)
}

#[cfg(not(windows))]
fn start_setup(_: &Path, _: &str) -> std::io::Result<()> {
    Err(std::io::Error::other("Updates are only installed on Windows."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    // A throwaway key made with `tauri signer generate` for these tests only, and its signature of FIXTURE.
    const TEST_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEFCQ0U2MUNCQURBNkE4ODMKUldTRHFLYXR5MkhPcTVjM3RTdVppYk5LTWpNNGtINnNXa1J4WDRNdkpwb3Z4WHcvT3Z3cTZFVngK";
    const FIXTURE: &[u8] = b"Syphon update test file\n";
    const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVTRHFLYXR5MkhPcTBIRnAyRzROd0JXeTFzc3hrNmFlYTVENFNlL3N0bjRIL2M1NmdINERVM1VSdXJOSEJFaXovZEh4WUw4Y2ppRlBOZSt1b3FVQUxiY2lzNmQ0N2d2N3dRPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3MzU0NTA5CWZpbGU6Zml4dHVyZS5iaW4KeFRpTnVkMXRMWGtSemlRamgrNlVnY3ZtQkJ0NzNGMEpSd3I3TDVxMjZXYU94bjdybmYwelREUnZhcU9RcTZQelh0MGVIZGwyQW0yN285TTZVRW5DQ1E9PQo=";

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    fn v(text: &str) -> semver::Version {
        semver::Version::parse(text).unwrap()
    }

    fn feed(version: &str) -> String {
        json!({ "version": version, "url": format!("{RELEASES}/download/v{version}/Syphon-Setup-{version}-win-x64.exe"),
            "size": FIXTURE.len(), "sha256": sha(FIXTURE), "signature": SIGNATURE, "notes": "Fixes." }).to_string()
    }

    fn offer() -> Offer {
        read_feed(&feed("0.2.0-beta.2"), &v("0.2.0-beta.1"), None).unwrap().unwrap()
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("syphon-update-test-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Serves `body` once per connection, `times` times, with `length` as its stated size.
    fn serve(body: Vec<u8>, length: usize, times: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().take(times) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
                let _ = stream.write_all(&body);
            }
        });
        url
    }

    #[test]
    fn the_shipped_key_can_check_signatures() {
        assert!(can_verify(PUBLIC_KEY), "updater.pub must hold the public key from `tauri signer generate`");
    }

    #[test]
    fn newer_versions_are_offered_and_others_are_not() {
        assert_eq!(offer().version, v("0.2.0-beta.2"));
        assert_eq!(offer().page(), "https://github.com/HaggaiMakungo/syphon/releases/tag/v0.2.0-beta.2");
        assert!(read_feed(&feed("0.2.0-beta.1"), &v("0.2.0-beta.1"), None).unwrap().is_none());
        assert!(read_feed(&feed("0.1.9"), &v("0.2.0-beta.1"), None).unwrap().is_none());
        assert!(read_feed(&feed("0.2.0"), &v("0.2.0-beta.1"), None).unwrap().is_some());
        // Skipped, it is not offered again; a later one is.
        assert!(read_feed(&feed("0.2.0-beta.2"), &v("0.2.0-beta.1"), Some("v0.2.0-beta.2")).unwrap().is_none());
        assert!(read_feed(&feed("0.2.0-beta.3"), &v("0.2.0-beta.1"), Some("0.2.0-beta.2")).unwrap().is_some());
    }

    #[test]
    fn only_syphon_release_installers_are_accepted() {
        let mut other = serde_json::from_str::<Value>(&feed("0.2.0-beta.2")).unwrap();
        other["url"] = json!("https://example.com/Syphon-Setup-0.2.0-beta.2-win-x64.exe");
        assert_eq!(read_feed(&other.to_string(), &v("0.2.0-beta.1"), None), Err(NOT_OURS.into()));
        other["url"] = json!(format!("{RELEASES}/download/v0.2.0-beta.3/Syphon-Setup-0.2.0-beta.2-win-x64.exe"));
        assert_eq!(read_feed(&other.to_string(), &v("0.2.0-beta.1"), None), Err(NOT_OURS.into()));
        for (field, bad) in [("sha256", json!("abc")), ("size", json!(0)), ("size", json!(LARGEST + 1)), ("signature", json!(" ")), ("version", json!("soon"))] {
            let mut broken = serde_json::from_str::<Value>(&feed("0.2.0-beta.2")).unwrap();
            broken[field] = bad;
            assert_eq!(read_feed(&broken.to_string(), &v("0.2.0-beta.1"), None), Err(INVALID.into()), "{field}");
        }
        assert_eq!(read_feed("<html>", &v("0.2.0-beta.1"), None), Err(INVALID.into()));
    }

    #[test]
    fn a_file_must_match_size_checksum_and_signature() {
        let dir = temp("check");
        let file = dir.join("setup.exe");
        std::fs::write(&file, FIXTURE).unwrap();
        assert!(can_verify(TEST_KEY));
        assert!(!can_verify(""));
        assert_eq!(check_file(&file, &offer(), TEST_KEY), Ok(()));
        // One changed byte, with a checksum to match it, still fails on the signature.
        let mut changed = FIXTURE.to_vec();
        changed[0] ^= 1;
        std::fs::write(&file, &changed).unwrap();
        let forged = Offer { sha256: sha(&changed), ..offer() };
        assert_eq!(check_file(&file, &forged, TEST_KEY), Err(INTEGRITY.into()));
        std::fs::write(&file, FIXTURE).unwrap();
        assert_eq!(check_file(&file, &Offer { sha256: "0".repeat(64), ..offer() }, TEST_KEY), Err(INTEGRITY.into()));
        assert_eq!(check_file(&file, &offer(), ""), Err(INTEGRITY.into()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn the_installer_is_downloaded_and_checked() {
        let dir = temp("fetch");
        let url = serve(FIXTURE.to_vec(), FIXTURE.len(), 1);
        let offer = Offer { url, ..offer() };
        let seen = Mutex::new(0);
        let file = fetch_installer(&client(None), &offer, TEST_KEY, &dir, &CancellationToken::new(), |n| *seen.lock().unwrap() = n).await.unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), FIXTURE);
        assert_eq!(*seen.lock().unwrap(), FIXTURE.len() as u64);
        // Already there and good: not fetched again (the server has gone).
        assert_eq!(fetch_installer(&client(None), &offer, TEST_KEY, &dir, &CancellationToken::new(), |_| {}).await, Ok(file));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_bad_download_leaves_nothing_behind() {
        let dir = temp("bad");
        let mut wrong = FIXTURE.to_vec();
        wrong[3] ^= 1;
        let offer_for = |url: String| Offer { url, ..offer() };
        let result = fetch_installer(&client(None), &offer_for(serve(wrong, FIXTURE.len(), 1)), TEST_KEY, &dir, &CancellationToken::new(), |_| {}).await;
        assert_eq!(result, Err(INTEGRITY.into()));
        let result = fetch_installer(&client(None), &offer_for(serve(FIXTURE.to_vec(), FIXTURE.len() + 1, 1)), TEST_KEY, &dir, &CancellationToken::new(), |_| {}).await;
        assert_eq!(result, Err(WRONG_SIZE.into()));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn downloads_stay_on_github() {
        // The first address is the offer's own; a redirect elsewhere than GitHub's release hosts is refused.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut stream = listener.incoming().next().unwrap().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            let _ = write!(stream, "HTTP/1.1 302 Found\r\nLocation: http://example.invalid/setup.exe\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        });
        assert_eq!(fetch_feed(&client(Some(GITHUB)), &url).await, Err(OUTSIDE.into()));
    }

    #[tokio::test]
    async fn checking_offers_a_newer_version_and_reports_when_asked() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let updates = Updates::new(&serve(feed("0.2.0-beta.99").into_bytes(), feed("0.2.0-beta.99").len(), 1), TEST_KEY, None, temp("state"), move |v| log.lock().unwrap().push(v));
        let view = updates.check(None, false).await;
        assert_eq!((view["phase"].as_str(), view["tag"].as_str()), (Some("available"), Some("v0.2.0-beta.99")));
        assert_eq!(view["message"], "Syphon v0.2.0-beta.99 is available");
        assert!(!seen.lock().unwrap().is_empty());

        let quiet = Updates::new(&serve(feed("0.0.1").into_bytes(), feed("0.0.1").len(), 2), TEST_KEY, None, temp("none"), |_| {});
        assert_eq!(quiet.check(None, false).await["message"], "");
        assert_eq!(quiet.check(None, true).await["message"], NO_NEWER);

        let down = Updates::new("http://127.0.0.1:9/latest.json", TEST_KEY, None, temp("down"), |_| {});
        assert_eq!(down.check(None, true).await["message"], NO_CHECK);
        assert_eq!(down.view()["phase"], "idle");
    }

    #[tokio::test]
    async fn without_a_key_nothing_is_offered() {
        let updates = Updates::new(&serve(feed("9.0.0").into_bytes(), feed("9.0.0").len(), 1), "", None, temp("nokey"), |_| {});
        assert_eq!(updates.check(None, false).await["phase"], "idle");
    }

    #[test]
    fn setup_is_told_to_update_quietly_and_reopen() {
        let root = Path::new(r"C:\Users\Someone\AppData\Local\Syphon");
        assert_eq!(setup_args(root, false, true), r"/S /UPDATE /NS /R /ARGS --open /CurrentUser /D=C:\Users\Someone\AppData\Local\Syphon");
        assert_eq!(setup_args(Path::new(r"C:\Program Files\Syphon"), true, false), r"/S /UPDATE /NS /R /ARGS --background /AllUsers /D=C:\Program Files\Syphon");
        if let Ok(programs) = std::env::var("ProgramFiles") {
            assert!(machine_wide(&Path::new(&programs).join("Syphon")));
        }
        assert!(!machine_wide(root));
    }
}
