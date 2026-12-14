//! Rust port of Syphon's HTTP segment engine (spike).
//!
//! Mirrors the C# `HttpDownloadEngine` / `DownloadCoordinator` segment path:
//! strict range probing, identical segment split, per-segment part files that
//! are checked against hashed checkpoints, bounded retries, SHA-256 over the assembled
//! file, and a no-overwrite publish. Not ported: queue, scheduling, bandwidth
//! limits, disk-space guard, Mark-of-the-Web, media.

pub mod testserver;
mod checkpoint;
mod context;
mod limiter;
mod transfer;
pub use checkpoint::{Block, Segment};
pub use context::{Cookie, RequestContext};
pub use limiter::{Limiter, MAXIMUM_RATE, RATE_LIMIT_MESSAGE};
pub use transfer::{probe_size, request_range, segment_path, transfer, Checkpoint, ResponseInfo, Sink};

use reqwest::{header, Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    InvalidRequest,
    DestinationExists,
    HttpStatus(u16),
    UnexpectedResponse,
    Timeout,
    IncompleteResponse,
    Network,
    /// The certificate or the TLS handshake could not be trusted.
    SecureConnection,
    FileSystem,
    /// The server changed the file or returned incompatible ranges: restart fresh.
    ServerChanged,
    Cancelled,
    /// FFmpeg, FFprobe or yt-dlp did not finish its job.
    MediaTool,
}

#[derive(Debug, Clone)]
pub struct DownloadError {
    pub failure: Failure,
    pub message: String,
    /// Trying again later may succeed.
    pub transient: bool,
    /// The wait the server asked for.
    pub retry_after: Option<Duration>,
    /// A short stable name for the failure, kept with the task.
    pub code: Option<String>,
    /// Detail for the task's diagnostics, in place of the message.
    pub diagnostic: Option<String>,
}

impl DownloadError {
    pub fn new(failure: Failure, message: impl Into<String>) -> Self {
        Self { failure, message: message.into(), transient: false, retry_after: None, code: None, diagnostic: None }
    }
}
impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.failure, self.message)
    }
}
impl std::error::Error for DownloadError {}
impl From<std::io::Error> for DownloadError {
    fn from(e: std::io::Error) -> Self {
        Self::new(Failure::FileSystem, format!("The file could not be saved: {e}"))
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    pub connections: usize,
    pub segmentation_threshold: u64,
    pub max_retries: u32,
    pub connect_timeout: Duration,
    pub header_timeout: Duration,
    pub body_idle_timeout: Duration,
    pub retry_base_delay: Duration,
    pub retry_max_delay: Duration,
    pub max_server_retry_delay: Duration,
    /// Start with two connections and grow while they make progress; back off when refused.
    pub adaptive: bool,
    /// Fewer live connections than segments, as after a failed attempt.
    pub max_active: Option<usize>,
    /// Retries for one range while others progress, when `max_retries` leaves none to the transfer.
    pub range_retries: u32,
    /// Speed limits and the per-server cap, shared across downloads, and the task they count against.
    pub limiter: Option<(Arc<Limiter>, uuid::Uuid)>,
    pub connections_per_origin: usize,
    /// The browser's sign-in, sent only to the origin it came from.
    pub context: Option<Arc<RequestContext>>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            connections: 4,
            segmentation_threshold: 16 * 1024 * 1024,
            max_retries: 5,
            connect_timeout: Duration::from_secs(10),
            header_timeout: Duration::from_secs(20),
            body_idle_timeout: Duration::from_secs(30),
            retry_base_delay: Duration::from_secs(1),
            retry_max_delay: Duration::from_secs(30),
            max_server_retry_delay: Duration::from_secs(300),
            adaptive: false,
            max_active: None,
            range_retries: 0,
            limiter: None,
            connections_per_origin: 4,
            context: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub received: u64,
    pub total: Option<u64>,
}

#[derive(Debug)]
pub struct Outcome {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
    pub connections: usize,
    /// Bytes already on disk from an earlier run that this run did not fetch again.
    pub resumed_bytes: u64,
}

enum Probe {
    Ranged { total: u64, etag: String, info: ResponseInfo, digest: Option<String> },
    Stream(Response),
}

enum Attempt {
    Transient { failure: Failure, message: String, retry_after: Option<Duration> },
    Fatal(DownloadError),
}
impl From<DownloadError> for Attempt {
    fn from(e: DownloadError) -> Self {
        Attempt::Fatal(e)
    }
}
impl From<std::io::Error> for Attempt {
    fn from(e: std::io::Error) -> Self {
        Attempt::Fatal(e.into())
    }
}

pub fn validate_url(url: &str) -> Result<reqwest::Url, DownloadError> {
    let parsed = reqwest::Url::parse(url).map_err(|_| DownloadError::new(Failure::InvalidRequest, "Paste a full http or https link."))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(DownloadError::new(Failure::InvalidRequest, "Only http and https links can be downloaded."));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(DownloadError::new(Failure::InvalidRequest, "Links with embedded credentials are not allowed."));
    }
    Ok(parsed)
}

