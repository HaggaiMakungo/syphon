//! Owns task transitions, queue admission, durable checkpoints and publication, as `DownloadCoordinator.cs`.
//! One lock guards the tasks and the database; it is never held across an `.await`.

use crate::names::{disposition_filename, free_destination, leaf_filename, response_filename, url_filename};
use crate::policy::{classify, ensure_space, mark_of_the_web, needs_new_link, required_space, retry_delay, same_drive, PAGE_INSTEAD};
use crate::recovery::{assemble, delete_partials, publish, recover_until};
use crate::{category, ensure_category_folders, QueueSchedule, State, Store, StoreError, Task, TransferOptions};
use chrono::Timelike;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use syphon_engine::{probe_size, segment_path, transfer, validate_url, Checkpoint, DownloadError, Failure, Limiter, Options, RequestContext, ResponseInfo, Sink};
use tokio::runtime::Handle;
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use crate::media::{Lookup, MediaInfo};
use crate::music::Spotify;
use inspections::Inspections;

mod accept;
mod collections;
mod duplicates;
mod gif;
mod inspections;
mod links;
mod media;
mod playlist_order;
pub use accept::{AcceptError, Acceptance, BrowserDownload};
pub use links::{LINK_CANNOT_RESUME, LINK_DIFFERENT, LINK_NOT_SAME};
pub use duplicates::Duplicate;
pub use collections::{unique_subfolder, Review, ReviewItem};

const NEEDS_CURRENT_APP: &str = "This download needs the current Syphon app for now.";
const GONE: &str = "That download no longer exists.";
const CLOSING: &str = "Syphon is closing.";
const BUSY: &str = "A selected record changed or is busy. Reopen Clear downloads and try again.";
const WAITING: &str = "Waiting for a download slot…";
const HELD: &str = "Waiting for the scheduled start. Keep Syphon open.";
const UNSAVED: &str = "Progress could not be saved. Check free space and folder access before resuming.";
pub(crate) const BOT_CHECK_COLLECTION_MESSAGE: &str =
    "YouTube is limiting downloads from your connection. Wait a few hours, then choose Try again.";
const BOT_CHECK_SINGLE_MESSAGE: &str =
    "YouTube is limiting downloads from your connection. Wait a few hours, then try again.";

struct Worker {
    cancel: CancellationToken,
    /// The user cancelled, as opposed to pausing.
    cancelled: bool,
    permit: Option<oneshot::Sender<()>>,
    done: CancellationToken,
}

struct Inner {
    store: Option<Store>,
    tasks: HashMap<Uuid, Task>,
    /// Monotonic start of the current timed stretch; queue and pause time are excluded.
    timing: HashMap<Uuid, Instant>,
    workers: HashMap<Uuid, Worker>,
    pending: Vec<Uuid>,
    active: HashSet<Uuid>,
    removing: HashSet<Uuid>,
    /// Downloads whose replacement link is being checked.
    checking: HashSet<Uuid>,
    options: TransferOptions,
    /// Settings that change how connections are made, held until nothing is transferring.
    pending_options: Option<TransferOptions>,
    /// Set while everything is being paused, so no waiting download slips into a freed slot.
    suspended: bool,
    /// New downloads are not split into parts.
    single_by_default: bool,
    /// Minute of the local day, for the schedule.
    clock: Clock,
    /// The schedule and window last acted on.
    observed: Option<(QueueSchedule, bool)>,
    schedule_error: Option<&'static str>,
    closing: bool,
    inspections: Inspections,
    /// Where FFmpeg, FFprobe and yt-dlp are looked for.
    tools: Lookup,
    /// Where Spotify tracks' covers come from.
    spotify: Arc<Spotify>,
    /// Browser sign-ins, never saved: a reopened download asks for them again.
    contexts: HashMap<Uuid, Arc<RequestContext>>,
}

pub type Clock = Arc<dyn Fn() -> u16 + Send + Sync>;

fn local_minute() -> u16 {
    let now = chrono::Local::now();
    (now.hour() * 60 + now.minute()) as u16
}

struct Shared {
    stopping: CancellationToken,
    inner: Mutex<Inner>,
    /// Held from looking for a duplicate until the new download is in the list.
    adding: Mutex<()>,
    changed: watch::Sender<u64>,
    limiter: Arc<Limiter>,
    runtime: Handle,
}

/// Cheap to clone; every clone drives the same queue.
#[derive(Clone)]
pub struct Coordinator {
    shared: Arc<Shared>,
}

fn now() -> String {
    // The form C# writes for a UTC DateTimeOffset.
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, false)
}

fn in_flight(state: State) -> bool {
    matches!(state, State::Starting | State::Downloading | State::Pausing | State::Assembling | State::Publishing)
}

const WAIT_FOR_LINK: &str = "Wait for the download link check to finish.";
const SIGN_IN_FIRST: &str = "Open the original page and use Syphon This to refresh browser sign-in before resuming.";

/// The address a video page is saved under, or `None` for anything else. Playlists are refused.
fn page_url(url: &reqwest::Url) -> Result<Option<reqwest::Url>, String> {
    if crate::media::is_youtube_playlist(url) {
        return Err(NEEDS_CURRENT_APP.into());
    }
    crate::media::is_known_video_page(url).then(|| crate::media::canonical_url(url)).transpose()
}

/// A queued record for `destination`, which has a folder and a filename.
fn new_task(url: &reqwest::Url, destination: &Path) -> Result<Task, String> {
    let id = Uuid::new_v4();
    let name = destination.file_name().and_then(|n| n.to_str()).ok_or("Choose a destination filename.")?;
    let part_path = destination.with_file_name(format!(".{name}.{}.syphon-part", id.simple()));
    serde_json::from_value(serde_json::json!({ "Id": id, "Url": url.as_str(), "Destination": destination, "PartPath": part_path }))
        .map_err(|e| e.to_string())
}

fn engine_options(options: &TransferOptions, task: &Task, limiter: Arc<Limiter>) -> Options {
    let per_file = if task.single_connection { 1 } else { options.maximum_connections_per_file as usize };
    Options {
        connections: per_file,
        // Each failed attempt halves the connections, down to an eighth.
        max_active: Some((per_file >> task.retry_count.min(3)).max(1)),
        adaptive: options.adaptive_connections_enabled,
        range_retries: options.maximum_retries.saturating_sub(task.retry_count),
        limiter: Some((limiter, task.id)),
        connections_per_origin: options.maximum_connections_per_origin as usize,
        context: None,
        segmentation_threshold: options.segmentation_threshold,
        // The coordinator is the only retrier: a wait must not hold a download slot.
        max_retries: 0,
        connect_timeout: options.connect_timeout,
        header_timeout: options.header_timeout,
        body_idle_timeout: options.body_idle_timeout,
        retry_base_delay: options.retry_base_delay,
        retry_max_delay: options.retry_maximum_delay,
        max_server_retry_delay: options.maximum_server_retry_delay,
    }
}

fn can_retain_progress(task: &Task) -> bool {
    // yt-dlp carries on from its own partial files.
    media::requires_extractor(task) || task.sha256.is_some() || (task.total.is_some() && task.etag.is_some())
}

impl Inner {
    /// The settings as last asked for, applied or not.
    fn effective(&self) -> &TransferOptions {
        self.pending_options.as_ref().unwrap_or(&self.options)
    }

