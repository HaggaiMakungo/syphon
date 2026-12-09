//! One checkpointed transfer into files the caller owns. Mirrors the transfer half of the C#
//! `DownloadCoordinator`, except that segments are written into `part` at their own offsets, so
//! finishing needs no second copy. Downloads begun with `part.<index>` files finish that way.
//! Verification and publication belong to the caller.

use crate::{
    backoff, check_status, client, encoding_ok, net_error, parse_content_range, plan_segments, probe, send, strong_etag, validate_url, Attempt, Block,
    DownloadError, Failure, Options, Probe, Segment,
};
use base64::Engine as _;
use futures_util::StreamExt;
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const BLOCK: u32 = 1024 * 1024;
const PIECE: usize = 64 * 1024;
const CHECKPOINT_EVERY: Duration = Duration::from_secs(2);
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

const NO_IDENTITY: &str = "This server did not provide a strong file identity and size. Restart required.";

/// Everything needed to resume. Only committed bytes, covered by block hashes, are trusted.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Checkpoint {
    pub etag: Option<String>,
    pub effective_url: Option<String>,
    pub total: Option<u64>,
    pub committed: u64,
    pub blocks: Vec<Block>,
    pub segments: Vec<Segment>,
    /// Segments live in `part` at `Segment::start`, not in files of their own.
    pub single_file: bool,
    /// SHA-256 the server declared for the whole file, as lower-case hex.
    pub server_sha256: Option<String>,
}

pub trait Sink: Send + Sync {
    /// Persist the checkpoint. The bytes it describes are already flushed to disk.
    fn commit(&self, checkpoint: &Checkpoint) -> std::io::Result<()>;
    fn progress(&self, received: u64, connections: u32);
}

/// A sparse file lets a connection write far ahead without Windows filling the gap with zeros.
/// Best effort: file systems without sparse files still work, only more slowly.
#[cfg(windows)]
fn set_sparse(path: &Path, sparse: bool) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Ioctl::{FILE_SET_SPARSE_BUFFER, FSCTL_SET_SPARSE};
    let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) else { return };
    let request = FILE_SET_SPARSE_BUFFER { SetSparse: sparse.into() };
    let mut returned = 0u32;
    // SAFETY: the handle outlives the call, and both pointers refer to locals of the stated size.
    unsafe {
        windows_sys::Win32::System::IO::DeviceIoControl(
            file.as_raw_handle() as _,
            FSCTL_SET_SPARSE,
            std::ptr::from_ref(&request).cast(),
            std::mem::size_of::<FILE_SET_SPARSE_BUFFER>() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        );
    }
}

/// Other file systems leave gaps unallocated by themselves.
#[cfg(not(windows))]
fn set_sparse(_path: &Path, _sparse: bool) {}

fn create_shared(part: &Path) -> std::io::Result<()> {
    std::fs::File::create(part)?;
    set_sparse(part, true);
    Ok(())
}

/// The file a segment of an older download is written to.
pub fn segment_path(part: &Path, index: u32) -> PathBuf {
    PathBuf::from(format!("{}.{index}", part.display()))
}

struct Tracker {
    sink: Arc<dyn Sink>,
    checkpoint: Mutex<Checkpoint>,
    received: AtomicU64,
    connections: AtomicU32,
}

impl Tracker {
    fn report(&self) {
        self.sink.progress(self.received.load(Ordering::Relaxed), self.connections.load(Ordering::Relaxed));
    }

    /// Commits run under the lock so a later snapshot can never be saved before an earlier one.
    fn update(&self, change: impl FnOnce(&mut Checkpoint)) -> Result<(), DownloadError> {
        let mut checkpoint = self.checkpoint.lock().unwrap_or_else(|e| e.into_inner());
        change(&mut checkpoint);
        self.sink
            .commit(&checkpoint)
            .map_err(|e| DownloadError::new(Failure::FileSystem, format!("Progress could not be saved: {e}")))
    }

