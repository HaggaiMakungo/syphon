//! Owns task transitions, queue admission, durable checkpoints and publication, as `DownloadCoordinator.cs`.
//! One lock guards the tasks and the database; it is never held across an `.await`.

use crate::policy::{classify, ensure_space, mark_of_the_web, needs_new_link, required_space, retry_delay};
use crate::recovery::{assemble, delete_partials, publish, recover};
use crate::{State, Store, StoreError, Task, TransferOptions};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use syphon_engine::{segment_path, transfer, validate_url, Checkpoint, DownloadError, Failure, Limiter, Options, Sink};
use tokio::runtime::Handle;
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const NEEDS_CURRENT_APP: &str = "This download needs the current Syphon app for now.";
const GONE: &str = "That download no longer exists.";
const CLOSING: &str = "Syphon is closing.";
const UNSAVED: &str = "Progress could not be saved. Check free space and folder access before resuming.";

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
    options: TransferOptions,
    closing: bool,
}

struct Shared {
    inner: Mutex<Inner>,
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

fn unsupported(task: &Task) -> bool {
    task.media_format.is_some() || task.requires_browser_context
}

/// Pages that `PageVideoTools` would hand to yt-dlp; fetching them as files would save a web page.
fn is_video_page(url: &str) -> bool {
    const SITES: [&str; 17] = [
        "youtube.com", "youtu.be", "facebook.com", "fb.watch", "ok.ru", "odnoklassniki.ru", "vimeo.com", "instagram.com", "tiktok.com", "twitter.com", "x.com",
        "dailymotion.com", "reddit.com", "twitch.tv", "pinterest.com", "bilibili.com", "rumble.com",
    ];
    const MORE: [&str; 5] = ["dai.ly", "redd.it", "pin.it", "b23.tv", "streamable.com"];
    const FILES: [&str; 8] = [".mp4", ".webm", ".jpg", ".jpeg", ".png", ".gif", ".webp", ".pdf"];
    let Ok(parsed) = validate_url(url) else { return false };
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();
    SITES.iter().chain(&MORE).any(|site| host == *site || host.ends_with(&format!(".{site}"))) && path.len() > 1 && !FILES.iter().any(|ext| path.ends_with(ext))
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
    task.sha256.is_some() || (task.total.is_some() && task.etag.is_some())
}

impl Inner {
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
        let (code, message) = classify(error);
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
        while !self.closing && self.active.len() < self.options.maximum_concurrent_downloads as usize {
            let next = self.pending.iter().enumerate().min_by_key(|(_, id)| self.tasks.get(id).map_or((0, u64::MAX), |t| (-t.priority, t.queue_order)));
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

fn diagnostic(error: &DownloadError) -> String {
    match error.failure {
        Failure::HttpStatus(code) => format!("HTTP {code}"),
        Failure::Network | Failure::Timeout | Failure::SecureConnection => format!("Network: {}", error.message),
        _ => error.message.clone(),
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
    fn commit(&self, checkpoint: &Checkpoint) -> std::io::Result<()> {
        self.check_space(checkpoint)?;
        let saved = self.shared.lock().change(self.id, |t| {
            t.etag = checkpoint.etag.clone();
            t.effective_url = checkpoint.effective_url.clone();
            t.total = checkpoint.total;
            t.committed = checkpoint.committed;
            t.received = t.received.max(checkpoint.committed);
            t.blocks = checkpoint.blocks.clone();
            t.segments = checkpoint.segments.clone();
            t.single_file = checkpoint.single_file;
            t.server_sha256 = checkpoint.server_sha256.clone();
            begin_downloading(t);
        });
        self.shared.notify();
        saved.map_err(std::io::Error::other)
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
            t.message = "Waiting for a download slot\u{2026}".into();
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
    let recovered = blocking(move || recover_marked(before, marking)).await?;
    {
        let mut inner = shared.lock();
        if recovered.state == State::Completed {
            return inner.set(recovered).map_err(storage);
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
    if !task.resolve_filename_from_response && task.destination.exists() {
        return Err(DownloadError::new(Failure::DestinationExists, "The destination already exists. Choose a different filename."));
    }

    if task.sha256.is_none() {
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
        let options = engine_options(&shared.lock().options, &task, shared.limiter.clone());
        let sink = Arc::new(TaskSink { shared: shared.clone(), id, started: Instant::now(), base: task.committed, space: Mutex::new(None) });
        let outcome = transfer(&task.url, &task.part_path, from, &options, sink.clone(), cancel.clone()).await;
        if let Some(Err(full)) = sink.space.lock().unwrap_or_else(|e| e.into_inner()).take() {
            return Err(full);
        }
        let done = outcome?;
        let digest = if done.segments.is_empty() {
            let part = task.part_path.clone();
            blocking(move || hash_file(&part)).await??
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
    let (ready, journal) = (snapshot(shared)?, shared.clone());
    blocking(move || {
        publish(&ready, || {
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
        mark_of_the_web(&task.destination, &task.url, None);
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
    // The record points at a verified final file; leftover segments are cleanup only.
    for segment in &snapshot(shared)?.segments {
        let _ = std::fs::remove_file(segment_path(&task.part_path, segment.index));
    }
    Ok(())
}

fn hash_file(path: &Path) -> Result<String, DownloadError> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let count = std::io::Read::read(&mut file, &mut buffer)?;
        if count == 0 {
            return Ok(hex::encode(hasher.finalize()));
        }
        hasher.update(&buffer[..count]);
    }
}

/// `recover`, re-marking a file whose publication a crash interrupted.
fn recover_marked(task: Task, marking: bool) -> Task {
    let pending = task.publication_pending;
    let recovered = recover(task);
    if marking && pending && recovered.state == State::Completed {
        mark_of_the_web(&recovered.destination, &recovered.url, None);
    }
    recovered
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
fn load(directory: &Path, options: TransferOptions) -> Result<Inner, StoreError> {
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
        options,
        closing: false,
    };
    let mut position = 0;
    for record in saved {
        let mut task = recover_marked(record, inner.options.mark_of_the_web_enabled);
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
        options.validate().map_err(StoreError::Io)?;
        let directory = directory.to_path_buf();
        let inner = tokio::task::spawn_blocking(move || load(&directory, options)).await.map_err(|e| StoreError::Io(e.to_string()))??;
        let limiter = Arc::new(Limiter::new());
        limiter.set_global(inner.options.global_bytes_per_second).map_err(|e| StoreError::Io(e.message))?;
        for task in inner.tasks.values() {
            // A stored rate outside the allowed range is ignored rather than failing the whole history.
            let _ = limiter.set_task(task.id, task.speed_limit_bytes_per_second);
        }
        Ok(Self { shared: Arc::new(Shared { inner: Mutex::new(inner), changed: watch::channel(0).0, limiter, runtime: Handle::current() }) })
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
        let parsed = validate_url(url).map_err(|e| e.message)?;
        if is_video_page(url) {
            return Err(NEEDS_CURRENT_APP.into());
        }
        let destination = std::path::absolute(destination).map_err(|_| "Choose a destination filename.")?;
        let (Some(folder), Some(name)) = (destination.parent(), destination.file_name().and_then(|n| n.to_str())) else {
            return Err("Choose a destination filename.".into());
        };
        let id = Uuid::new_v4();
        let part_path = folder.join(format!(".{name}.{}.syphon-part", id.simple()));
        let mut inner = self.shared.lock();
        if inner.closing {
            return Err(CLOSING.into());
        }
        let wanted = destination.to_string_lossy().to_lowercase();
        if inner.tasks.values().any(|t| t.state != State::Completed && t.destination.to_string_lossy().to_lowercase() == wanted) {
            return Err("A task already uses this destination. Select it to resume or choose a different filename.".into());
        }
        let mut task: Task = serde_json::from_value(serde_json::json!({ "Id": id, "Url": parsed.as_str(), "Destination": destination, "PartPath": part_path }))
            .map_err(|e| e.to_string())?;
        if add_paused {
            task.state = State::Paused;
            task.message = "Added to queue. Select Resume to start.".into();
        }
        inner.set(task)?;
        let added = inner.tasks[&id].clone();
        drop(inner);
        self.shared.notify();
        Ok(added)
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
        if unsupported(task) {
            return Err(NEEDS_CURRENT_APP.into());
        }
        if task.restart_required {
            return Err(task.message.clone());
        }
        inner.change(id, |t| {
            t.state = State::Queued;
            t.message = "Waiting for a download slot…".into();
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
            if unsupported(task) {
                return Err(NEEDS_CURRENT_APP.into());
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
        let done = {
            let mut inner = self.shared.lock();
            if let Some(worker) = inner.workers.get_mut(&id) {
                worker.cancelled = cancel;
                let (token, done) = (worker.cancel.clone(), worker.done.clone());
                let _ = inner.change(id, |t| {
                    t.state = State::Pausing;
                    t.retry_at = None;
                    t.message = "Saving progress…".into();
                });
                token.cancel();
                Some(done)
            } else {
                if inner.tasks.get(&id).is_some_and(|t| t.state != State::Completed) {
                    let _ = inner.change(id, |t| {
                        t.state = if cancel { State::Cancelled } else { State::Paused };
                        t.retry_at = None;
                        t.message = if cancel { "Cancelled. Partial data retained.".into() } else { "Paused.".into() };
                    });
                }
                None
            }
        };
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
            let task = inner.tasks.get(&id).ok_or(GONE)?;
            if task.state == State::Completed {
                return Err("This download is already complete.".into());
            }
            // Refused before anything is deleted: this port could not download it again.
            if unsupported(task) {
                return Err(NEEDS_CURRENT_APP.into());
            }
            delete_partials(task).map_err(|e| e.to_string())?;
            inner.change(id, |t| {
                for key in ["EstimatedTotal", "SizeEstimateSource", "MediaDurationSeconds"] {
                    if let Some(value) = t.extra.get_mut(key) {
                        *value = Value::Null;
                    }
                }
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
        let previous = inner.tasks.get(&id).ok_or(GONE)?.speed_limit_bytes_per_second;
        self.shared.limiter.set_task(id, bytes_per_second).map_err(|e| e.message)?;
        let saved = inner.change(id, |t| t.speed_limit_bytes_per_second = bytes_per_second);
        if saved.is_err() {
            let _ = self.shared.limiter.set_task(id, previous);
        }
        drop(inner);
        self.shared.notify();
        saved
    }

    /// Pauses active work, saves it, and releases the database.
    pub async fn close(&self) {
        let running: Vec<CancellationToken> = {
            let mut inner = self.shared.lock();
            inner.closing = true;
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