    fn schedule(&self) -> QueueSchedule {
        self.effective().schedule.unwrap_or_default()
    }

    fn window_open(&self) -> bool {
        self.schedule().is_open((self.clock)())
    }

    fn next_queue_order(&self) -> u64 {
        self.tasks.values().map(|t| t.queue_order).max().unwrap_or(0) + 1
    }

    /// Persist first, then show: what the UI sees is never ahead of the database.
    fn set(&mut self, mut task: Task) -> Result<(), String> {
        let tick = Instant::now();
        match self.tasks.get(&task.id) {
            Some(prior) => {
                if let Some(since) = self.timing.get(&task.id) {
                    task.active_seconds = prior.active_seconds + tick.duration_since(*since).as_secs_f64();
                }
                if task.state != prior.state && matches!(task.state, State::Completed | State::Failed | State::Cancelled) {
                    task.finished_at = Some(now());
                }
                if task.state == State::Starting && task.started_at.is_none() {
                    task.started_at = Some(now());
                    task.has_timing = prior.created_at.is_some() && prior.committed == 0;
                }
            }
            None => {
                task.created_at = Some(now());
                task.queue_order = self.next_queue_order();
                task.has_timing = true;
            }
        }
        self.store.as_ref().ok_or(CLOSING)?.save(&task).map_err(|e| e.to_string())?;
        if in_flight(task.state) {
            self.timing.insert(task.id, tick);
        } else {
            self.timing.remove(&task.id);
        }
        self.tasks.insert(task.id, task);
        Ok(())
    }

    /// A signed-in download whose sign-in was lost when the app closed.
    fn signed_out(&self, task: &Task) -> bool {
        task.requires_browser_context && !self.contexts.contains_key(&task.id)
    }

    /// Where every other download saves to.
    fn destinations_besides(&self, id: Uuid) -> Vec<PathBuf> {
        self.tasks.values().filter(|t| t.id != id).map(|t| t.destination.clone()).collect()
    }

    fn change(&mut self, id: Uuid, edit: impl FnOnce(&mut Task)) -> Result<(), String> {
        let mut task = self.tasks.get(&id).ok_or(GONE)?.clone();
        edit(&mut task);
        self.set(task)
    }

    fn fail(&mut self, id: Uuid, error: &DownloadError) {
        let Some(mut task) = self.tasks.get(&id).cloned() else { return };
        task.state = State::Failed;
        task.received = task.committed;
        task.retry_at = None;
        task.connections = 0;
        task.bytes_per_second = 0.0;
        task.restart_required |= error.failure == Failure::ServerChanged;
        task.diagnostic = Some(diagnostic(error));
        let (code, mut message) = classify(error);
        if code == "bot-check" && task.spotify_track.is_some() && task.spotify_collection.is_none() {
            message = BOT_CHECK_SINGLE_MESSAGE.into();
        }
        task.failure_code = Some(code);
        task.message = message;
        if let Err(reason) = self.set(task.clone()) {
            // The last saved checkpoint stays authoritative while storage itself is failing.
            task.message = UNSAVED.into();
            task.diagnostic = Some(reason);
            self.timing.remove(&id);
            self.tasks.insert(id, task);
        }
    }

