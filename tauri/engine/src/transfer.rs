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
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

const BLOCK: u32 = 1024 * 1024;
const PIECE: usize = 64 * 1024;
const CHECKPOINT_EVERY: Duration = Duration::from_secs(2);
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// A connection must deliver this much before another is added.
const SAMPLE: u64 = 256 * 1024;
const MINIMUM_STEAL: u64 = 4 * 1024 * 1024;
const MOST_SEGMENTS: usize = 64;

const NO_IDENTITY: &str = "This server did not provide a strong file identity and size. Restart required.";

/// What a successful response said about the file.
#[derive(Debug, Clone)]
pub struct ResponseInfo {
    /// The link that answered, after redirects.
    pub url: String,
    pub content_type: Option<String>,
    pub disposition: Option<String>,
}

impl ResponseInfo {
    pub(crate) fn of(response: &Response) -> Self {
        // Servers send UTF-8 names unescaped, which the header's own text accessor refuses.
        let text = |name| response.headers().get(name).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
        Self { url: response.url().to_string(), content_type: text(reqwest::header::CONTENT_TYPE), disposition: text(reqwest::header::CONTENT_DISPOSITION) }
    }
}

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
    /// A size learnt beside the transfer, for a response that gave none.
    fn confirmed_total(&self) -> Option<u64> {
        None
    }
    /// Called for every successful response before its bytes are written; an error ends the transfer.
    fn response(&self, _info: &ResponseInfo) -> Result<(), DownloadError> {
        Ok(())
    }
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
    /// Per segment: bytes accepted so far and its current length. Locked before `checkpoint`, never after.
    live: Mutex<HashMap<u32, (u64, u64)>>,
}

impl Tracker {
    fn live(&self) -> std::sync::MutexGuard<'_, HashMap<u32, (u64, u64)>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Claims room for `wanted` bytes; less when another connection has taken over the end.
    fn reserve(&self, index: u32, wanted: usize) -> usize {
        match self.live().get_mut(&index) {
            Some((written, length)) => {
                let count = (wanted as u64).min(length.saturating_sub(*written));
                *written += count;
                count as usize
            }
            None => 0,
        }
    }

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

/// Where the next connection should take over: half of what is left, on a 64 KiB boundary.
fn split_point(written: u64, length: u64, segments: usize) -> Option<u64> {
    let remaining = length.saturating_sub(written);
    if remaining < MINIMUM_STEAL || segments >= MOST_SEGMENTS {
        return None;
    }
    let split = (written + remaining / 2).next_multiple_of(65536);
    (split > written && split < length).then_some(split)
}

#[derive(Default)]
struct Control {
    permitted: usize,
    maximum: usize,
    /// Set once a server refuses a connection: no further growth.
    refused: bool,
    rechecked: bool,
    wait_until: Option<tokio::time::Instant>,
    /// Segments receiving data now; true once past the sample size.
    productive: HashMap<u32, bool>,
    progressed: bool,
    retried: HashSet<u32>,
}

/// How many connections run, and when.
struct Slots {
    open: Arc<Semaphore>,
    control: Mutex<Control>,
    adaptive: bool,
}

impl Slots {
    fn new(opts: &Options) -> Arc<Self> {
        let maximum = opts.max_active.unwrap_or(opts.connections).min(opts.connections).max(1);
        let permitted = if opts.adaptive { maximum.min(2) } else { maximum };
        let control = Control { permitted, maximum, ..Control::default() };
        Arc::new(Self { open: Arc::new(Semaphore::new(permitted)), control: Mutex::new(control), adaptive: opts.adaptive })
    }

    fn control(&self) -> std::sync::MutexGuard<'_, Control> {
        self.control.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn wait_for_server(&self) {
        loop {
            let until = self.control().wait_until;
            match until {
                Some(until) if until > tokio::time::Instant::now() => tokio::time::sleep_until(until).await,
                _ => return,
            }
        }
    }