/// Same split as the C# coordinator: division before multiplication, remainder spread over the first segments.
pub fn plan_segments(total: u64, count: u64) -> Vec<(u64, u64)> {
    (0..count)
        .map(|i| {
            let start = total / count * i + i.min(total % count);
            let size = total / count + if i < total % count { 1 } else { 0 };
            (start, size)
        })
        .collect()
}

struct Paths {
    state: PathBuf,
    part: PathBuf,
}
impl Paths {
    fn new(dest: &Path) -> Result<Self, DownloadError> {
        let name = dest.file_name().and_then(|n| n.to_str());
        let dir = dest.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let Some(name) = name else {
            return Err(DownloadError::new(Failure::InvalidRequest, "Choose a destination filename."));
        };
        Ok(Self { state: dir.join(format!(".{name}.syphon-state")), part: dir.join(format!(".{name}.syphon-part")) })
    }
}

fn client(opts: &Options) -> Result<Client, DownloadError> {
    Client::builder()
        .connect_timeout(opts.connect_timeout)
        // Followed by hand in `send`, so each hop gets only the headers it may have.
        .redirect(reqwest::redirect::Policy::none())
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .build()
        .map_err(|e| DownloadError::new(Failure::Network, e.to_string()))
}

fn net_error(e: &reqwest::Error) -> Attempt {
    // A certificate or handshake failure does not get better by waiting.
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(error) = source {
        let detail = format!("{error:?}");
        if ["InvalidCertificate", "InvalidMessage", "AlertReceived"].iter().any(|marker| detail.contains(marker)) {
            return DownloadError::new(Failure::SecureConnection, format!("A secure connection could not be established: {error}")).into();
        }
        source = error.source();
    }
    let failure = if e.is_timeout() { Failure::Timeout } else { Failure::Network };
    Attempt::Transient { failure, message: e.to_string(), retry_after: None }
}

fn encoding_ok(resp: &Response) -> bool {
    resp.headers()
        .get(header::CONTENT_ENCODING)
        .map(|v| v.to_str().map(|s| s.eq_ignore_ascii_case("identity")).unwrap_or(false))
        .unwrap_or(true)
}

fn strong_etag(resp: &Response) -> Option<String> {
    let tag = resp.headers().get(header::ETAG)?.to_str().ok()?;
    (!tag.starts_with("W/") && tag.len() > 1).then(|| tag.to_string())
}

/// `bytes a-b/total`
fn parse_content_range(value: &str) -> Option<(u64, u64, u64)> {
    let rest = value.strip_prefix("bytes ")?;
    let (range, total) = rest.split_once('/')?;
    let (from, to) = range.split_once('-')?;
    Some((from.parse().ok()?, to.parse().ok()?, total.parse().ok()?))
}

const MOST_REDIRECTS: usize = 10;

/// Where a redirect leads, if it may be followed.
fn next_hop(current: &reqwest::Url, location: &str) -> Result<reqwest::Url, DownloadError> {
    let next = current.join(location).map_err(|_| bad_redirects())?;
    validate_url(next.as_str())?;
    if current.scheme() == "https" && next.scheme() != "https" {
        return Err(DownloadError::new(Failure::UnexpectedResponse, "The server tried to redirect a secure download to an insecure connection."));
    }
    Ok(next)
}

fn bad_redirects() -> DownloadError {
    DownloadError::new(Failure::UnexpectedResponse, "The server returned an invalid or excessive redirect chain.")
}

