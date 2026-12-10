//! `TransferMediaAsync` for downloads FFmpeg can fetch by itself. It leaves the finished part file
//! hashed, for the same publication as any other download.

use super::{blocking, cancelled, Shared, GONE, NEEDS_CURRENT_APP};
use crate::media::{
    apply_tags, convert_args, display_tier, estimate_audio_bytes, is_caption_format, is_known_video_page, is_page_candidate, manifest_duration, probe_stream, run, Conversion, Lookup, MediaChoice, MediaInfo, Tool,
};
use crate::{State, Task};
use reqwest::Url;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use syphon_engine::{Block, DownloadError, Failure};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// A media job at most this long.
const LIMIT: Duration = Duration::from_secs(12 * 60 * 60);
const SELECTED_GONE: &str = "The selected stream is no longer available. Open the media menu and choose again.";
const BLOCK: usize = 1024 * 1024;

fn failed(message: impl Into<String>) -> DownloadError {
    DownloadError::new(Failure::MediaTool, message)
}

/// Whether only yt-dlp can fetch this: `PageVideoTools.RequiresExtractor`.
fn requires_extractor(task: &Task, format: &str, url: &Url) -> bool {
    !is_caption_format(format) && (is_known_video_page(url) || task.youtube_format.is_some() || task.video_stream.is_none() && task.audio_stream.is_none() && is_page_candidate(url))
}

/// `PreparedChoice`: the quality of an inspection that the task asked for.
fn chosen<'a>(task: &Task, format: &str, info: &'a MediaInfo) -> Option<&'a MediaChoice> {
    let mut qualities = info.qualities.iter();
    if format != "mp4" {
        qualities.find(|q| q.audio_stream == task.audio_stream)
    } else if let Some(id) = &task.youtube_format {
        qualities.find(|q| q.youtube_format.as_ref() == Some(id))
    } else if let Some(height) = task.quality_height {
        qualities.find(|q| display_tier(q.height) == height)
    } else if let Some(stream) = task.video_stream {
        qualities.find(|q| q.video_stream == stream && q.audio_stream == task.audio_stream)
    } else {
        qualities.next()
    }
}

#[derive(Default)]
struct Progress {
    bytes: u64,
    started: Option<Instant>,
    changed: Option<Instant>,
}

impl Progress {
    /// Reads one of FFmpeg's `-progress` lines.
    fn line(&mut self, line: &str) {
        let Some(bytes) = line.strip_prefix("total_size=").and_then(|v| v.parse::<u64>().ok()) else { return };
        if bytes > self.bytes {
            self.bytes = bytes;
            self.started.get_or_insert_with(Instant::now);
            self.changed = Some(Instant::now());
        }
    }

    fn rate(&self) -> f64 {
        match (self.started, self.changed) {
            (Some(started), Some(changed)) if changed.elapsed() < Duration::from_secs(2) => self.bytes as f64 / started.elapsed().as_secs_f64().max(0.25),
            _ => 0.0,
        }
    }
}

/// One media run for one task.
struct Job<'a> {
    shared: &'a Arc<Shared>,
    id: Uuid,
}

impl Job<'_> {
    /// Saves a change and shows it.
    fn save(&self, edit: impl FnOnce(&mut Task)) -> Result<(), DownloadError> {
        self.shared.lock().change(self.id, edit).map_err(|reason| DownloadError::new(Failure::FileSystem, reason))?;
        self.shared.notify();
        Ok(())
    }

    /// Shows a change without writing it down.
    fn show(&self, edit: impl FnOnce(&mut Task)) {
        if let Some(task) = self.shared.lock().tasks.get_mut(&self.id) {
            edit(task);
        }
        self.shared.notify();
    }

    fn duration(&self, seconds: Option<f64>) {
        if let Some(seconds) = seconds.filter(|s| s.is_finite() && *s > 0.0) {
            self.show(|t| t.media_duration_seconds = Some(seconds));
        }
    }

    fn estimate(&self, bytes: Option<i64>, source: &str) {
        if let Some(bytes) = bytes.and_then(|b| u64::try_from(b).ok()).filter(|b| *b > 0) {
            self.show(|t| {
                if t.total.is_none() && bytes > t.received {
                    (t.estimated_total, t.size_estimate_source) = (Some(bytes), Some(source.into()));
                }
            });
        }
    }
}