    fn committed(&self, index: Option<u32>) -> u64 {
        let checkpoint = self.checkpoint.lock().unwrap_or_else(|e| e.into_inner());
        match index {
            None => checkpoint.committed,
            Some(i) => checkpoint.segments.iter().find(|s| s.index == i).map_or(0, |s| s.committed),
        }
    }
}

/// Appends to one file or one segment's stretch of it, closing a hashed block at each checkpoint.
struct Writer<'a> {
    file: tokio::fs::File,
    tracker: &'a Tracker,
    index: Option<u32>,
    written: u64,
    hasher: Sha256,
    pending: u32,
    last: Instant,
}

impl<'a> Writer<'a> {
    /// `start` is the segment's offset in a file shared with other segments; `None` for its own file.
    async fn open(path: &Path, start: Option<u64>, committed: u64, tracker: &'a Tracker, index: Option<u32>, changed: &str) -> Result<Self, Attempt> {
        let mut file = tokio::fs::OpenOptions::new().write(true).create(true).truncate(false).open(path).await?;
        let length = file.metadata().await?.len();
        // A shared file runs on past this segment; its own file must end exactly where progress does.
        let intact = match start {
            Some(start) => committed == 0 || length >= start + committed,
            None => length == committed,
        };
        if !intact {
            return Err(DownloadError::new(Failure::ServerChanged, changed).into());
        }
        file.seek(std::io::SeekFrom::Start(start.unwrap_or(0) + committed)).await?;
        Ok(Self { file, tracker, index, written: committed, hasher: Sha256::new(), pending: 0, last: Instant::now() })
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), DownloadError> {
        for piece in bytes.chunks(PIECE) {
            self.file.write_all(piece).await?;
            self.hasher.update(piece);
            self.written += piece.len() as u64;
            self.pending += piece.len() as u32;
            self.tracker.received.fetch_add(piece.len() as u64, Ordering::Relaxed);
            if self.pending >= BLOCK || self.last.elapsed() >= CHECKPOINT_EVERY {
                self.checkpoint().await?;
            }
        }
        Ok(())
    }

    async fn checkpoint(&mut self) -> Result<(), DownloadError> {
        // Never record metadata before the data reaches stable storage.
        self.file.flush().await?;
        self.file.sync_data().await?;
        let block = (self.pending > 0).then(|| Block {
            offset: self.written - u64::from(self.pending),
            length: self.pending,
            sha256: hex::encode(std::mem::take(&mut self.hasher).finalize()),
        });
        self.pending = 0;
        self.last = Instant::now();
        let (index, written) = (self.index, self.written);
        self.tracker.update(|c| match index {
            None => {
                c.blocks.extend(block);
                c.committed = written;
            }
            Some(i) => {
                if let Some(segment) = c.segments.iter_mut().find(|s| s.index == i) {
                    segment.blocks.extend(block);
                    segment.committed = written;
                }
                c.committed = c.segments.iter().map(|s| s.committed).sum();
            }
        })
    }

    /// Reads the body into the file; whatever arrived is committed before this returns, however it ends.
    async fn drain(mut self, response: Response, expected: Option<u64>, opts: &Options, cancel: &CancellationToken) -> Result<(), Attempt> {
        let mut stream = response.bytes_stream();
        let mut got = 0u64;
        let mut reported = Instant::now();
        let outcome: Result<(), Attempt> = loop {
            let next = tokio::select! {
                biased;
                _ = cancel.cancelled() => break Err(cancelled().into()),
                next = tokio::time::timeout(opts.body_idle_timeout, stream.next()) => next,
            };
            match next {
                Err(_) => break Err(transient("The server stopped sending data.")),
                Ok(None) => break Ok(()),
                Ok(Some(Err(e))) => break Err(net_error(&e)),
                Ok(Some(Ok(chunk))) => {
                    got += chunk.len() as u64;
                    if expected.is_some_and(|e| got > e) {
                        break Err(DownloadError::new(Failure::ServerChanged, "The response exceeded the expected size. Restart required.").into());
                    }
                    if let Err(e) = self.write(&chunk).await {
                        break Err(e.into());
                    }
                    if reported.elapsed() >= PROGRESS_EVERY {
                        self.tracker.report();
                        reported = Instant::now();
                    }
                }
            }
        };
        let last = self.checkpoint().await;
        outcome?;
        last?;
        if expected.is_some_and(|e| got != e) {
            return Err(transient("The transfer ended before the expected size arrived."));
        }
        Ok(())
    }
}