    /// Hands free slots to the highest priority, then oldest, waiting task.
    fn pump(&mut self) {
        if self.suspended {
            return;
        }
        if self.pending_options.is_some() {
            if !self.active.is_empty() {
                return;
            }
            self.options = self.pending_options.take().unwrap_or_else(|| self.options.clone());
        }
        if !self.window_open() {
            return;
        }
        while !self.closing && self.active.len() < self.options.maximum_concurrent_downloads as usize {
            let active_collections: HashSet<Uuid> = self
                .active
                .iter()
                .filter_map(|id| self.tasks.get(id).and_then(|t| t.spotify_collection.as_ref().map(|c| c.id)))
                .collect();
            let next = self
                .pending
                .iter()
                .enumerate()
                .filter(|(_, id)| {
                    !self
                        .tasks
                        .get(id)
                        .and_then(|t| t.spotify_collection.as_ref().map(|c| c.id))
                        .is_some_and(|cid| active_collections.contains(&cid))
                })
                .min_by_key(|(_, id)| self.tasks.get(id).map_or((0, u64::MAX), |t| (-t.priority, t.queue_order)));
            let Some((index, _)) = next else { return };
            let id = self.pending.remove(index);
            if self.active.contains(&id) || self.workers.get(&id).is_none_or(|w| w.cancel.is_cancelled()) {
                continue;
            }
            let started = self.change(id, |t| {
                t.state = State::Starting;
                t.retry_at = None;
                t.message = "Connecting…".into();
            });
            let permit = self.workers.get_mut(&id).and_then(|w| w.permit.take());
            match (started, permit) {
                (Ok(()), Some(permit)) => {
                    self.active.insert(id);
                    let _ = permit.send(());
                }
                // Dropping the permit ends the worker.
                (Err(reason), _) => self.fail(id, &DownloadError::new(Failure::FileSystem, reason)),
                (Ok(()), None) => {}
            }
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn notify(&self) {
        self.changed.send_modify(|version| *version += 1);
    }
}

/// A sign-in page, most likely, where a file was expected.
fn is_web_page(info: &ResponseInfo, destination: &Path, unnamed: bool) -> bool {
    let first = |header: &Option<String>| header.as_deref().and_then(|h| h.split(';').next()).unwrap_or_default().trim().to_ascii_lowercase();
    let page = |name: &Path| name.extension().is_some_and(|e| ["html", "htm", "xhtml"].iter().any(|ext| e.eq_ignore_ascii_case(ext)));
    // A name still to come from the server may say that the file is a page.
    let wanted = page(destination) || unnamed && info.disposition.as_deref().and_then(disposition_filename).is_some_and(|name| page(Path::new(&name)));
    matches!(first(&info.content_type).as_str(), "text/html" | "application/xhtml+xml") && first(&info.disposition) != "attachment" && !wanted
}

fn diagnostic(error: &DownloadError) -> String {
    match error.failure {
        Failure::UnexpectedResponse if error.message == PAGE_INSTEAD => "Browser returned a page instead of a file".into(),
        Failure::HttpStatus(code) => format!("HTTP {code}"),
        Failure::Network | Failure::Timeout | Failure::SecureConnection => format!("Network: {}", error.message),
        _ => error.diagnostic.clone().unwrap_or_else(|| error.message.clone()),
    }
}

/// Persists the engine's checkpoints into the task record.
struct TaskSink {
    shared: Arc<Shared>,
    id: Uuid,
    started: Instant,
    base: u64,
    /// Set once the size is known to fit, or the reason it does not.
    space: Mutex<Option<Result<(), DownloadError>>>,
    /// Signalled once a response turns out to have no length.
    unsized_response: tokio::sync::Notify,
}

fn begin_downloading(task: &mut Task) {
    if task.state == State::Starting {
        task.state = State::Downloading;
        task.message = match task.segments.len() {
            0 => "Downloading…".into(),
            parts => format!("Downloading with up to {parts} connections…"),
        };
    }
}

impl TaskSink {
    /// The size is first known here, before the file is filled.
    fn check_space(&self, checkpoint: &Checkpoint) -> std::io::Result<()> {
        let Some(total) = checkpoint.total else { return Ok(()) };
        let mut space = self.space.lock().unwrap_or_else(|e| e.into_inner());
        let result = space.get_or_insert_with(|| {
            let (protect, part) = {
                let inner = self.shared.lock();
                (inner.options.disk_space_protection_enabled, inner.tasks.get(&self.id).map(|t| t.part_path.clone()))
            };
            match part {
                Some(part) if protect => ensure_space(&part, required_space(total, checkpoint.committed, !checkpoint.single_file && !checkpoint.segments.is_empty())),
                _ => Ok(()),
            }
        });
        result.clone().map_err(|e| std::io::Error::other(e.message))
    }
}

impl Sink for TaskSink {
    /// A download still waiting for its server name takes it here, saved before any byte is written.
    fn response(&self, info: &ResponseInfo) -> Result<(), DownloadError> {
        let mut inner = self.shared.lock();
        let Some(task) = inner.tasks.get(&self.id) else { return Ok(()) };
        if task.media_format.is_none() && is_web_page(info, &task.destination, task.resolve_filename_from_response) {
            return Err(DownloadError::new(Failure::UnexpectedResponse, PAGE_INSTEAD));
        }
        if !task.resolve_filename_from_response {
            return Ok(());
        }
        let refused = |reason: String| DownloadError::new(Failure::FileSystem, reason);
        let current = task.destination.file_name().and_then(|n| n.to_str()).unwrap_or("download.bin");
        let name = response_filename(&info.url, info.disposition.as_deref()).unwrap_or_else(|| current.to_string());
        let current_folder = task.destination.parent().ok_or_else(|| refused("Choose a destination filename.".into()))?;
        let folder = if task.extra.get("Categorize").and_then(Value::as_bool) == Some(true) {
            let root = current_folder.parent().ok_or_else(|| refused("Choose a destination filename.".into()))?;
            let folder = sorted(root, &name).map_err(refused)?;
            // A finished file is moved within one drive, and a category folder can be a link to another.
            let reachable = task.part_path.parent().is_some_and(|part| same_drive(part, &folder));
            if reachable { folder } else { current_folder.to_path_buf() }
        } else {
            current_folder.to_path_buf()
        };
        let destination = free_destination(&folder, &name, &inner.destinations_besides(self.id)).map_err(refused)?;
        inner
            .change(self.id, |t| {
                t.destination = destination;
                t.resolve_filename_from_response = false;
            })
            .map_err(refused)?;
        drop(inner);
        self.shared.notify();
        Ok(())
    }

    fn commit(&self, checkpoint: &Checkpoint) -> std::io::Result<()> {
        self.check_space(checkpoint)?;
        let saved = self.shared.lock().change(self.id, |t| {
            t.etag = checkpoint.etag.clone();
            t.effective_url = checkpoint.effective_url.clone();
            // A size confirmed beside the transfer outlives checkpoints that do not know it.
            t.total = checkpoint.total.or(t.total.filter(|_| checkpoint.committed > 0));
            if t.total.is_some() {
                (t.estimated_total, t.size_estimate_source) = (None, None);
            }
            t.committed = checkpoint.committed;
            t.received = t.received.max(checkpoint.committed);
            t.blocks = checkpoint.blocks.clone();
            t.segments = checkpoint.segments.clone();
            t.single_file = checkpoint.single_file;
            t.server_sha256 = checkpoint.server_sha256.clone();
            begin_downloading(t);
        });
        if checkpoint.total.is_none() && checkpoint.effective_url.is_some() {
            self.unsized_response.notify_one();
        }
        self.shared.notify();
        saved.map_err(std::io::Error::other)
    }

    fn confirmed_total(&self) -> Option<u64> {
        self.shared.lock().tasks.get(&self.id).and_then(|t| t.total)
    }

    fn progress(&self, received: u64, connections: u32) {
        let mut inner = self.shared.lock();
        if inner.tasks.get(&self.id).is_some_and(|t| t.state == State::Starting) {
            // A failure here resurfaces at the next commit.
            let _ = inner.change(self.id, begin_downloading);
        }
        if let Some(t) = inner.tasks.get_mut(&self.id) {
            t.received = received;
            t.connections = connections;
            t.bytes_per_second = received.saturating_sub(self.base) as f64 / self.started.elapsed().as_secs_f64().max(0.001);
        }
        drop(inner);
        self.shared.notify();
    }
}

/// `DiscoverAndPublishSizeAsync`: shows what a one-byte range request says about a download whose
/// response had no length.
async fn discover_size(sink: &TaskSink, url: &str, options: &Options, cancel: &CancellationToken) {
    sink.unsized_response.notified().await;
    let known = sink.shared.lock().tasks.get(&sink.id).and_then(|t| Some((t.effective_url.clone()?, t.etag.clone())));
    let Some((effective, etag)) = known else { return };
    let Some((size, confirmed)) = probe_size(url, &effective, etag.as_deref(), options, cancel.child_token()).await else { return };
    if let Some(t) = sink.shared.lock().tasks.get_mut(&sink.id) {
        if t.total.is_none() && t.state == State::Downloading {
            if confirmed && t.received <= size {
                (t.total, t.estimated_total, t.size_estimate_source) = (Some(size), None, None);
            } else if !confirmed && size > t.received {
                (t.estimated_total, t.size_estimate_source) = (Some(size), Some("Server size metadata; the source did not supply a matching strong file identity.".into()));
            }
        }
    }
    sink.shared.notify();
}

fn cancelled() -> DownloadError {
    DownloadError::new(Failure::Cancelled, "Cancelled. Unfinished data is retained.")
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, DownloadError> {
    tokio::task::spawn_blocking(work).await.map_err(|e| DownloadError::new(Failure::FileSystem, e.to_string()))
}

/// Releases the task's slot however the worker ends, a panic included.
struct Finish {
    shared: Arc<Shared>,
    id: Uuid,
    done: CancellationToken,
}

impl Drop for Finish {
    fn drop(&mut self) {
        let mut inner = self.shared.lock();
        inner.active.remove(&self.id);
        inner.workers.remove(&self.id);
        inner.pending.retain(|id| *id != self.id);
        inner.pump();
        drop(inner);
        self.shared.notify();
        self.done.cancel();
    }
}

/// Records the wait and gives up the slot, or says why there will be no retry.
fn schedule_retry(shared: &Shared, id: Uuid, error: &DownloadError) -> Result<Duration, DownloadError> {
    let mut inner = shared.lock();
    let storage = |reason: String| DownloadError::new(Failure::FileSystem, reason);
    let task = inner.tasks.get(&id).ok_or_else(|| storage(GONE.into()))?;
    if task.committed > 0 && task.sha256.is_none() && (task.etag.is_none() || task.total.is_none()) {
        return Err(DownloadError::new(Failure::ServerChanged, "The connection was interrupted and this server cannot safely resume. Restart required."));
    }
    let (made, maximum) = (task.retry_count, inner.options.maximum_retries);
    if made >= maximum {
        return Err(error.clone());
    }
    let attempt = made + 1;
    let delay = retry_delay(attempt, error.retry_after, &inner.options);
    let retry_at = (chrono::Utc::now() + delay).to_rfc3339_opts(chrono::SecondsFormat::Micros, false);
    inner
        .change(id, |t| {
            t.state = State::RetryWaiting;
            t.retry_count = attempt;
            t.retry_at = Some(retry_at);
            t.bytes_per_second = 0.0;
            t.connections = 0;
            t.received = t.committed;
            t.message = format!("Connection interrupted or server busy. Retry {attempt} of {maximum} scheduled.");
            t.diagnostic = Some(diagnostic(error));
        })
        .map_err(storage)?;
    inner.active.remove(&id);
    inner.pump();
    Ok(delay)
}

/// Rejoins the back of the queue after a wait.
fn requeue(shared: &Shared, id: Uuid, cancel: &CancellationToken) -> Result<oneshot::Receiver<()>, DownloadError> {
    let mut inner = shared.lock();
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let order = inner.next_queue_order();
    inner
        .change(id, |t| {
            t.state = State::Queued;
            t.retry_at = None;
            t.queue_order = order;
            t.message = WAITING.into();
        })
        .map_err(|reason| DownloadError::new(Failure::FileSystem, reason))?;
    let (permit, granted) = oneshot::channel();
    inner.workers.get_mut(&id).ok_or_else(cancelled)?.permit = Some(permit);
    inner.pending.push(id);
    inner.pump();
    Ok(granted)
}

/// Attempts until the download finishes, is stopped, or fails for good.
async fn attempts(shared: &Arc<Shared>, id: Uuid, cancel: &CancellationToken, mut permit: oneshot::Receiver<()>) -> Result<(), DownloadError> {
    loop {
        let admitted = tokio::select! {
            _ = cancel.cancelled() => false,
            granted = permit => granted.is_ok(),
        };
        if !admitted {
            return if cancel.is_cancelled() { Err(cancelled()) } else { Ok(()) };
        }
        let error = match attempt(shared, id, cancel).await {
            Err(error) if error.transient && !cancel.is_cancelled() => error,
            finished => return finished,
        };
        let delay = schedule_retry(shared, id, &error)?;
        shared.notify();
        tokio::select! {
            _ = cancel.cancelled() => return Err(cancelled()),
            _ = tokio::time::sleep(delay) => {}
        }
        permit = requeue(shared, id, cancel)?;
        shared.notify();
    }
}

async fn run(shared: Arc<Shared>, id: Uuid, cancel: CancellationToken, permit: oneshot::Receiver<()>, done: CancellationToken) {
    let _finish = Finish { shared: shared.clone(), id, done };
    let Err(error) = attempts(&shared, id, &cancel, permit).await else { return };
    let mut inner = shared.lock();
    if !cancel.is_cancelled() {
        if classify(&error).0 == "bot-check" {
            if let Some(collection_id) = inner.tasks.get(&id).and_then(|t| t.spotify_collection.as_ref().map(|c| c.id)) {
                if let Some(mut task) = inner.tasks.get(&id).cloned() {
                    task.state = State::Paused;
                    task.received = task.committed;
                    task.retry_at = None;
                    task.connections = 0;
                    task.bytes_per_second = 0.0;
                    task.diagnostic = Some(diagnostic(&error));
                    task.failure_code = Some("bot-check".into());
                    task.message = BOT_CHECK_COLLECTION_MESSAGE.into();
                    if let Err(reason) = inner.set(task.clone()) {
                        task.message = UNSAVED.into();
                        task.diagnostic = Some(reason);
                        inner.timing.remove(&id);
                        inner.tasks.insert(id, task);
                    }
                }
                let others: Vec<Uuid> = inner
                    .tasks
                    .values()
                    .filter(|t| t.id != id && inner.workers.contains_key(&t.id) && t.spotify_collection.as_ref().is_some_and(|c| c.id == collection_id))
                    .map(|t| t.id)
                    .collect();
                for other in others {
                    begin_pause(&mut inner, other, false);
                }
                return;
            }
        }
        inner.fail(id, &error);
        return;
    }
    let by_user = inner.workers.get(&id).is_some_and(|w| w.cancelled);
    let saved = inner.change(id, |t| {
        let retain = can_retain_progress(t);
        let had = t.received;
        t.state = if by_user { State::Cancelled } else { State::Paused };
        t.received = t.committed;
        t.bytes_per_second = 0.0;
        t.retry_at = None;
        t.connections = 0;
        t.restart_required |= t.committed > 0 && !retain;
        t.message = if !by_user && had > 0 && !retain {
            "Paused. Restart to download from the beginning.".into()
        } else if by_user {
            "Cancelled. Partial data retained.".into()
        } else {
            "Paused. Progress saved.".into()
        };
    });
    if let Err(reason) = saved {
        inner.fail(id, &DownloadError::new(Failure::FileSystem, reason));
    }
}

/// One admitted run: verify what is on disk, transfer the rest, join and publish.
async fn attempt(shared: &Arc<Shared>, id: Uuid, cancel: &CancellationToken) -> Result<(), DownloadError> {
    let storage = |reason: String| DownloadError::new(Failure::FileSystem, reason);
    let snapshot = |shared: &Shared| shared.lock().tasks.get(&id).cloned().ok_or_else(|| storage(GONE.into()));

    let before = snapshot(shared)?;
    let (marking, protect) = {
        let options = &shared.lock().options;
        (options.mark_of_the_web_enabled, options.disk_space_protection_enabled)
    };
    let stop = cancel.clone();
    let Some(recovered) = blocking(move || recover_marked(before, marking, &stop)).await? else {
        return Err(cancelled());
    };
    let mut recovered = recovered;
    {
        let mut inner = shared.lock();
        // The browser may have signed the task in while the files were checked.
        if let Some(now) = inner.tasks.get(&id) {
            recovered.requires_browser_context = now.requires_browser_context;
        }
        if recovered.state == State::Completed {
            return inner.set(recovered).map_err(storage);
        }
        if recovered.state == State::Failed && !recovered.restart_required {
            return Err(DownloadError::new(Failure::FileSystem, recovered.message));
        }
        inner.set(Task { state: State::Starting, message: "Connecting…".into(), ..recovered }).map_err(storage)?;
    }
    shared.notify();
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let task = snapshot(shared)?;
    if task.restart_required {
        return Err(DownloadError::new(Failure::ServerChanged, task.message));
    }
    // A name still to come from the server is made unique when it arrives.
    if !task.resolve_filename_from_response && task.destination.exists() {
        return Err(DownloadError::new(Failure::DestinationExists, "The destination already exists. Choose a different filename."));
    }

    if task.sha256.is_none() && task.media_format.is_some() {
        media::transfer(shared, id, cancel).await?;
    } else if task.sha256.is_none() {
        if let (true, Some(total)) = (protect, task.total) {
            ensure_space(&task.part_path, required_space(total, task.committed, task.needs_second_copy()))?;
        }
        let from = Checkpoint {
            etag: task.etag.clone(),
            effective_url: task.effective_url.clone(),
            total: task.total,
            committed: task.committed,
            blocks: task.blocks.clone(),
            segments: task.segments.clone(),
            single_file: task.single_file,
            server_sha256: task.server_sha256.clone(),
        };
        let mut options = engine_options(&shared.lock().options, &task, shared.limiter.clone());
        options.context = shared.lock().contexts.get(&id).cloned();
        let sink = Arc::new(TaskSink { shared: shared.clone(), id, started: Instant::now(), base: task.committed, space: Mutex::new(None), unsized_response: Default::default() });
        let transferring = transfer(&task.url, &task.part_path, from, &options, sink.clone(), cancel.clone());
        // Beside the transfer, never ahead of it: finishing drops a question still unanswered.
        let sizing = discover_size(&sink, &task.url, &options, cancel);
        tokio::pin!(transferring, sizing);
        let mut asked = false;
        let outcome = loop {
            tokio::select! {
                outcome = &mut transferring => break outcome,
                () = &mut sizing, if !asked => asked = true,
            }
        };
        if let Some(Err(full)) = sink.space.lock().unwrap_or_else(|e| e.into_inner()).take() {
            return Err(full);
        }
        let done = outcome?;
        let digest = if done.segments.is_empty() {
            let (part, stop) = (task.part_path.clone(), cancel.clone());
            blocking(move || hash_file(&part, &stop)).await??
        } else {
            shared.lock().change(id, |t| {
                t.state = State::Assembling;
                t.connections = 0;
                t.message = if t.single_file { "Verifying your download…".into() } else { "Verifying and joining download parts…".into() };
            }).map_err(storage)?;
            shared.notify();
            let (joining, token) = (snapshot(shared)?, cancel.clone());
            if let (true, true, Some(total)) = (protect, joining.needs_second_copy(), joining.total) {
                ensure_space(&joining.part_path, total)?;
            }
            blocking(move || assemble(&joining, &token)).await??
        };
        shared.lock().change(id, |t| {
            t.sha256 = Some(digest);
            t.total = Some(t.committed);
            t.received = t.committed;
        }).map_err(storage)?;
    }

    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let (ready, journal, stop) = (snapshot(shared)?, shared.clone(), cancel.clone());
    // Not the one from before the transfer, which may have named the file.
    let destination = ready.destination.clone();
    blocking(move || {
        publish(&ready, &stop, || {
            journal
                .lock()
                .change(id, |t| {
                    t.state = State::Publishing;
                    t.publication_pending = true;
                    t.message = "Saving your completed file…".into();
                })
                .map_err(|reason| DownloadError::new(Failure::FileSystem, reason))
        })
    })
    .await??;
    if marking {
        mark_of_the_web(&destination, &task.url, None);
    }
    shared.lock().change(id, |t| {
        t.state = State::Completed;
        t.publication_pending = false;
        t.received = t.committed;
        t.bytes_per_second = 0.0;
        t.connections = 0;
        t.diagnostic = None;
        t.message = "Download complete.".into();
    }).map_err(storage)?;
    if shared.lock().tasks.get(&id).is_some_and(|t| t.replacement_target.is_some()) {
        let coordinator = Coordinator { shared: shared.clone() };
        blocking(move || coordinator.finish_replacement(id)).await?;
    }
    // The record points at a verified final file; leftover segments are cleanup only.
    for segment in &snapshot(shared)?.segments {
        let _ = std::fs::remove_file(segment_path(&task.part_path, segment.index));
    }
    Ok(())
}

fn hash_file(path: &Path, cancel: &CancellationToken) -> Result<String, DownloadError> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let count = std::io::Read::read(&mut file, &mut buffer)?;
        if count == 0 {
            return Ok(hex::encode(hasher.finalize()));
        }
        hasher.update(&buffer[..count]);
    }
}

/// `recover`, re-marking a file whose publication a crash interrupted; `None` once cancelled.
fn recover_marked(task: Task, marking: bool, cancel: &CancellationToken) -> Option<Task> {
    let pending = task.publication_pending;
    let recovered = recover_until(task, cancel)?;
    if marking && pending && recovered.state == State::Completed {
        mark_of_the_web(&recovered.destination, &recovered.url, None);
    }
    Some(recovered)
}

/// Marks one download as pausing and returns what completes when its progress is saved.
fn begin_pause(inner: &mut Inner, id: Uuid, cancel: bool) -> Option<CancellationToken> {
    if let Some(worker) = inner.workers.get_mut(&id) {
        worker.cancelled = cancel;
        let (token, done) = (worker.cancel.clone(), worker.done.clone());
        let _ = inner.change(id, |t| {
            t.state = State::Pausing;
            t.retry_at = None;
            t.message = "Saving progress…".into();
        });
        token.cancel();
        return Some(done);
    }
    if inner.tasks.get(&id).is_some_and(|t| !matches!(t.state, State::Completed | State::Failed | State::Cancelled)) {
        let _ = inner.change(id, |t| {
            t.state = if cancel { State::Cancelled } else { State::Paused };
            t.retry_at = None;
            t.message = if cancel { "Cancelled. Partial data retained.".into() } else { "Paused.".into() };
        });
    }
    None
}

/// The folder under the downloads folder `root` that a plain file called `name` belongs in.
fn sorted(root: &Path, name: &str) -> Result<PathBuf, String> {
    ensure_category_folders(root).map_err(|e| e.to_string())?;
    Ok(root.join(category(name, None)))
}

/// Lifts `pause_all`'s hold on the queue, however it ends.
struct Unsuspend(Arc<Shared>);

impl Drop for Unsuspend {
    fn drop(&mut self) {
        let mut inner = self.0.lock();
        inner.suspended = false;
        inner.pump();
    }
}

fn open_store(directory: &Path) -> Result<Store, StoreError> {
    let mut attempt = 0;
    loop {
        match Store::open(directory) {
            // Windows can briefly keep a killed owner's handle; a live owner outlasts these tries.
            Err(StoreError::InUse) if attempt < 5 => {}
            Err(StoreError::Io(message)) if attempt < 5 && (message.contains("locked") || message.contains("busy")) => {}
            other => return other,
        }
        std::thread::sleep(Duration::from_millis(50 << attempt));
        attempt += 1;
    }
}

/// Loads the history and brings each record back in line with its files.
fn load(directory: &Path, options: TransferOptions, clock: Clock) -> Result<Inner, StoreError> {
    let store = open_store(directory)?;
    let saved = store.load()?;
    let mut inner = Inner {
        store: Some(store),
        tasks: HashMap::new(),
        timing: HashMap::new(),
        workers: HashMap::new(),
        pending: Vec::new(),
        active: HashSet::new(),
        removing: HashSet::new(),
        checking: HashSet::new(),
        options,
        pending_options: None,
        suspended: false,
        single_by_default: false,
        clock,
        observed: None,
        schedule_error: None,
        closing: false,
        inspections: Inspections::default(),
        tools: Lookup::from_environment(),
        spotify: Arc::new(Spotify::new()),
        contexts: HashMap::new(),
    };
    let mut position = 0;
    for record in saved {
        let mut task = recover_marked(record, inner.options.mark_of_the_web_enabled, &CancellationToken::new()).expect("never cancelled");
        if task.queue_order == 0 {
            task.queue_order = position + 1;
        }
        position = position.max(task.queue_order);
        // Nothing runs by itself after a restart, media records (untouched by recovery) included.
        if matches!(task.state, State::Queued | State::RetryWaiting) || in_flight(task.state) {
            task.state = State::Paused;
            task.retry_at = None;
            task.message = "Paused after reopening. Resume when ready.".into();
        }
        inner.store.as_ref().map_or(Ok(()), |s| s.save(&task))?;
        inner.tasks.insert(task.id, task);
    }
    Ok(inner)
}

impl Coordinator {
    pub async fn open(directory: &Path, options: TransferOptions) -> Result<Self, StoreError> {
        Self::open_with_clock(directory, options, Arc::new(local_minute)).await
    }