fn report(job: &Job, progress: &Mutex<Progress>) {
    let (bytes, rate) = {
        let progress = progress.lock().unwrap_or_else(|e| e.into_inner());
        (progress.bytes, progress.rate())
    };
    if bytes > 0 {
        job.show(|t| {
            (t.received, t.bytes_per_second) = (bytes, rate);
            if t.state == State::Downloading {
                t.message = "Downloading media…".into();
            }
        });
    }
}

/// The length and SHA-256 of the part file, in checkpoint blocks, once it is safely on disk.
fn seal(path: &Path, cancel: &CancellationToken) -> Result<(u64, Vec<Block>, String), DownloadError> {
    let empty = || failed("Media processing produced an empty file.");
    let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { empty() } else { e.into() })?;
    file.sync_all()?;
    let (mut whole, mut blocks, mut length) = (Sha256::new(), Vec::new(), 0u64);
    let mut buffer = vec![0u8; BLOCK];
    loop {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let mut count = 0;
        while count < BLOCK {
            match file.read(&mut buffer[count..])? {
                0 => break,
                read => count += read,
            }
        }
        if count == 0 {
            break;
        }
        whole.update(&buffer[..count]);
        blocks.push(Block { offset: length, length: count as u32, sha256: hex::encode(Sha256::digest(&buffer[..count])) });
        length += count as u64;
    }
    if length == 0 {
        return Err(empty());
    }
    Ok((length, blocks, hex::encode(whole.finalize())))
}

/// FFmpeg from the link to the part file.
async fn convert(job: &Job<'_>, lookup: &Lookup, task: &Task, mut selected: Conversion, url: &Url, tags: &mut Option<BTreeMap<String, String>>, cancel: &CancellationToken) -> Result<(), DownloadError> {
    // Refuses protected and live streams before anything is fetched.
    manifest_duration(url).await.map_err(|e| e.into_download_error())?;
    if selected.format == "mp4" && selected.video_stream.is_none() {
        let info = probe_stream(lookup, url, false, cancel).await.map_err(|e| e.into_download_error())?;
        *tags = info.tags.clone();
        job.duration(info.duration);
        let best = match task.quality_height {
            Some(height) => info.qualities.iter().find(|q| display_tier(q.height) == height).ok_or_else(|| failed("The selected quality is no longer available. Refresh the video menu and choose again."))?,
            None => info.qualities.first().ok_or_else(|| failed("This source has no downloadable video stream."))?,
        };
        if selected.audio_stream.is_none() || selected.audio_stream == best.audio_stream {
            job.estimate(best.estimated_bytes, "Duration and selected stream bitrates; final container size may differ.");
        }
        selected.video_stream = Some(best.video_stream);
        selected.audio_stream = selected.audio_stream.or(best.audio_stream);
    }
    let args = convert_args(&selected, url, &task.part_path).map_err(failed)?;
    let program = lookup.find(Tool::Ffmpeg).map_err(failed)?;
    let progress = Arc::new(Mutex::new(Progress::default()));
    let reading = progress.clone();
    let lines = Box::new(move |line: &str| reading.lock().unwrap_or_else(|e| e.into_inner()).line(line));
    let running = run(&program, Tool::Ffmpeg, &args, Some(lines), cancel, LIMIT);
    tokio::pin!(running);
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let outcome = loop {
        tokio::select! {
            outcome = &mut running => break outcome,
            _ = tick.tick() => report(job, &progress),
        }
    };
    job.show(|t| t.bytes_per_second = 0.0);
    outcome.map(drop).map_err(|e| e.into_download_error())
}