/// `TryParseSha256DigestHeader`: `Repr-Digest`, then the older `Digest`.
pub(crate) fn declared_sha256(response: &Response) -> Option<String> {
    ["repr-digest", "digest"].iter().flat_map(|name| response.headers().get_all(*name)).filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).find_map(|entry| {
        let (algorithm, value) = entry.trim().split_once('=')?;
        if !algorithm.trim().eq_ignore_ascii_case("sha-256") {
            return None;
        }
        let value = value.trim();
        let value = value.strip_prefix(':').and_then(|v| v.strip_suffix(':')).unwrap_or(value);
        let bytes = base64::engine::general_purpose::STANDARD.decode(value).ok()?;
        (bytes.len() == 32).then(|| hex::encode(bytes))
    })
}

fn cancelled() -> DownloadError {
    DownloadError::new(Failure::Cancelled, "Cancelled. Unfinished data is retained.")
}

fn transient(message: &str) -> Attempt {
    let failure = if message.contains("stopped sending") { Failure::Timeout } else { Failure::Network };
    Attempt::Transient { failure, message: message.into(), retry_after: None }
}

/// Waits before the next attempt, or gives up. Progress made by the failed attempt resets the count.
async fn wait_to_retry(failures: &mut u32, progressed: bool, failure: Failure, message: String, retry_after: Option<Duration>, opts: &Options, cancel: &CancellationToken) -> Result<(), DownloadError> {
    if progressed {
        *failures = 0;
    }
    *failures += 1;
    if *failures > opts.max_retries {
        return Err(crate::gave_up(failure, format!("The network transfer failed: {message}. Unfinished data has been retained."), retry_after));
    }
    tokio::select! {
        _ = cancel.cancelled() => Err(cancelled()),
        _ = tokio::time::sleep(backoff(opts, *failures, retry_after)) => Ok(()),
    }
}

pub async fn transfer(url: &str, part: &Path, from: Checkpoint, opts: &Options, sink: Arc<dyn Sink>, cancel: CancellationToken) -> Result<Checkpoint, DownloadError> {
    validate_url(url)?;
    if let Some(dir) = part.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let client = client(opts)?;
    let tracker = Arc::new(Tracker { sink, received: AtomicU64::new(from.committed), checkpoint: Mutex::new(from.clone()), connections: AtomicU32::new(0) });

    if !from.segments.is_empty() {
        segmented(&client, part, &tracker, opts, &cancel).await?;
    } else if from.committed > 0 {
        if from.total != Some(from.committed) {
            single(&client, url, part, &tracker, None, opts, &cancel).await?;
        }
    } else {
        let probed = tokio::select! {
            _ = cancel.cancelled() => return Err(cancelled()),
            p = probe(&client, url, opts) => p?,
        };
        match probed {
            Probe::Ranged { total, etag, effective_url, digest } if opts.connections > 1 && total >= opts.segmentation_threshold => {
                let segments = plan_segments(total, (opts.connections as u64).min(total))
                    .into_iter()
                    .enumerate()
                    .map(|(index, (start, length))| Segment { index: index as u32, start, length, committed: 0, blocks: Vec::new() })
                    .collect::<Vec<_>>();
                // Anything already at the part path predates this plan.
                create_shared(part)?;
                tracker.update(|c| *c = Checkpoint { etag: Some(etag), effective_url: Some(effective_url), total: Some(total), segments, single_file: true, server_sha256: digest, ..Checkpoint::default() })?;
                segmented(&client, part, &tracker, opts, &cancel).await?;
            }
            Probe::Ranged { .. } => single(&client, url, part, &tracker, None, opts, &cancel).await?,
            Probe::Stream(response) => single(&client, url, part, &tracker, Some(response), opts, &cancel).await?,
        }
    }
    tracker.report();
    let done = tracker.checkpoint.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Ok(done)
}