    /// `open` with the schedule's idea of the time supplied, as minutes after local midnight.
    pub async fn open_with_clock(directory: &Path, options: TransferOptions, clock: Clock) -> Result<Self, StoreError> {
        options.validate().map_err(StoreError::Io)?;
        let directory = directory.to_path_buf();
        let inner = tokio::task::spawn_blocking(move || load(&directory, options, clock)).await.map_err(|e| StoreError::Io(e.to_string()))??;
        let limiter = Arc::new(Limiter::new());
        limiter.set_global(inner.options.global_bytes_per_second).map_err(|e| StoreError::Io(e.message))?;
        for task in inner.tasks.values() {
            // A stored rate outside the allowed range is ignored rather than failing the whole history.
            let _ = limiter.set_task(task.id, task.speed_limit_bytes_per_second);
        }
        let shared = Shared { stopping: CancellationToken::new(), inner: Mutex::new(inner), adding: Mutex::default(), changed: watch::channel(0).0, limiter, runtime: Handle::current() };
        let coordinator = Self { shared: Arc::new(shared) };
        // A replacement downloaded but not yet swapped in when the app closed. Not waited for: it
        // hashes whole files, and one that cannot finish is tried again at every start.
        let unfinished: Vec<Uuid> = coordinator.tasks().iter().filter(|t| t.state == State::Completed && t.replacement_target.is_some()).map(|t| t.id).collect();
        let finishing = coordinator.clone();
        tokio::task::spawn_blocking(move || unfinished.into_iter().for_each(|id| finishing.finish_replacement(id)));
        coordinator.refresh_schedule().await;
        coordinator.follow_schedule();
        Ok(coordinator)
    }

