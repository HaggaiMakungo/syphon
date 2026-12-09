//! Rust port of Syphon's HTTP segment engine (spike).
//!
//! Mirrors the C# `HttpDownloadEngine` / `DownloadCoordinator` segment path:
//! strict range probing, identical segment split, per-segment part files that
//! double as the resume record, bounded retries, SHA-256 over the assembled
//! file, and a no-overwrite publish. Not ported: queue, scheduling, bandwidth
//! limits, checkpoint block hashes, disk-space guard, Mark-of-the-Web, media.

pub mod testserver;
mod checkpoint;
pub use checkpoint::{Block, Segment};

use futures_util::StreamExt;
use reqwest::{header, Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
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
    FileSystem,
    /// The server changed the file or returned incompatible ranges: restart fresh.
    ServerChanged,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct DownloadError {
    pub failure: Failure,
    pub message: String,
}

impl DownloadError {
    fn new(failure: Failure, message: impl Into<String>) -> Self {
        Self { failure, message: message.into() }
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

#[derive(Serialize, Deserialize, Clone)]
struct Seg {
    index: usize,
    start: u64,
    len: u64,
}

/// Written next to the part files; a segment file's length is its committed offset.
#[derive(Serialize, Deserialize)]
struct State {
    url: String,
    effective_url: String,
    etag: String,
    total: u64,
    segments: Vec<Seg>,
}

enum Probe {
    Ranged { total: u64, etag: String, effective_url: String },
    Stream(Response),
}

enum Attempt {
    Transient { message: String, retry_after: Option<Duration> },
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
    fn segment(&self, index: usize) -> PathBuf {
        PathBuf::from(format!("{}.{index}", self.part.display()))
    }
}

fn client(opts: &Options) -> Result<Client, DownloadError> {
    Client::builder()
        .connect_timeout(opts.connect_timeout)
        .redirect(reqwest::redirect::Policy::limited(10))
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .build()
        .map_err(|e| DownloadError::new(Failure::Network, e.to_string()))
}

fn net_error(e: &reqwest::Error) -> Attempt {
    Attempt::Transient { message: e.to_string(), retry_after: None }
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

async fn send(client: &Client, url: &str, range: Option<(u64, u64)>, if_range: Option<&str>, opts: &Options) -> Result<Response, Attempt> {
    let mut request = client.get(url).header(header::ACCEPT_ENCODING, "identity");
    if let Some((a, b)) = range {
        request = request.header(header::RANGE, format!("bytes={a}-{b}"));
        if let Some(tag) = if_range {
            request = request.header(header::IF_RANGE, tag);
        }
    }
    match tokio::time::timeout(opts.header_timeout, request.send()).await {
        Err(_) => Err(Attempt::Transient { message: "The server is taking too long to respond.".into(), retry_after: None }),
        Ok(Err(e)) => Err(net_error(&e)),
        Ok(Ok(r)) => Ok(r),
    }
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
            return Err(DownloadError::new(Failure::HttpStatus(code), "The server asked for a longer wait than automatic retries allow. Resume later.").into());
        }
        return Err(Attempt::Transient { message: format!("HTTP {code}"), retry_after: delay });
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
                            Ok(Probe::Ranged { total, etag, effective_url: resp.url().to_string() })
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
            Err(Attempt::Transient { message, retry_after }) => {
                failures += 1;
                if failures > opts.max_retries {
                    return Err(DownloadError::new(Failure::Network, format!("The network transfer failed: {message}")));
                }
                tokio::time::sleep(backoff(opts, failures, retry_after)).await;
            }
        }
    }
}

fn backoff(opts: &Options, failures: u32, retry_after: Option<Duration>) -> Duration {
    retry_after.unwrap_or_else(|| (opts.retry_base_delay * 2u32.saturating_pow(failures - 1)).min(opts.retry_max_delay))
}

fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

async fn run_segment(
    client: Client,
    state: Arc<State>,
    seg: Seg,
    path: PathBuf,
    opts: Options,
    received: Arc<AtomicU64>,
    cancel: CancellationToken,
) -> Result<(), DownloadError> {
    let mut failures = 0u32;
    loop {
        let committed = file_len(&path).min(seg.len);
        if committed == seg.len {
            return Ok(());
        }
        let attempt = tokio::select! {
            _ = cancel.cancelled() => return Err(DownloadError::new(Failure::Cancelled, "Cancelled. Unfinished data is retained.")),
            r = segment_attempt(&client, &state, &seg, &path, committed, &opts, &received) => r,
        };
        match attempt {
            Ok(()) => {}
            Err(Attempt::Fatal(e)) => return Err(e),
            Err(Attempt::Transient { message, retry_after }) => {
                // Bytes committed by a failed attempt count as progress, so a flaky link is not penalised.
                if file_len(&path) > committed {
                    failures = 0;
                }
                failures += 1;
                if failures > opts.max_retries {
                    return Err(DownloadError::new(Failure::Network, format!("The network transfer failed: {message}. Unfinished data has been retained.")));
                }
                tokio::select! {
                    _ = cancel.cancelled() => return Err(DownloadError::new(Failure::Cancelled, "Cancelled. Unfinished data is retained.")),
                    _ = tokio::time::sleep(backoff(&opts, failures, retry_after)) => {}
                }
            }
        }
    }
}

async fn segment_attempt(client: &Client, state: &State, seg: &Seg, path: &Path, committed: u64, opts: &Options, received: &AtomicU64) -> Result<(), Attempt> {
    let from = seg.start + committed;
    let to = seg.start + seg.len - 1;
    let resp = send(client, &state.effective_url, Some((from, to)), Some(&state.etag), opts).await?;
    check_status(&resp, opts)?;
    let range = resp.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(parse_content_range);
    let changed = resp.status() != StatusCode::PARTIAL_CONTENT
        || range != Some((from, to, state.total))
        || resp.content_length() != Some(to - from + 1)
        || strong_etag(&resp).as_deref() != Some(state.etag.as_str())
        || resp.url().as_str() != state.effective_url
        || !encoding_ok(&resp);
    if changed {
        return Err(DownloadError::new(Failure::ServerChanged, "The server changed the file or returned incompatible ranges. Restart fresh.").into());
    }

    let mut file = tokio::fs::OpenOptions::new().create(true).append(true).open(path).await?;
    let mut stream = resp.bytes_stream();
    let mut got = 0u64;
    let expected = to - from + 1;
    let outcome = loop {
        match tokio::time::timeout(opts.body_idle_timeout, stream.next()).await {
            Err(_) => break Err(Attempt::Transient { message: "The server stopped sending data.".into(), retry_after: None }),
            Ok(None) => break Ok(()),
            Ok(Some(Err(e))) => break Err(net_error(&e)),
            Ok(Some(Ok(chunk))) => {
                if got + chunk.len() as u64 > expected {
                    break Err(DownloadError::new(Failure::UnexpectedResponse, "The response exceeded its declared size.").into());
                }
                file.write_all(&chunk).await?;
                got += chunk.len() as u64;
                received.fetch_add(chunk.len() as u64, Ordering::Relaxed);
            }
        }
    };
    file.flush().await?;
    file.sync_data().await?;
    outcome?;
    if got != expected {
        return Err(Attempt::Transient { message: "The transfer ended before the complete range arrived.".into(), retry_after: None });
    }
    Ok(())
}

pub type ProgressFn = Arc<dyn Fn(Progress) + Send + Sync>;

pub async fn download(url: &str, destination: &Path, opts: &Options, cancel: CancellationToken, progress: ProgressFn) -> Result<Outcome, DownloadError> {
    validate_url(url)?;
    let destination = std::path::absolute(destination)?;
    if destination.exists() {
        return Err(DownloadError::new(Failure::DestinationExists, "The destination already exists. Choose a different filename."));
    }
    let paths = Paths::new(&destination)?;
    if let Some(dir) = destination.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let client = client(opts)?;
    let probed = tokio::select! {
        _ = cancel.cancelled() => return Err(DownloadError::new(Failure::Cancelled, "Cancelled.")),
        p = probe(&client, url, opts) => p?,
    };
    match probed {
        Probe::Stream(resp) => stream_download(resp, &destination, &paths, opts, cancel, progress).await,
        Probe::Ranged { total, etag, effective_url } => {
            segmented_download(&client, url, total, etag, effective_url, &destination, &paths, opts, cancel, progress).await
        }
    }
}

fn clear_segments(paths: &Paths, count_hint: usize) {
    for i in 0..count_hint.max(64) {
        let p = paths.segment(i);
        if p.exists() {
            let _ = std::fs::remove_file(p);
        } else if i >= count_hint {
            break;
        }
    }
    let _ = std::fs::remove_file(&paths.state);
}

#[allow(clippy::too_many_arguments)]
async fn segmented_download(
    client: &Client,
    url: &str,
    total: u64,
    etag: String,
    effective_url: String,
    destination: &Path,
    paths: &Paths,
    opts: &Options,
    cancel: CancellationToken,
    progress: ProgressFn,
) -> Result<Outcome, DownloadError> {
    // Reuse earlier segments only when the file is provably the same one.
    let reused = std::fs::read(&paths.state)
        .ok()
        .and_then(|b| serde_json::from_slice::<State>(&b).ok())
        .filter(|s| s.url == url && s.etag == etag && s.total == total && s.effective_url == effective_url);
    let state = match reused {
        Some(s) => s,
        None => {
            clear_segments(paths, 64);
            let count = if total >= opts.segmentation_threshold { opts.connections.max(1) as u64 } else { 1 };
            let segments = plan_segments(total, count.min(total))
                .into_iter()
                .enumerate()
                .map(|(index, (start, len))| Seg { index, start, len })
                .collect();
            let s = State { url: url.into(), effective_url, etag, total, segments };
            std::fs::write(&paths.state, serde_json::to_vec(&s).map_err(|e| DownloadError::new(Failure::FileSystem, e.to_string()))?)?;
            s
        }
    };
    let state = Arc::new(state);
    let resumed: u64 = state.segments.iter().map(|s| file_len(&paths.segment(s.index)).min(s.len)).sum();
    // A segment file longer than its range cannot be trusted.
    for s in &state.segments {
        let p = paths.segment(s.index);
        if file_len(&p) > s.len {
            std::fs::OpenOptions::new().write(true).open(&p)?.set_len(s.len)?;
        }
    }
    let received = Arc::new(AtomicU64::new(resumed));
    let reporter = {
        let (received, progress) = (received.clone(), progress.clone());
        tokio::spawn(async move {
            loop {
                progress(Progress { received: received.load(Ordering::Relaxed), total: Some(total) });
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
    };

    let mut workers = tokio::task::JoinSet::new();
    for seg in state.segments.clone() {
        workers.spawn(run_segment(client.clone(), state.clone(), seg.clone(), paths.segment(seg.index), opts.clone(), received.clone(), cancel.clone()));
    }
    let mut first_error: Option<DownloadError> = None;
    while let Some(joined) = workers.join_next().await {
        let result = joined.unwrap_or_else(|e| Err(DownloadError::new(Failure::Network, e.to_string())));
        if let Err(e) = result {
            // A real failure beats the Cancelled noise it causes in the siblings.
            if first_error.as_ref().is_none_or(|f| f.failure == Failure::Cancelled && e.failure != Failure::Cancelled) {
                first_error = Some(e);
            }
            cancel.cancel();
            // ServerChanged invalidates everything on disk.
        }
    }
    reporter.abort();
    if let Some(e) = first_error {
        if e.failure == Failure::ServerChanged {
            clear_segments(paths, state.segments.len());
        }
        return Err(e);
    }
    progress(Progress { received: total, total: Some(total) });

    let (segments, part, dest) = (state.segments.clone(), paths.part.clone(), destination.to_path_buf());
    let seg_paths: Vec<PathBuf> = segments.iter().map(|s| paths.segment(s.index)).collect();
    let digest = tokio::task::spawn_blocking(move || assemble(&segments, &seg_paths, &part, total)).await.map_err(|e| DownloadError::new(Failure::FileSystem, e.to_string()))??;
    publish(&paths.part, &dest)?;
    clear_segments(paths, state.segments.len());
    Ok(Outcome { path: destination.to_path_buf(), bytes: total, sha256: digest, connections: state.segments.len(), resumed_bytes: resumed })
}

fn assemble(segments: &[Seg], seg_paths: &[PathBuf], part: &Path, total: u64) -> Result<String, DownloadError> {
    let mut out = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(part)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut written = 0u64;
    for (seg, path) in segments.iter().zip(seg_paths) {
        let mut input = std::fs::File::open(path)?;
        if input.metadata()?.len() != seg.len {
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

/// No-overwrite publish: a hard link fails if the destination appeared meanwhile.
fn publish(part: &Path, destination: &Path) -> Result<(), DownloadError> {
    match std::fs::hard_link(part, destination) {
        Ok(()) => {
            let _ = std::fs::remove_file(part);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(DownloadError::new(Failure::DestinationExists, "A file appeared at the destination. It has been preserved."))
        }
        Err(_) => {
            if destination.exists() {
                return Err(DownloadError::new(Failure::DestinationExists, "A file appeared at the destination. It has been preserved."));
            }
            std::fs::rename(part, destination)?;
            Ok(())
        }
    }
}

/// Server without usable ranges: one stream, no resume.
async fn stream_download(resp: Response, destination: &Path, paths: &Paths, opts: &Options, cancel: CancellationToken, progress: ProgressFn) -> Result<Outcome, DownloadError> {
    if !encoding_ok(&resp) {
        return Err(DownloadError::new(Failure::UnexpectedResponse, "The server returned an unsupported content encoding."));
    }
    if resp.status() != StatusCode::OK {
        return Err(DownloadError::new(Failure::HttpStatus(resp.status().as_u16()), format!("The server returned HTTP {}.", resp.status().as_u16())));
    }
    let total = resp.content_length();
    let mut file = tokio::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&paths.part).await?;
    let mut stream = resp.bytes_stream();
    let mut hasher = Sha256::new();
    let mut received = 0u64;
    let mut last = std::time::Instant::now();
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => { let _ = std::fs::remove_file(&paths.part); return Err(DownloadError::new(Failure::Cancelled, "Cancelled.")) }
            n = tokio::time::timeout(opts.body_idle_timeout, stream.next()) => n,
        };
        match next {
            Err(_) => return Err(DownloadError::new(Failure::Timeout, "The server stopped sending data.")),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(DownloadError::new(if total.is_some() { Failure::IncompleteResponse } else { Failure::Network }, e.to_string())),
            Ok(Some(Ok(chunk))) => {
                if total.is_some_and(|t| received + chunk.len() as u64 > t) {
                    return Err(DownloadError::new(Failure::UnexpectedResponse, "The response exceeded its declared size."));
                }
                file.write_all(&chunk).await?;
                hasher.update(&chunk);
                received += chunk.len() as u64;
                if last.elapsed() >= Duration::from_millis(100) {
                    progress(Progress { received, total });
                    last = std::time::Instant::now();
                }
            }
        }
    }
    if total.is_some_and(|t| t != received) {
        return Err(DownloadError::new(Failure::IncompleteResponse, "The transfer ended before the complete file arrived."));
    }
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    publish(&paths.part, destination)?;
    progress(Progress { received, total });
    Ok(Outcome { path: destination.to_path_buf(), bytes: received, sha256: hex::encode(hasher.finalize()), connections: 1, resumed_bytes: 0 })
}