async fn single(client: &Client, url: &str, part: &Path, tracker: &Tracker, mut ready: Option<Response>, opts: &Options, cancel: &CancellationToken) -> Result<(), DownloadError> {
    let mut failures = 0;
    loop {
        let committed = tracker.committed(None);
        let attempt = single_attempt(client, url, part, tracker, ready.take(), opts, cancel).await;
        tracker.connections.store(0, Ordering::Relaxed);
        match attempt {
            Ok(()) => return Ok(()),
            Err(Attempt::Fatal(e)) => return Err(e),
            Err(Attempt::Transient { failure, message, retry_after }) => {
                let progressed = tracker.committed(None) > committed;
                wait_to_retry(&mut failures, progressed, failure, message, retry_after, opts, cancel).await?;
            }
        }
    }
}

async fn single_attempt(client: &Client, url: &str, part: &Path, tracker: &Tracker, ready: Option<Response>, opts: &Options, cancel: &CancellationToken) -> Result<(), Attempt> {
    let saved = tracker.checkpoint.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let offset = saved.committed;
    if offset > 0 && (saved.total.is_none() || saved.etag.is_none()) {
        return Err(DownloadError::new(Failure::ServerChanged, NO_IDENTITY).into());
    }
    let response = match (ready, offset) {
        (Some(response), 0) => response,
        (_, 0) => tokio::select! {
            _ = cancel.cancelled() => return Err(cancelled().into()),
            r = send(client, url, None, None, opts) => r?,
        },
        _ => {
            let range = Some((offset, saved.total.unwrap_or(offset + 1) - 1));
            tokio::select! {
                _ = cancel.cancelled() => return Err(cancelled().into()),
                r = send(client, url, range, saved.etag.as_deref(), opts) => r?,
            }
        }
    };
    check_status(&response, opts)?;
    if !encoding_ok(&response) {
        return Err(DownloadError::new(Failure::ServerChanged, "The server changed the content encoding. Restart required.").into());
    }
    let status = response.status();
    let total = if offset > 0 {
        if matches!(status, StatusCode::OK | StatusCode::RANGE_NOT_SATISFIABLE) {
            return Err(DownloadError::new(Failure::ServerChanged, "The file changed or the server cannot continue this download. Restart required.").into());
        }
        if status != StatusCode::PARTIAL_CONTENT {
            return Err(DownloadError::new(Failure::HttpStatus(status.as_u16()), format!("The server returned HTTP {}. Resume to try again.", status.as_u16())).into());
        }
        let size = saved.total.unwrap_or_default();
        let range = response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(parse_content_range);
        if strong_etag(&response) != saved.etag
            || Some(response.url().as_str()) != saved.effective_url.as_deref()
            || range != Some((offset, size - 1, size))
            || response.content_length() != Some(size - offset)
        {
            return Err(DownloadError::new(Failure::ServerChanged, "The server returned incompatible file data. Restart required.").into());
        }
        saved.total
    } else {
        if status != StatusCode::OK {
            return Err(DownloadError::new(Failure::HttpStatus(status.as_u16()), format!("The server returned HTTP {}.", status.as_u16())).into());
        }
        let total = response.content_length();
        // Whatever was at the part path predates this attempt.
        std::fs::File::create(part)?;
        let (etag, effective, server_sha256) = (strong_etag(&response), response.url().to_string(), declared_sha256(&response));
        tracker.update(|c| *c = Checkpoint { etag, effective_url: Some(effective), total, server_sha256, ..Checkpoint::default() })?;
        tracker.received.store(0, Ordering::Relaxed);
        total
    };
    let writer = Writer::open(part, None, offset, tracker, None, "The partial file changed. Restart required.").await?;
    tracker.connections.store(1, Ordering::Relaxed);
    writer.drain(response, total.map(|t| t - offset), opts, cancel).await?;
    if total.is_none() {
        let size = tracker.committed(None);
        tracker.update(|c| c.total = Some(size))?;
    }
    Ok(())
}