async fn send(client: &Client, url: &str, range: Option<(u64, u64)>, if_range: Option<&str>, opts: &Options) -> Result<Response, Attempt> {
    let mut current = validate_url(url)?;
    for redirect in 0.. {
        let mut request = client.get(current.clone()).header(header::ACCEPT_ENCODING, "identity");
        let mut agent = "Syphon/0.1";
        if let Some(context) = &opts.context {
            let (signed, browser) = context.apply(request, &current);
            request = signed;
            agent = browser.unwrap_or(agent);
        }
        request = request.header(header::USER_AGENT, agent);
        if let Some((a, b)) = range {
            request = request.header(header::RANGE, format!("bytes={a}-{b}"));
            if let Some(tag) = if_range {
                request = request.header(header::IF_RANGE, tag);
            }
        }
        let response = match tokio::time::timeout(opts.header_timeout, request.send()).await {
            Err(_) => return Err(Attempt::Transient { failure: Failure::Timeout, message: "The server is taking too long to respond.".into(), retry_after: None }),
            Ok(Err(e)) => return Err(net_error(&e)),
            Ok(Ok(r)) => r,
        };
        if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        let location = response.headers().get(header::LOCATION).map(|l| String::from_utf8_lossy(l.as_bytes()).into_owned());
        match location {
            Some(location) if redirect < MOST_REDIRECTS => current = next_hop(&current, &location)?,
            _ => break,
        }
    }
    Err(bad_redirects().into())
}

/// 408/429/5xx retry; other 4xx fail; mirrors `CheckSegmentStatus`.
fn check_status(resp: &Response, opts: &Options) -> Result<(), Attempt> {
    let code = resp.status().as_u16();
    if matches!(code, 408 | 429 | 500 | 502 | 503 | 504) {
        let delay = resp
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        if delay.is_some_and(|d| d > opts.max_server_retry_delay) {
            return Err(DownloadError::new(Failure::UnexpectedResponse, "The server asked for a longer wait than automatic retries allow. Resume later.").into());
        }
        return Err(Attempt::Transient { failure: Failure::HttpStatus(code), message: format!("HTTP {code}"), retry_after: delay });
    }
    if code >= 400 && code != 416 {
        return Err(DownloadError::new(Failure::HttpStatus(code), format!("The server returned HTTP {code}.")).into());
    }
    Ok(())
}

async fn probe(client: &Client, url: &str, opts: &Options) -> Result<Probe, DownloadError> {
    let mut failures = 0;
    loop {
        let result = async {
            let resp = send(client, url, Some((0, 0)), None, opts).await?;
            check_status(&resp, opts)?;
            match resp.status() {
                StatusCode::PARTIAL_CONTENT => {
                    let range = resp.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(parse_content_range);
                    let etag = strong_etag(&resp);
                    let length = resp.content_length();
                    match (range, etag) {
                        (Some((0, 0, total)), Some(etag)) if encoding_ok(&resp) && length == Some(1) && total > 0 => {
                            let digest = transfer::declared_sha256(&resp);
                            Ok(Probe::Ranged { total, etag, info: transfer::ResponseInfo::of(&resp), digest })
                        }
                        // Ranges without a strong validator cannot be trusted for resume: fetch plainly.
                        _ => Ok(Probe::Stream(send(client, url, None, None, opts).await?)),
                    }
                }
                StatusCode::OK => Ok(Probe::Stream(resp)),
                // Empty files answer a range request with 416.
                StatusCode::RANGE_NOT_SATISFIABLE => Ok(Probe::Stream(send(client, url, None, None, opts).await?)),
                other => Err(DownloadError::new(Failure::HttpStatus(other.as_u16()), format!("The server returned HTTP {}.", other.as_u16())).into()),
            }
        }
        .await;
        match result {
            Ok(p) => return Ok(p),
            Err(Attempt::Fatal(e)) => return Err(e),
            Err(Attempt::Transient { failure, message, retry_after }) => {
                failures += 1;
                if failures > opts.max_retries {
                    return Err(gave_up(failure, format!("The network transfer failed: {message}"), retry_after));
                }
                tokio::time::sleep(backoff(opts, failures, retry_after)).await;
            }
        }
    }
}