    pub fn get(&self, id: Uuid) -> Option<Task> {
        self.shared.lock().tasks.get(&id).cloned()
    }

    /// Highest priority first, then queue position.
    pub fn tasks(&self) -> Vec<Task> {
        let mut tasks: Vec<Task> = self.shared.lock().tasks.values().cloned().collect();
        tasks.sort_by_key(|t| (-t.priority, t.queue_order));
        tasks
    }

    /// Bumps whenever a task changes.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.shared.changed.subscribe()
    }

    /// Records a download; call `resume` to start it.
    pub fn add(&self, url: &str, destination: &Path, add_paused: bool) -> Result<Task, String> {
        let mut parsed = validate_url(url).map_err(|e| e.message)?;
        let mut destination = destination.to_path_buf();
        let page = page_url(&parsed)?;
        let media = page.is_some();
        if let Some(page) = page {
            parsed = page;
            destination.set_extension("mp4");
        }
        let destination = std::path::absolute(destination).map_err(|_| "Choose a destination filename.")?;
        if destination.parent().is_none() || destination.file_name().and_then(|n| n.to_str()).is_none() {
            return Err("Choose a destination filename.".into());
        }
        let mut inner = self.shared.lock();
        if inner.closing {
            return Err(CLOSING.into());
        }
        let wanted = destination.to_string_lossy().to_lowercase();
        if inner.tasks.values().any(|t| t.state != State::Completed && t.destination.to_string_lossy().to_lowercase() == wanted) {
            return Err("A task already uses this destination. Select it to resume or choose a different filename.".into());
        }
        let mut task = new_task(&parsed, &destination)?;
        task.single_connection = inner.single_by_default;
        task.media_format = media.then(|| "mp4".into());
        if add_paused {
            task.state = State::Paused;
            task.message = "Added to queue. Select Resume to start.".into();
        }
        let id = task.id;
        inner.set(task)?;
        let added = inner.tasks[&id].clone();
        drop(inner);
        self.shared.notify();
        Ok(added)
    }