    /// `got` is what this attempt has written for the segment so far.
    fn received(&self, index: u32, got: u64) {
        let mut control = self.control();
        control.progressed = true;
        let sampled = control.productive.entry(index).or_insert(false);
        if *sampled || got < SAMPLE {
            return;
        }
        *sampled = true;
        if self.adaptive && !control.refused && control.permitted < control.maximum && control.productive.values().filter(|s| **s).count() >= control.permitted {
            control.permitted += 1;
            self.open.add_permits(1);
        }
    }

    /// A 503 while other ranges are healthy means one connection too many, not a failed download.
    async fn defer_refused(self: &Arc<Self>, delay: Duration) -> bool {
        // The refusal can beat the first accepted body: give that one a moment.
        for _ in 0..10 {
            if self.control().progressed {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let mut control = self.control();
        if control.permitted <= 1 || (control.productive.is_empty() && !control.rechecked) {
            return false;
        }
        // A probe's response can briefly occupy a server slot, so the first refusal is checked again.
        let recheck = control.permitted == 2 && !control.refused;
        control.refused = true;
        control.permitted -= 1;
        let due = tokio::time::Instant::now() + delay;
        control.wait_until = Some(control.wait_until.map_or(due, |at| at.max(due)));
        if recheck {
            let slots = self.clone();
            tokio::spawn(async move {
                slots.wait_for_server().await;
                let mut control = slots.control();
                if !control.productive.is_empty() {
                    control.rechecked = true;
                    control.permitted += 1;
                    slots.open.add_permits(1);
                }
            });
        }
        true
    }

    /// One retry per range, from a shared budget, and only while another range is healthy.
    fn reserve_retry(&self, index: u32, budget: u32) -> bool {
        let mut control = self.control();
        control.productive.keys().any(|other| *other != index) && control.retried.len() < budget as usize && control.retried.insert(index)
    }
}

async fn origin_slot(url: &str, opts: &Options, cancel: &CancellationToken) -> Result<Option<OwnedSemaphorePermit>, DownloadError> {
    let Some((limiter, _)) = &opts.limiter else { return Ok(None) };
    tokio::select! {
        _ = cancel.cancelled() => Err(cancelled()),
        permit = limiter.origin(url, opts.connections_per_origin).acquire_owned() => Ok(permit.ok()),
    }
}

/// Appends to one file or one segment's stretch of it, closing a hashed block at each checkpoint.
struct Writer<'a> {
    file: tokio::fs::File,
    tracker: &'a Tracker,
    index: Option<u32>,
    written: u64,
    /// What this writer added, for judging whether another connection is worthwhile.
    got: u64,
    slots: Option<&'a Slots>,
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
        Ok(Self { file, tracker, index, written: committed, got: 0, slots: None, hasher: Sha256::new(), pending: 0, last: Instant::now() })
    }