pub(super) async fn transfer(shared: &Arc<Shared>, id: Uuid, cancel: &CancellationToken) -> Result<(), DownloadError> {
    let storage = |reason: &str| DownloadError::new(Failure::FileSystem, reason);
    let job = Job { shared, id };
    let (task, lookup, signed_in, tagging, mut prepared) = {
        let inner = shared.lock();
        let task = inner.tasks.get(&id).ok_or_else(|| storage(GONE))?.clone();
        let url = Url::parse(&task.url).map_err(|_| failed("This media source could not be inspected."))?;
        let prepared = task.media_inspection_id.and_then(|key| inner.inspections.get(key, &url, Instant::now()));
        (task, inner.tools.clone(), inner.contexts.contains_key(&id), inner.options.media_metadata_enabled, prepared)
    };
    let url = Url::parse(&task.url).map_err(|_| failed("This media source could not be inspected."))?;
    let format = task.media_format.clone().unwrap_or_default();
    let audio_only = format != "mp4" && !is_caption_format(&format);
    // Video pages and signed-in media need yt-dlp, which comes with the next step of the port.
    if signed_in || requires_extractor(&task, &format, &url) {
        return Err(failed(NEEDS_CURRENT_APP));
    }

    let mut choice = prepared.as_ref().and_then(|info| chosen(&task, &format, info)).cloned();
    let usable = audio_only && prepared.as_ref().is_some_and(|info| info.has_audio) || choice.is_some();
    if !usable || choice.as_ref().is_some_and(|c| c.resolve_at_download) {
        prepared = None;
    }
    // Only this task's own scratch file: media starts again until it has a final digest.
    match std::fs::remove_file(&task.part_path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    if let Some(folder) = task.part_path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    job.save(|t| {
        t.state = State::Downloading;
        (t.received, t.committed, t.total, t.connections, t.bytes_per_second) = (0, 0, None, 0, 0.0);
        (t.estimated_total, t.size_estimate_source, t.media_duration_seconds) = (None, None, None);
        t.blocks = Vec::new();
        t.message = if prepared.is_some() {
            "Starting media transfer…".into()
        } else if t.media_inspection_id.is_some() {
            "Refreshing source…".into()
        } else {
            "Checking source…".into()
        };
    })?;

    let selected_estimate = |info: &MediaInfo, choice: &Option<MediaChoice>| {
        if audio_only {
            estimate_audio_bytes(&format, info.duration, false)
        } else {
            choice.as_ref().and_then(|c| c.estimated_bytes)
        }
    };
    let mut tags = None;
    if let Some(info) = &prepared {
        job.duration(info.duration);
        job.estimate(selected_estimate(info, &choice), "Selected video and audio metadata; final container size may differ.");
        tags = info.tags.clone();
    } else if task.media_inspection_id.is_some() {
        let refreshed = probe_stream(&lookup, &url, true, cancel).await.map_err(|e| e.into_download_error())?;
        choice = chosen(&task, &format, &refreshed).cloned();
        if audio_only && !refreshed.has_audio || !audio_only && choice.is_none() {
            return Err(failed(SELECTED_GONE));
        }
        job.duration(refreshed.duration);
        job.estimate(selected_estimate(&refreshed, &choice), "Refreshed video and audio metadata; final container size may differ.");
        tags = refreshed.tags.clone();
        prepared = Some(refreshed);
    }
    let mut selected = Conversion { format: format.clone(), video_stream: task.video_stream, audio_stream: task.audio_stream };
    if let (Some(_), Some(choice)) = (&prepared, &choice) {
        (selected.video_stream, selected.audio_stream) = (Some(choice.video_stream), choice.audio_stream);
    }
    convert(&job, &lookup, &task, selected, &url, &mut tags, cancel).await?;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }

    job.show(|t| t.message = format!("Verifying finished {}…", format.to_uppercase()));
    if format == "mp3" && tagging {
        apply_tags(&lookup, &task.part_path, tags.as_ref(), cancel).await;
    }
    let (part, stop) = (task.part_path.clone(), cancel.clone());
    let (length, blocks, digest) = blocking(move || seal(&part, &stop)).await??;
    job.save(|t| {
        (t.committed, t.received, t.total, t.bytes_per_second) = (length, length, Some(length), 0.0);
        (t.estimated_total, t.size_estimate_source) = (None, None);
        t.blocks = blocks;
        t.sha256 = Some(digest);
        t.message = "Media processing complete. Verifying output…".into();
    })
}