    /// Records a link to be saved in `folder`, the downloads folder, under `name`, or else under the name the server
    /// gives; never over a file or another download. Call `resume` to start it.
    pub fn add_link(&self, url: &str, folder: &Path, name: Option<&str>) -> Result<Task, String> {
        self.add_link_in(url, folder, name, true)
    }

    /// `add_link`; a folder the person chose is used as it is, not sorted into a folder for the kind of file.
    pub fn add_link_in(&self, url: &str, folder: &Path, name: Option<&str>, sort: bool) -> Result<Task, String> {
        let mut parsed = validate_url(url).map_err(|e| e.message)?;
        let page = page_url(&parsed)?;
        let media = page.is_some();
        parsed = page.unwrap_or(parsed);
        let folder = std::path::absolute(folder).map_err(|_| "Choose a destination filename.")?;
        let chosen = name.and_then(leaf_filename);
        let provisional = match &chosen {
            Some(name) if media => Path::new(name).with_extension("mp4").to_string_lossy().into_owned(),
            Some(name) => name.clone(),
            None if media => format!("{}.mp4", crate::media::placeholder_stem(&parsed)),
            None => url_filename(&parsed),
        };
        let categorize = !media && sort;
        let folder = if categorize { sorted(&folder, &provisional)? } else { folder };
        let mut inner = self.shared.lock();
        if inner.closing {
            return Err(CLOSING.into());
        }
        let destination = free_destination(&folder, &provisional, &inner.destinations_besides(Uuid::nil()))?;
        let mut task = new_task(&parsed, &destination)?;
        task.single_connection = inner.single_by_default;
        task.resolve_filename_from_response = chosen.is_none() && !media;
        if categorize {
            task.extra.insert("Categorize".into(), Value::Bool(true));
        }
        // A video page is renamed to its title unless the person chose the name.
        if chosen.is_some() && media {
            task.extra.insert("PreserveFilename".into(), Value::Bool(true));
        }
        task.media_format = media.then(|| "mp4".into());
        let id = task.id;
        inner.set(task)?;
        let added = inner.tasks[&id].clone();
        drop(inner);
        self.shared.notify();
        Ok(added)
    }

    /// What the Add dialog asks for a new task before it starts: one connection only, and left paused.
    pub fn prepare(&self, id: Uuid, single_connection: bool, paused: bool) -> Result<(), String> {
        let mut inner = self.shared.lock();
        inner.change(id, |t| {
            t.single_connection |= single_connection;
            if paused {
                t.state = State::Paused;
                t.message = "Added to queue. Select Resume to start.".into();
            }
        })?;
        drop(inner);
        self.shared.notify();
        Ok(())
    }

    /// Looks for the media tools somewhere else.
    pub fn use_media_tools(&self, tools: Lookup) {
        self.shared.lock().tools = tools;
    }

    /// Asks somewhere else than Spotify's own hosts.
    pub fn use_spotify(&self, spotify: Spotify) {
        self.shared.lock().spotify = Arc::new(spotify);
    }

    pub(crate) fn media_tools(&self) -> Lookup {
        self.shared.lock().tools.clone()
    }

    /// Keeps what a media menu looked up for two minutes, for the download that follows.
    pub fn remember_inspection(&self, id: Uuid, url: &reqwest::Url, info: MediaInfo) {
        self.shared.lock().inspections.remember(id, url, info, Instant::now());
    }