    /// Returns false once this range ends: another connection has the rest.
    async fn write(&mut self, bytes: &[u8], opts: &Options, cancel: &CancellationToken) -> Result<bool, DownloadError> {
        let mut rest = bytes;
        while !rest.is_empty() {
            let mut count = rest.len().min(PIECE);
            if let Some((limiter, id)) = &opts.limiter {
                count = tokio::select! {
                    _ = cancel.cancelled() => return Err(cancelled()),
                    granted = limiter.take(*id, count) => granted,
                };
            }
            if let Some(index) = self.index {
                count = self.tracker.reserve(index, count);
                if count == 0 {
                    return Ok(false);
                }
            }
            let (piece, after) = rest.split_at(count);
            rest = after;
            self.file.write_all(piece).await?;
            self.hasher.update(piece);
            self.written += piece.len() as u64;
            self.pending += piece.len() as u32;
            self.tracker.received.fetch_add(piece.len() as u64, Ordering::Relaxed);
            self.got += piece.len() as u64;
            if let (Some(slots), Some(index)) = (self.slots, self.index) {
                slots.received(index, self.got);
            }
            if self.pending >= BLOCK || self.last.elapsed() >= CHECKPOINT_EVERY {
                self.checkpoint().await?;
            }
        }
        Ok(true)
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
        let mut taken_over = false;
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
                    match self.write(&chunk, opts, cancel).await {
                        Ok(true) => {}
                        Ok(false) => {
                            taken_over = true;
                            break Ok(());
                        }
                        Err(e) => break Err(e.into()),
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
        if !taken_over && expected.is_some_and(|e| got != e) {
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
    let tracker = Arc::new(Tracker { sink, received: AtomicU64::new(from.committed), checkpoint: Mutex::new(from.clone()), connections: AtomicU32::new(0), live: Mutex::default() });

    if !from.segments.is_empty() {
        segmented(&client, part, &tracker, opts, &cancel).await?;
    } else if from.committed > 0 {
        if from.total != Some(from.committed) {
            single(&client, url, part, &tracker, None, opts, &cancel).await?;
        }
    } else {
        let slot = origin_slot(url, opts, &cancel).await?;
        let probed = tokio::select! {
            _ = cancel.cancelled() => return Err(cancelled()),
            p = probe(&client, url, opts) => p?,
        };
        drop(slot);
        match probed {
            Probe::Ranged { total, etag, info, digest } if opts.connections > 1 && total >= opts.segmentation_threshold => {
                tracker.sink.response(&info)?;
                let effective_url = info.url;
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
        let slot = origin_slot(url, opts, cancel).await?;
        let attempt = single_attempt(client, url, part, tracker, ready.take(), opts, cancel).await;
        drop(slot);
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
    let mut saved = tracker.checkpoint.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let offset = saved.committed;
    // Learnt beside an earlier attempt of this run; the checkpoint does not know it yet.
    let learnt = offset > 0 && saved.total.is_none();
    if learnt {
        saved.total = tracker.sink.confirmed_total();
    }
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
    if response.status().is_success() {
        tracker.sink.response(&ResponseInfo::of(&response))?;
    }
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
    // Only once the part file has been found intact.
    if learnt {
        tracker.update(|c| c.total = total)?;
    }
    tracker.connections.store(1, Ordering::Relaxed);
    writer.drain(response, total.map(|t| t - offset), opts, cancel).await?;
    if total.is_none() {
        let size = tracker.committed(None);
        // A body with no length ends when the connection does, which may be too soon.
        if tracker.sink.confirmed_total().is_some_and(|expected| size < expected) {
            return Err(transient("The transfer ended before the expected size arrived."));
        }
        tracker.update(|c| c.total = Some(size))?;
    }
    Ok(())
}

/// The size of a download whose response gave none, from a one-byte range request: a port of
/// `DiscoverSizeAsync`. The flag says the answer carried the same strong ETag, so it is the same
/// file. Optional: it never fails the transfer and never takes more than two seconds.
pub async fn probe_size(url: &str, effective: &str, etag: Option<&str>, opts: &Options, cancel: CancellationToken) -> Option<(u64, bool)> {
    let asking = async {
        let client = client(opts).ok()?;
        let _slot = origin_slot(url, opts, &cancel).await.ok()?;
        let response = send(&client, url, Some((0, 0)), etag, opts).await.ok()?;
        if response.url().as_str() != effective || !encoding_ok(&response) {
            return None;
        }
        let tag = strong_etag(&response);
        if etag.is_some() && tag.as_deref() != etag {
            return None;
        }
        let range = response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok());
        let length = response.content_length();
        let size = match (response.status(), range) {
            (StatusCode::PARTIAL_CONTENT, Some(range)) => match parse_content_range(range) {
                Some((0, 0, total)) if length.is_none_or(|l| l == 1) => Some(total),
                _ => None,
            },
            (StatusCode::OK, None) => length,
            _ => None,
        };
        size.filter(|s| *s > 0).map(|s| (s, etag.is_some()))
    };
    tokio::select! {
        _ = cancel.cancelled() => None,
        found = tokio::time::timeout(Duration::from_secs(2), asking) => found.ok().flatten(),
    }
}

/// One request as the transfer would make it, for checking a replacement link: the same redirects,
/// sign-in and per-server limit. Any status is returned. Keep the permit while reading the body.
pub async fn request_range(url: &str, range: Option<(u64, u64)>, etag: Option<&str>, opts: &Options, cancel: &CancellationToken) -> Result<(Response, Option<OwnedSemaphorePermit>), DownloadError> {
    let client = client(opts)?;
    let slot = origin_slot(url, opts, cancel).await?;
    let response = tokio::select! {
        _ = cancel.cancelled() => return Err(cancelled()),
        response = send(&client, url, range, etag, opts) => response,
    };
    match response {
        Ok(response) => Ok((response, slot)),
        Err(Attempt::Fatal(e)) => Err(e),
        Err(Attempt::Transient { failure, message, .. }) => Err(DownloadError::new(failure, message)),
    }
}

/// Everything the connections of one segmented transfer share.
struct Segmented {
    client: Client,
    url: String,
    etag: String,
    total: u64,
    part: PathBuf,
    /// Segments share the part file; only then can a range be split.
    shared: bool,
    tracker: Arc<Tracker>,
    slots: Arc<Slots>,
    opts: Options,
    cancel: CancellationToken,
}

impl Segmented {
    fn segment(&self, index: u32) -> Option<Segment> {
        let checkpoint = self.tracker.checkpoint.lock().unwrap_or_else(|e| e.into_inner());
        checkpoint.segments.iter().find(|s| s.index == index).cloned()
    }

    /// An idle connection takes the far half of whichever range has the most left.
    fn steal(&self) -> Result<Option<u32>, DownloadError> {
        if !self.shared || self.cancel.is_cancelled() {
            return Ok(None);
        }
        let mut live = self.tracker.live();
        let segments = live.len();
        let Some((&victim, &(written, length))) = live.iter().max_by_key(|(_, (written, length))| length.saturating_sub(*written)) else { return Ok(None) };
        let Some(split) = split_point(written, length, segments) else { return Ok(None) };
        let index = live.keys().max().map_or(0, |i| i + 1);
        live.insert(victim, (written, split));
        live.insert(index, (0, length - split));
        self.tracker.update(|c| {
            if let Some(segment) = c.segments.iter_mut().find(|s| s.index == victim) {
                segment.length = split;
                let start = segment.start + split;
                c.segments.push(Segment { index, start, length: length - split, committed: 0, blocks: Vec::new() });
            }
        })?;
        Ok(Some(index))
    }

    /// Fetches one range to its current end, through retries and refusals.
    async fn fetch(&self, index: u32) -> Result<(), DownloadError> {
        let (path, shared) = match self.shared {
            true => (self.part.clone(), true),
            false => (segment_path(&self.part, index), false),
        };
        let mut failures = 0;
        loop {
            let done = |s: &Option<Segment>| s.as_ref().is_none_or(|s| s.committed >= s.length);
            if done(&self.segment(index)) {
                return Ok(());
            }
            let permit = tokio::select! {
                _ = self.cancel.cancelled() => return Err(cancelled()),
                permit = self.slots.open.clone().acquire_owned() => permit.map_err(|_| cancelled())?,
            };
            if self.slots.adaptive {
                tokio::select! {
                    _ = self.cancel.cancelled() => return Err(cancelled()),
                    _ = self.slots.wait_for_server() => {}
                }
            }
            let slot = origin_slot(&self.url, &self.opts, &self.cancel).await?;
            // The range may have been shortened while this connection waited.
            let Some(segment) = self.segment(index).filter(|s| s.committed < s.length) else { return Ok(()) };
            if let Some(live) = self.tracker.live().get_mut(&index) {
                live.0 = segment.committed;
            }
            let attempt = segment_attempt(self, &segment, &path, shared.then_some(segment.start)).await;
            let Err(error) = attempt else {
                self.slots.control().productive.remove(&index);
                continue;
            };
            drop(slot);
            let (failure, message, retry_after) = match error {
                Attempt::Fatal(e) => return Err(e),
                Attempt::Transient { failure, message, retry_after } => (failure, message, retry_after),
            };
            let refused = self.slots.adaptive && failure == Failure::HttpStatus(503) && self.slots.defer_refused(backoff(&self.opts, 1, retry_after)).await;
            let alone = !refused && self.opts.max_retries == 0 && self.slots.reserve_retry(index, self.opts.range_retries);
            self.slots.control().productive.remove(&index);
            if refused {
                // This slot is retired; the range waits for a healthy one.
                permit.forget();
                continue;
            }
            drop(permit);
            if alone {
                tokio::select! {
                    _ = self.cancel.cancelled() => return Err(cancelled()),
                    _ = tokio::time::sleep(backoff(&self.opts, 1, retry_after)) => continue,
                }
            }
            let progressed = self.segment(index).is_some_and(|s| s.committed > segment.committed);
            wait_to_retry(&mut failures, progressed, failure, message, retry_after, &self.opts, &self.cancel).await?;
        }
    }

    async fn work(&self, first: u32) -> Result<(), DownloadError> {
        let mut next = Some(first);
        while let Some(index) = next {
            self.fetch(index).await?;
            next = self.steal()?;
        }
        Ok(())
    }
}

async fn segmented(client: &Client, part: &Path, tracker: &Arc<Tracker>, opts: &Options, cancel: &CancellationToken) -> Result<(), DownloadError> {
    let saved = tracker.checkpoint.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let (Some(total), Some(etag), Some(effective)) = (saved.total, saved.etag, saved.effective_url) else {
        return Err(DownloadError::new(Failure::ServerChanged, NO_IDENTITY));
    };
    let shared = saved.single_file;
    if shared && !part.exists() {
        create_shared(part)?;
    }
    *tracker.live() = saved.segments.iter().map(|s| (s.index, (s.committed, s.length))).collect();
    let siblings = cancel.child_token();
    let context = Arc::new(Segmented {
        client: client.clone(),
        url: effective,
        etag,
        total,
        part: part.to_path_buf(),
        shared,
        tracker: tracker.clone(),
        slots: Slots::new(opts),
        opts: opts.clone(),
        cancel: siblings.clone(),
    });
    let mut workers = tokio::task::JoinSet::new();
    for segment in saved.segments {
        let context = context.clone();
        workers.spawn(async move { context.work(segment.index).await });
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

async fn segment_attempt(context: &Segmented, segment: &Segment, path: &Path, start: Option<u64>) -> Result<(), Attempt> {
    let Segmented { url, etag, total, opts, cancel, tracker, .. } = context;
    let from = segment.start + segment.committed;
    let to = segment.start + segment.length - 1;
    let response = tokio::select! {
        _ = cancel.cancelled() => return Err(cancelled().into()),
        r = send(&context.client, url, Some((from, to)), Some(etag), opts) => r?,
    };
    check_status(&response, opts)?;
    if response.status().is_success() {
        tracker.sink.response(&ResponseInfo::of(&response))?;
    }
    let range = response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(parse_content_range);
    if response.status() != StatusCode::PARTIAL_CONTENT
        || range != Some((from, to, *total))
        || response.content_length() != Some(to - from + 1)
        || strong_etag(&response).as_deref() != Some(etag.as_str())
        || response.url().as_str() != url.as_str()
        || !encoding_ok(&response)
    {
        return Err(DownloadError::new(Failure::ServerChanged, "The server changed the file or returned incompatible ranges. Restart fresh using one connection.").into());
    }
    let mut writer = Writer::open(path, start, segment.committed, tracker, Some(segment.index), "A download part changed. Restart required.").await?;
    writer.slots = Some(&context.slots);
    tracker.connections.fetch_add(1, Ordering::Relaxed);
    let result = writer.drain(response, Some(to - from + 1), opts, cancel).await;
    tracker.connections.fetch_sub(1, Ordering::Relaxed);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_splits_in_half_on_a_boundary_while_enough_remains() {
        assert_eq!(split_point(0, 8 * 1024 * 1024, 4), Some(4 * 1024 * 1024));
        assert_eq!(split_point(100, 8 * 1024 * 1024, 4), Some(4 * 1024 * 1024 + 65536));
        assert_eq!(split_point(5 * 1024 * 1024, 8 * 1024 * 1024, 4), None, "under 4 MiB left");
        assert_eq!(split_point(0, 8 * 1024 * 1024, 64), None, "never past 64 segments");
    }
}