/// A transient failure that outlasted this transfer's retries.
fn gave_up(failure: Failure, message: String, retry_after: Option<Duration>) -> DownloadError {
    DownloadError { transient: true, retry_after, ..DownloadError::new(failure, message) }
}

fn backoff(opts: &Options, failures: u32, retry_after: Option<Duration>) -> Duration {
    retry_after.unwrap_or_else(|| (opts.retry_base_delay * 2u32.saturating_pow(failures - 1)).min(opts.retry_max_delay))
}

pub type ProgressFn = Arc<dyn Fn(Progress) + Send + Sync>;

/// Joins the segment files into `part` and returns the SHA-256 of the result.
fn assemble(segments: &[Segment], part: &Path, total: u64) -> Result<String, DownloadError> {
    let mut ordered = segments.to_vec();
    ordered.sort_by_key(|s| s.start);
    let mut out = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(part)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut written = 0u64;
    for segment in &ordered {
        let mut input = std::fs::File::open(segment_path(part, segment.index))?;
        if input.metadata()?.len() != segment.length {
            return Err(DownloadError::new(Failure::IncompleteResponse, "A downloaded part is the wrong size."));
        }
        loop {
            let n = input.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
            out.write_all(&buffer[..n])?;
            written += n as u64;
        }
    }
    if written != total {
        return Err(DownloadError::new(Failure::IncompleteResponse, "The assembled file is the wrong size."));
    }
    out.sync_all()?;
    Ok(hex::encode(hasher.finalize()))
}

fn hash_file(path: &Path) -> Result<String, DownloadError> {
    let mut input = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            return Ok(hex::encode(hasher.finalize()));
        }
        hasher.update(&buffer[..n]);
    }
}

/// No-overwrite publish: a hard link fails if the destination appeared meanwhile.
pub fn publish_new_file(part: &Path, destination: &Path) -> Result<(), DownloadError> {
    match std::fs::hard_link(part, destination) {
        Ok(()) => {
            let _ = std::fs::remove_file(part);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(DownloadError::new(Failure::DestinationExists, "A file appeared at the destination. It has been preserved."))
        }
        // Drives without hard links (FAT32, exFAT) get a move that also refuses to replace.
        Err(_) => match move_without_replacing(part, destination) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(DownloadError::new(Failure::DestinationExists, "A file appeared at the destination. It has been preserved."))
            }
            other => Ok(other?),
        },
    }
}