    pub fn resume(&self, id: Uuid) -> Result<(), String> {
        let mut inner = self.shared.lock();
        if inner.closing {
            return Err(CLOSING.into());
        }
        let task = inner.tasks.get(&id).ok_or(GONE)?;
        if inner.workers.contains_key(&id) || inner.removing.contains(&id) || task.state == State::Completed {
            return Ok(());
        }
        if inner.checking.contains(&id) {
            return Err("This download's new link is being checked.".into());
        }
        if task.restart_required {
            return Err(task.message.clone());
        }
        if inner.signed_out(task) {
            return Err(SIGN_IN_FIRST.into());
        }
        let open = inner.window_open();
        inner.change(id, |t| {
            t.state = State::Queued;
            t.message = if open { WAITING.into() } else { HELD.into() };
            t.bytes_per_second = 0.0;
            t.retry_at = None;
            t.retry_count = 0;
            t.diagnostic = None;
            t.failure_code = None;
            t.finished_at = None;
        })?;
        let (cancel, done) = (CancellationToken::new(), CancellationToken::new());
        let (permit, granted) = oneshot::channel();
        inner.workers.insert(id, Worker { cancel: cancel.clone(), cancelled: false, permit: Some(permit), done: done.clone() });
        inner.pending.push(id);
        self.shared.runtime.spawn(run(self.shared.clone(), id, cancel, granted, done));
        inner.pump();
        drop(inner);
        self.shared.notify();
        Ok(())
    }

    /// Retries a failed download only; a completed, paused or cancelled one is left alone.
    pub fn retry_failed(&self, id: Uuid) -> Result<bool, String> {
        let restart = {
            let inner = self.shared.lock();
            let task = inner.tasks.get(&id).ok_or(GONE)?;
            if task.state != State::Failed {
                return Ok(false);
            }
            if let Some(why) = needs_new_link(task) {
                return Err(why.into());
            }
            if inner.signed_out(task) {
                return Err("Open the original page and send it again with browser sign-in enabled in Syphon This.".into());
            }
            if inner.workers.contains_key(&id) || inner.removing.contains(&id) {
                return Err("This item is still finishing an operation. Try again shortly.".into());
            }
            task.restart_required
        };
        if restart {
            self.restart(id, None)?;
        } else {
            self.resume(id)?;
        }
        Ok(true)
    }

    /// Returns once progress is saved.
    pub async fn pause(&self, id: Uuid, cancel: bool) {
        let done = begin_pause(&mut self.shared.lock(), id, cancel);
        self.shared.notify();
        if let Some(done) = done {
            done.cancelled().await;
        }
    }

    /// Waits for the task's current run to finish, if it has one.
    pub async fn wait_idle(&self, id: Uuid) {
        let done = self.shared.lock().workers.get(&id).map(|w| w.done.clone());
        if let Some(done) = done {
            done.cancelled().await;
        }
    }

    /// Explicit user action that discards only this task's unfinished data.
    pub fn restart(&self, id: Uuid, single_connection: Option<bool>) -> Result<(), String> {
        self.restart_from(id, single_connection, None)
    }

    /// `restart`, or the same from a new video for a failed collection track (`RestartCore`).
    fn restart_from(&self, id: Uuid, single_connection: Option<bool>, spotify_source: Option<String>) -> Result<(), String> {
        {
            let mut inner = self.shared.lock();
            if inner.closing {
                return Err(CLOSING.into());
            }
            if inner.removing.contains(&id) {
                return Err("This task is being removed.".into());
            }
            if inner.workers.contains_key(&id) {
                return Err("Pause the download before restarting it.".into());
            }
            if inner.checking.contains(&id) {
                return Err(WAIT_FOR_LINK.into());
            }
            let task = inner.tasks.get(&id).ok_or(GONE)?;
            if task.state == State::Completed {
                return Err("This download is already complete.".into());
            }
            if spotify_source.is_some() && (task.spotify_collection.is_none() || task.spotify_track.is_none() || !matches!(task.state, State::Failed | State::Cancelled)) {
                return Err("Only a failed Spotify collection track can use a replacement link.".into());
            }
            if inner.signed_out(task) {
                return Err(SIGN_IN_FIRST.into());
            }
            delete_partials(task).map_err(|e| e.to_string())?;
            inner.change(id, |t| {
                (t.estimated_total, t.size_estimate_source, t.media_duration_seconds) = (None, None, None);
                if let Some(value) = t.extra.get_mut("RangeRequestsRejected") {
                    *value = Value::Bool(false);
                }
                (t.committed, t.received, t.total) = (0, 0, None);
                (t.blocks, t.segments, t.connections) = (Vec::new(), Vec::new(), 0);
                (t.etag, t.effective_url, t.sha256, t.server_sha256) = (None, None, None, None);
                t.single_file = false;
                t.single_connection = single_connection.unwrap_or(t.single_connection);
                (t.publication_pending, t.restart_required, t.has_timing) = (false, false, true);
                (t.active_seconds, t.started_at, t.finished_at) = (0.0, None, None);
                if let Some(url) = spotify_source {
                    t.url = url;
                    t.approved_spotify_version = true;
                }
                t.state = State::Queued;
                t.message = "Ready to restart.".into();
            })?;
        }
        self.resume(id)
    }

    pub async fn remove(&self, id: Uuid, delete_partial: bool) -> Result<(), String> {
        {
            let mut inner = self.shared.lock();
            if inner.closing {
                return Err(CLOSING.into());
            }
            if inner.checking.contains(&id) {
                return Err(WAIT_FOR_LINK.into());
            }
            if !inner.tasks.contains_key(&id) || !inner.removing.insert(id) {
                return Ok(());
            }
        }
        self.pause(id, false).await;
        let mut inner = self.shared.lock();
        let result = (|| {
            let task = inner.tasks.get(&id).ok_or(GONE)?;
            // Only the task's own unfinished files; never its destination.
            if delete_partial {
                delete_partials(task).map_err(|e| e.to_string())?;
            }
            inner.store.as_ref().ok_or(CLOSING)?.remove(id).map_err(|e| e.to_string())?;
            inner.tasks.remove(&id);
            inner.contexts.remove(&id);
            let _ = self.shared.limiter.set_task(id, 0);
            Ok(())
        })();
        inner.removing.remove(&id);
        drop(inner);
        self.shared.notify();
        result
    }

    pub fn set_priority(&self, id: Uuid, priority: i32) -> Result<(), String> {
        if !(-1..=1).contains(&priority) {
            return Err("Choose a priority between -1 and 1.".into());
        }
        let result = self.shared.lock().change(id, |t| t.priority = priority);
        self.shared.notify();
        result
    }

    /// Bytes per second for one task, kept with it; 0 is unlimited. Applies to a running download.
    pub fn set_speed_limit(&self, id: Uuid, bytes_per_second: u64) -> Result<(), String> {
        let mut inner = self.shared.lock();
        let task = inner.tasks.get(&id).ok_or(GONE)?;
        if task.media_format.is_some() {
            return Err("Speed caps currently apply to ordinary file downloads. Media tools manage their own bandwidth.".into());
        }
        let previous = task.speed_limit_bytes_per_second;
        self.shared.limiter.set_task(id, bytes_per_second).map_err(|e| e.message)?;
        let saved = inner.change(id, |t| t.speed_limit_bytes_per_second = bytes_per_second);
        if saved.is_err() {
            let _ = self.shared.limiter.set_task(id, previous);
        }
        drop(inner);
        self.shared.notify();
        saved
    }