async fn segmented(client: &Client, part: &Path, tracker: &Arc<Tracker>, opts: &Options, cancel: &CancellationToken) -> Result<(), DownloadError> {
    let saved = tracker.checkpoint.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let (Some(total), Some(etag), Some(effective)) = (saved.total, saved.etag, saved.effective_url) else {
        return Err(DownloadError::new(Failure::ServerChanged, NO_IDENTITY));
    };
    let identity = Arc::new((effective, etag, total));
    let shared = saved.single_file;
    if shared && !part.exists() {
        create_shared(part)?;
    }
    let siblings = cancel.child_token();
    let mut workers = tokio::task::JoinSet::new();
    for segment in saved.segments {
        workers.spawn(run_segment(client.clone(), identity.clone(), segment, shared, part.to_path_buf(), tracker.clone(), opts.clone(), siblings.clone()));
    }
    let mut first: Option<DownloadError> = None;
    let mut ticks = tokio::time::interval(PROGRESS_EVERY);
    loop {
        tokio::select! {
            _ = ticks.tick() => tracker.report(),
            joined = workers.join_next() => {
                let Some(joined) = joined else { break };
                let result = joined.unwrap_or_else(|e| Err(DownloadError::new(Failure::Network, e.to_string())));
                if let Err(e) = result {
                    // A real failure beats the Cancelled noise it causes in the siblings.
                    if first.as_ref().is_none_or(|f| f.failure == Failure::Cancelled && e.failure != Failure::Cancelled) {
                        first = Some(e);
                    }
                    siblings.cancel();
                }
            }
        }
    }
    if first.is_none() && shared {
        set_sparse(part, false);
    }
    first.map_or(Ok(()), Err)
}

async fn run_segment(client: Client, identity: Arc<(String, String, u64)>, segment: Segment, shared: bool, part: PathBuf, tracker: Arc<Tracker>, opts: Options, cancel: CancellationToken) -> Result<(), DownloadError> {
    let (path, start) = match shared {
        true => (part, Some(segment.start)),
        false => (segment_path(&part, segment.index), None),
    };
    let mut failures = 0;
    loop {
        let committed = tracker.committed(Some(segment.index));
        if committed >= segment.length {
            return Ok(());
        }
        let attempt = segment_attempt(&client, &identity, &segment, committed, &path, start, &tracker, &opts, &cancel).await;
        match attempt {
            Ok(()) => {}
            Err(Attempt::Fatal(e)) => return Err(e),
            Err(Attempt::Transient { failure, message, retry_after }) => {
                let progressed = tracker.committed(Some(segment.index)) > committed;
                wait_to_retry(&mut failures, progressed, failure, message, retry_after, &opts, &cancel).await?;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn segment_attempt(client: &Client, identity: &(String, String, u64), segment: &Segment, committed: u64, path: &Path, start: Option<u64>, tracker: &Tracker, opts: &Options, cancel: &CancellationToken) -> Result<(), Attempt> {
    let (url, etag, total) = identity;
    let from = segment.start + committed;
    let to = segment.start + segment.length - 1;
    let response = tokio::select! {
        _ = cancel.cancelled() => return Err(cancelled().into()),
        r = send(client, url, Some((from, to)), Some(etag), opts) => r?,
    };
    check_status(&response, opts)?;
    let range = response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(parse_content_range);
    if response.status() != StatusCode::PARTIAL_CONTENT
        || range != Some((from, to, *total))
        || response.content_length() != Some(to - from + 1)
        || strong_etag(&response).as_deref() != Some(etag.as_str())
        || response.url().as_str() != url
        || !encoding_ok(&response)
    {
        return Err(DownloadError::new(Failure::ServerChanged, "The server changed the file or returned incompatible ranges. Restart fresh using one connection.").into());
    }
    let writer = Writer::open(path, start, committed, tracker, Some(segment.index), "A download part changed. Restart required.").await?;
    tracker.connections.fetch_add(1, Ordering::Relaxed);
    let result = writer.drain(response, Some(to - from + 1), opts, cancel).await;
    tracker.connections.fetch_sub(1, Ordering::Relaxed);
    result
}