/// Renames `from` to `to`, failing with `AlreadyExists` rather than replacing a file there.
#[cfg(windows)]
pub fn move_without_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
    let wide = |p: &Path| p.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    // Without MOVEFILE_REPLACE_EXISTING this fails if `to` exists, atomically.
    match unsafe { MoveFileExW(wide(from).as_ptr(), wide(to).as_ptr(), MOVEFILE_WRITE_THROUGH) } {
        0 => Err(std::io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Elsewhere a hard link is the no-replace primitive, and every Unix file system here has one.
#[cfg(not(windows))]
pub fn move_without_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::hard_link(from, to)?;
    std::fs::remove_file(from)
}

/// The standalone downloader's resume record, kept next to the destination.
#[derive(Serialize, Deserialize, Default)]
struct Saved {
    url: String,
    checkpoint: Checkpoint,
}

struct FileSink {
    url: String,
    state: PathBuf,
    progress: ProgressFn,
    total: Mutex<Option<u64>>,
}

impl Sink for FileSink {
    fn commit(&self, checkpoint: &Checkpoint) -> std::io::Result<()> {
        *self.total.lock().unwrap_or_else(|e| e.into_inner()) = checkpoint.total;
        let saved = Saved { url: self.url.clone(), checkpoint: checkpoint.clone() };
        let temporary = self.state.with_extension("syphon-state-new");
        std::fs::write(&temporary, serde_json::to_vec(&saved)?)?;
        std::fs::rename(temporary, &self.state)
    }
    fn progress(&self, received: u64, _connections: u32) {
        (self.progress)(Progress { received, total: *self.total.lock().unwrap_or_else(|e| e.into_inner()) })
    }
}

fn clear(paths: &Paths) {
    // Segment indexes are small and dense; stop at the first gap past any plan this engine makes.
    for index in 0..64 {
        let _ = std::fs::remove_file(segment_path(&paths.part, index));
    }
    let _ = std::fs::remove_file(&paths.part);
    let _ = std::fs::remove_file(&paths.state);
}

/// Drops bytes written after the last commit. `None` when the files no longer cover the checkpoint.
fn trimmed(checkpoint: Checkpoint, part: &Path) -> Option<Checkpoint> {
    if checkpoint.single_file {
        // Segments share the file, so there is no tail to trim: it only has to reach each one's progress.
        let length = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
        let covered = checkpoint.segments.iter().all(|s| s.committed == 0 || length >= s.start + s.committed);
        return covered.then_some(checkpoint);
    }
    let files: Vec<(PathBuf, u64)> = if checkpoint.segments.is_empty() {
        vec![(part.to_path_buf(), checkpoint.committed)]
    } else {
        checkpoint.segments.iter().map(|s| (segment_path(part, s.index), s.committed)).collect()
    };
    for (path, committed) in files {
        let length = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if length < committed {
            return None;
        }
        if length > committed {
            std::fs::OpenOptions::new().write(true).open(&path).ok()?.set_len(committed).ok()?;
        }
    }
    Some(checkpoint)
}

fn resumable(checkpoint: &Checkpoint) -> bool {
    checkpoint.etag.is_some() && checkpoint.total.is_some()
}

pub async fn download(url: &str, destination: &Path, opts: &Options, cancel: CancellationToken, progress: ProgressFn) -> Result<Outcome, DownloadError> {
    validate_url(url)?;
    let destination = std::path::absolute(destination)?;
    if destination.exists() {
        return Err(DownloadError::new(Failure::DestinationExists, "The destination already exists. Choose a different filename."));
    }
    let paths = Paths::new(&destination)?;
    let from = std::fs::read(&paths.state)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok())
        .filter(|saved| saved.url == url && resumable(&saved.checkpoint))
        .and_then(|saved| trimmed(saved.checkpoint, &paths.part));
    let from = from.unwrap_or_else(|| {
        clear(&paths);
        Checkpoint::default()
    });
    let resumed = from.committed;
    let sink = Arc::new(FileSink { url: url.into(), state: paths.state.clone(), progress: progress.clone(), total: Mutex::new(from.total) });
    let done = match transfer(url, &paths.part, from, opts, sink, cancel).await {
        Ok(done) => done,
        Err(error) => {
            let saved = std::fs::read(&paths.state).ok().and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok());
            if error.failure == Failure::ServerChanged || !saved.is_some_and(|s| resumable(&s.checkpoint)) {
                clear(&paths);
            }
            return Err(error);
        }
    };
    let total = done.total.unwrap_or(done.committed);
    let (segments, part) = (if done.single_file { Vec::new() } else { done.segments.clone() }, paths.part.clone());
    let digest = tokio::task::spawn_blocking(move || if segments.is_empty() { hash_file(&part) } else { assemble(&segments, &part, total) })
        .await
        .map_err(|e| DownloadError::new(Failure::FileSystem, e.to_string()))??;
    publish_new_file(&paths.part, &destination)?;
    clear(&paths);
    progress(Progress { received: total, total: Some(total) });
    Ok(Outcome { path: destination, bytes: total, sha256: digest, connections: done.segments.len().min(opts.connections).max(1), resumed_bytes: resumed })
}

#[cfg(test)]
mod redirect_tests {
    use super::*;

    #[test]
    fn a_redirect_never_leaves_https_or_the_web() {
        let from: reqwest::Url = "https://a.example/x/y".parse().unwrap();
        assert_eq!(next_hop(&from, "z").unwrap().as_str(), "https://a.example/x/z");
        assert_eq!(next_hop(&from, "https://b.example/").unwrap().as_str(), "https://b.example/");
        assert_eq!(next_hop(&from, "http://a.example/").unwrap_err().message, "The server tried to redirect a secure download to an insecure connection.");
        for bad in ["ftp://a.example/", "https://user:pw@a.example/", "file:///c:/x"] {
            assert!(next_hop(&from, bad).is_err(), "{bad}");
        }
        let plain: reqwest::Url = "http://a.example/".parse().unwrap();
        assert!(next_hop(&plain, "http://b.example/").is_ok());
    }
}