    /// Pauses every running or waiting download, returning once their progress is saved.
    pub async fn pause_all(&self) -> Result<(), String> {
        let (running, _resume) = {
            let mut inner = self.shared.lock();
            if inner.closing {
                return Err(CLOSING.into());
            }
            if inner.suspended {
                return Ok(());
            }
            inner.suspended = true;
            let ids: Vec<Uuid> = inner.workers.keys().copied().collect();
            let running: Vec<CancellationToken> = ids.into_iter().filter_map(|id| begin_pause(&mut inner, id, false)).collect();
            (running, Unsuspend(self.shared.clone()))
        };
        self.shared.notify();
        for done in running {
            done.cancelled().await;
        }
        Ok(())
    }

    /// Resumes every paused download this app can run.
    pub fn resume_all(&self) -> Result<(), String> {
        if self.shared.lock().suspended {
            return Ok(());
        }
        for task in self.tasks() {
            let (signed_out, checking) = {
                let inner = self.shared.lock();
                (inner.signed_out(&task), inner.checking.contains(&task.id))
            };
            if !checking && !task.restart_required && !signed_out && matches!(task.state, State::Paused | State::Queued) {
                self.resume(task.id)?;
            }
        }
        Ok(())
    }

    /// Applies new settings. Ones that change how connections are made wait for active downloads.
    pub fn configure(&self, options: TransferOptions) -> Result<(), String> {
        options.validate()?;
        let mut inner = self.shared.lock();
        if inner.closing {
            return Err(CLOSING.into());
        }
        if options == *inner.effective() {
            return Ok(());
        }
        self.shared.limiter.set_global(options.global_bytes_per_second).map_err(|e| e.message)?;
        let same_transport = TransferOptions {
            maximum_concurrent_downloads: inner.options.maximum_concurrent_downloads,
            maximum_retries: inner.options.maximum_retries,
            global_bytes_per_second: inner.options.global_bytes_per_second,
            schedule: inner.options.schedule,
            ..options.clone()
        } == inner.options;
        if same_transport {
            inner.options = options;
            inner.pending_options = None;
        } else {
            inner.pending_options = Some(options);
        }
        inner.pump();
        drop(inner);
        self.shared.notify();
        Ok(())
    }

    /// Whether downloads added from now on use a single connection.
    pub fn prefer_single_connection(&self, on: bool) {
        self.shared.lock().single_by_default = on;
    }

    pub fn options(&self) -> TransferOptions {
        self.shared.lock().effective().clone()
    }

    pub fn settings_pending(&self) -> bool {
        self.shared.lock().pending_options.is_some()
    }

    pub fn schedule_status(&self) -> &'static str {
        let inner = self.shared.lock();
        match inner.schedule_error {
            Some(error) => error,
            None if !inner.schedule().enabled => "Schedule off",
            None if inner.window_open() => "Scheduled window open",
            None => "Waiting for scheduled start",
        }
    }

    /// Resumes when the window opens and pauses when it closes. Runs by itself every second.
    pub async fn refresh_schedule(&self) {
        let open = {
            let mut inner = self.shared.lock();
            if inner.closing || inner.suspended {
                return;
            }
            let schedule = inner.schedule();
            if !schedule.enabled {
                (inner.observed, inner.schedule_error) = (None, None);
                inner.pump();
                return;
            }
            let open = inner.window_open();
            if inner.observed == Some((schedule, open)) {
                return;
            }
            (inner.observed, inner.schedule_error) = (Some((schedule, open)), None);
            open
        };
        let outcome = match open {
            true => self.resume_all().map(|()| self.shared.lock().pump()),
            false => self.pause_all().await,
        };
        if outcome.is_err() {
            let mut inner = self.shared.lock();
            (inner.observed, inner.schedule_error) = (None, Some("The schedule could not update downloads. Check storage and task errors."));
        }
        self.shared.notify();
    }

    fn follow_schedule(&self) {
        // Weak, so the loop never keeps a dropped coordinator and its database open.
        let (shared, stopping) = (Arc::downgrade(&self.shared), self.shared.stopping.clone());
        self.shared.runtime.spawn(async move {
            loop {
                tokio::select! {
                    _ = stopping.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
                let Some(shared) = shared.upgrade() else { return };
                Coordinator { shared }.refresh_schedule().await;
            }
        });
    }

    /// Moves a waiting or paused download one place within its priority.
    pub fn move_in_queue(&self, id: Uuid, direction: i32) -> Result<(), String> {
        if direction != -1 && direction != 1 {
            return Err("Choose a direction of -1 or 1.".into());
        }
        let mut inner = self.shared.lock();
        if inner.closing {
            return Err(CLOSING.into());
        }
        let priority = inner.tasks.get(&id).ok_or(GONE)?.priority;
        let mut queue: Vec<Task> = inner.tasks.values().filter(|t| t.priority == priority && matches!(t.state, State::Queued | State::Paused)).cloned().collect();
        queue.sort_by_key(|t| (t.queue_order, t.id));
        let Some(index) = queue.iter().position(|t| t.id == id) else { return Ok(()) };
        let Some(target) = index.checked_add_signed(direction as isize).filter(|t| *t < queue.len()) else { return Ok(()) };
        let positions: Vec<u64> = queue.iter().map(|t| t.queue_order).collect();
        queue.swap(index, target);
        for (task, position) in queue.iter_mut().zip(positions) {
            task.queue_order = position;
        }
        inner.store.as_ref().ok_or(CLOSING)?.save_many(&queue).map_err(|e| e.to_string())?;
        for task in queue {
            inner.tasks.insert(task.id, task);
        }
        drop(inner);
        self.shared.notify();
        Ok(())
    }

    /// Forgets finished records, all of them or none. Downloaded files stay.
    pub fn clear_history(&self, selection: &[Uuid]) -> Result<usize, String> {
        let ids: Vec<Uuid> = selection.iter().copied().collect::<HashSet<_>>().into_iter().collect();
        let mut inner = self.shared.lock();
        if inner.closing {
            return Err(CLOSING.into());
        }
        let finished = |id: &Uuid| {
            inner.tasks.get(id).is_some_and(|t| matches!(t.state, State::Completed | State::Cancelled | State::Failed))
                && !inner.workers.contains_key(id)
                && !inner.removing.contains(id)
        };
        if !ids.iter().all(finished) {
            return Err(BUSY.into());
        }
        inner.store.as_ref().ok_or(CLOSING)?.remove_many(&ids).map_err(|e| e.to_string())?;
        for id in &ids {
            inner.tasks.remove(id);
            let _ = self.shared.limiter.set_task(*id, 0);
        }
        drop(inner);
        self.shared.notify();
        Ok(ids.len())
    }

    /// The checksum the person expects; blank clears it.
    pub fn set_expected_sha256(&self, id: Uuid, sha256: Option<&str>) -> Result<(), String> {
        let expected = sha256.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
        if expected.as_ref().is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err("Enter a 64-character SHA-256 hex checksum.".into());
        }
        let mut inner = self.shared.lock();
        if inner.tasks.contains_key(&id) {
            inner.change(id, |t| t.expected_sha256 = expected)?;
        }
        drop(inner);
        self.shared.notify();
        Ok(())
    }

    /// Pauses active work, saves it, and releases the database.
    pub async fn close(&self) {
        let running: Vec<CancellationToken> = {
            let mut inner = self.shared.lock();
            inner.closing = true;
            self.shared.stopping.cancel();
            inner
                .workers
                .values()
                .map(|w| {
                    w.cancel.cancel();
                    w.done.clone()
                })
                .collect()
        };
        for done in running {
            done.cancelled().await;
        }
        self.shared.lock().store = None;
    }
}
