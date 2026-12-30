//! `TransferMediaAsync`: FFmpeg for media it can fetch by itself, yt-dlp for video pages and
//! signed-in media. Either leaves the finished part file hashed, for the same publication as any
//! other download.

use super::gif::{gif_from_file, is_picture, save_picture, NOT_CONVERTIBLE, TOO_LONG};
use super::{blocking, cancelled, Shared, GONE};
use crate::media::{
    apply_tags, canonical_url, cleanup_partials, convert_args, display_tier, download_args, download_output, estimate_audio_bytes, cannot_decode, estimate_from_playback, inspect_signed, is_caption_format, is_known_video_page, GIF_LIMIT, is_page_candidate, manifest_duration,
    placeholder_stem, probe_stream, run, Conversion, CookieFile, Lookup, MediaChoice, MediaError, MediaInfo, PageDownload, Tool,
};
use crate::music::{embed, DURATION_TOLERANCE_SECONDS};
use crate::names::{clip_filename, free_destination, safe_filename};
use crate::policy::ensure_space;
use crate::{State, Task};
use reqwest::Url;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use syphon_engine::{Block, DownloadError, Failure, RequestContext};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// A media job at most this long.
const LIMIT: Duration = Duration::from_secs(12 * 60 * 60);
const PLAYLIST_1080: &str = "syphon-max-1080";
const SELECTED_GONE: &str = "The selected stream is no longer available. Open the media menu and choose again.";
const UNDECODABLE: &str = "This video's format cannot be cut. Choose another quality, or download the whole video.";
const BLOCK: usize = 1024 * 1024;
const FROM_PLAYBACK: &str = "Full video duration × observed output bytes per second of video playback. Variable bitrate and final container overhead may differ.";

pub(super) fn failed(message: impl Into<String>) -> DownloadError {
    DownloadError::new(Failure::MediaTool, message)
}

/// Whether only yt-dlp can fetch this: `PageVideoTools.RequiresExtractor`. Its partial files can
/// be carried on with.
pub(super) fn requires_extractor(task: &Task) -> bool {
    let Some(format) = task.media_format.as_deref() else { return false };
    let Ok(url) = Url::parse(&task.url) else { return false };
    !is_caption_format(format) && !is_picture(task) && (is_known_video_page(&url) || task.youtube_format.is_some() || task.video_stream.is_none() && task.audio_stream.is_none() && is_page_candidate(&url))
}

/// `PreparedChoice`: the quality of an inspection that the task asked for.
fn chosen<'a>(task: &Task, format: &str, info: &'a MediaInfo) -> Option<&'a MediaChoice> {
    let mut qualities = info.qualities.iter();
    if format == "gif" {
        qualities.find(|q| !cannot_decode(&q.codec))
    } else if format != "mp4" {
        qualities.find(|q| q.audio_stream == task.audio_stream)
    } else if let Some(id) = &task.youtube_format {
        qualities.find(|q| q.youtube_format.as_ref() == Some(id))
    } else if let Some(height) = task.quality_height {
        qualities.find(|q| display_tier(q.height) == height)
    } else if let Some(stream) = task.video_stream {
        qualities.find(|q| q.video_stream == stream && q.audio_stream == task.audio_stream)
    } else {
        qualities.find(|q| task.clip.is_none() || !cannot_decode(&q.codec))
    }
}

/// Whether the clip lies within a video this long. A second over is only rounding.
fn check_clip(task: &Task, duration: Option<f64>) -> Result<(), DownloadError> {
    match (task.clip, duration.filter(|d| d.is_finite() && *d > 0.0)) {
        (Some(clip), Some(duration)) if clip.end > duration + 1.0 || clip.start >= duration => Err(failed("The clip ends after the video does. Choose the clip again.")),
        _ => Ok(()),
    }
}

/// What FFmpeg or yt-dlp has said so far.
#[derive(Default)]
struct Progress {
    bytes: u64,
    /// The count last read, which starts again when yt-dlp moves from video to audio.
    previous: u64,
    stage: Option<&'static str>,
    started: Option<Instant>,
    changed: Option<Instant>,
    /// FFmpeg's report in progress: the size and the video time written so far.
    block: (Option<u64>, f64),
    /// The last whole report, and the video time of the last estimate made from one.
    sample: Option<(u64, f64)>,
    estimated_at: f64,
}

impl Progress {
    /// Reads one of FFmpeg's `-progress` lines, or one of the yt-dlp templates.
    fn line(&mut self, line: &str) {
        if let Some(micros) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<i64>().ok()) {
            self.block.1 = micros.max(0) as f64 / 1_000_000.0;
        } else if line.starts_with("progress=") {
            if let (Some(bytes), seconds) = std::mem::take(&mut self.block) {
                self.sample = Some((bytes, seconds));
            }
        }
        if line == "phase=finishing" {
            self.stage = Some("Finishing output");
        } else if let Some((video, audio)) = line.strip_prefix("track=").and_then(|v| v.split_once('|')) {
            self.stage = Some(if video == "none" {
                "Downloading audio"
            } else if audio == "none" {
                "Downloading video"
            } else {
                "Downloading media"
            });
        }
        let Some(bytes) = line.strip_prefix("total_size=").and_then(|v| v.parse::<u64>().ok()) else { return };
        self.block.0 = Some(bytes);
        let added = bytes.checked_sub(self.previous).unwrap_or(bytes);
        self.previous = bytes;
        if added > 0 {
            self.bytes = self.bytes.saturating_add(added);
            self.started.get_or_insert_with(Instant::now);
            self.changed = Some(Instant::now());
        }
    }

    fn rate(&self) -> f64 {
        if self.stage == Some("Finishing output") {
            return 0.0;
        }
        match (self.started, self.changed) {
            (Some(started), Some(changed)) if changed.elapsed() < Duration::from_secs(2) => self.bytes as f64 / started.elapsed().as_secs_f64().max(0.25),
            _ => 0.0,
        }
    }
}

/// One media run for one task.
pub(super) struct Job<'a> {
    pub(super) shared: &'a Arc<Shared>,
    pub(super) id: Uuid,
}

impl Job<'_> {
    /// Saves a change and shows it.
    fn save(&self, edit: impl FnOnce(&mut Task)) -> Result<(), DownloadError> {
        self.shared.lock().change(self.id, edit).map_err(|reason| DownloadError::new(Failure::FileSystem, reason))?;
        self.shared.notify();
        Ok(())
    }

    /// Shows a change without writing it down.
    pub(super) fn show(&self, edit: impl FnOnce(&mut Task)) {
        if let Some(task) = self.shared.lock().tasks.get_mut(&self.id) {
            edit(task);
        }
        self.shared.notify();
    }

    pub(super) fn duration(&self, seconds: Option<f64>) {
        if let Some(seconds) = seconds.filter(|s| s.is_finite() && *s > 0.0) {
            // For a clip, what is being saved is only as long as the clip.
            self.show(|t| t.media_duration_seconds = Some(t.clip.map_or(seconds, |clip| clip.length())));
        }
    }

    fn estimate(&self, bytes: Option<i64>, source: &str) {
        if let Some(bytes) = bytes.and_then(|b| u64::try_from(b).ok()).filter(|b| *b > 0) {
            self.show(|t| {
                // A clip is encoded again, so what the source said about its size does not apply.
                if t.total.is_none() && bytes > t.received && (t.clip.is_none() || source == FROM_PLAYBACK) {
                    (t.estimated_total, t.size_estimate_source) = (Some(bytes), Some(source.into()));
                }
            });
        }
    }
}

fn report(job: &Job, progress: &Mutex<Progress>) {
    // Worked out again every five seconds of video.
    let due = {
        let progress = progress.lock().unwrap_or_else(|e| e.into_inner());
        progress.sample.filter(|(_, seconds)| *seconds >= progress.estimated_at + 5.0)
    };
    if let Some((written, seconds)) = due {
        let duration = job.shared.lock().tasks.get(&job.id).and_then(|t| t.media_duration_seconds);
        if let Some(estimate) = estimate_from_playback(duration, written, seconds) {
            job.estimate(i64::try_from(estimate).ok(), FROM_PLAYBACK);
            progress.lock().unwrap_or_else(|e| e.into_inner()).estimated_at = seconds;
        }
    }
    let (bytes, rate, stage) = {
        let progress = progress.lock().unwrap_or_else(|e| e.into_inner());
        (progress.bytes, progress.rate(), progress.stage.or((progress.bytes > 0).then_some("Downloading media")))
    };
    if let Some(stage) = stage {
        job.show(|t| {
            (t.received, t.bytes_per_second) = (bytes, rate);
            if t.state == State::Downloading {
                t.message = format!("{stage}…");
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

/// `EstimateSelectedMediaAsync`: what a stream chosen without an inspection will come to. Only
/// for show, so every failure is silent.
async fn estimate_selected(job: &Job<'_>, lookup: &Lookup, task: &Task, url: &Url, cancel: &CancellationToken) {
    let Ok(duration) = manifest_duration(url, cancel).await else { return };
    if duration.is_some_and(|d| d > 0.0) {
        return job.duration(duration);
    }
    let Ok(info) = probe_stream(lookup, url, true, cancel).await else { return };
    job.duration(info.duration);
    let choice = info.qualities.iter().find(|q| Some(q.video_stream) == task.video_stream);
    if let Some(choice) = choice.filter(|c| task.media_format.as_deref() == Some("mp4") && c.audio_stream == task.audio_stream) {
        job.estimate(choice.estimated_bytes, "Duration and selected stream bitrates; container overhead may differ.");
    }
}

/// FFmpeg from the link to the part file.
async fn convert(job: &Job<'_>, lookup: &Lookup, task: &Task, mut selected: Conversion, url: &Url, tags: &mut Option<BTreeMap<String, String>>, cancel: &CancellationToken) -> Result<(), DownloadError> {
    // Refuses protected and live streams before anything is fetched.
    check_clip(task, manifest_duration(url, cancel).await.map_err(|e| e.into_download_error())?)?;
    if selected.format == "mp4" && selected.video_stream.is_none() {
        let info = probe_stream(lookup, url, false, cancel).await.map_err(|e| e.into_download_error())?;
        *tags = info.tags.clone();
        check_clip(task, info.duration)?;
        job.duration(info.duration);
        let best = match task.quality_height {
            Some(height) => info.qualities.iter().find(|q| display_tier(q.height) == height).ok_or_else(|| failed("The selected quality is no longer available. Refresh the video menu and choose again."))?,
            None => info.qualities.iter().find(|q| task.clip.is_none() || !cannot_decode(&q.codec)).or(info.qualities.first()).ok_or_else(|| failed("This source has no downloadable video stream."))?,
        };
        if task.clip.is_some() && cannot_decode(&best.codec) {
            return Err(failed(UNDECODABLE));
        }
        if selected.audio_stream.is_none() || selected.audio_stream == best.audio_stream {
            job.estimate(best.estimated_bytes, "Duration and selected stream bitrates; final container size may differ.");
        }
        selected.video_stream = Some(best.video_stream);
        selected.audio_stream = selected.audio_stream.or(best.audio_stream);
    }
    if selected.format == "gif" {
        let info = probe_stream(lookup, url, false, cancel).await.map_err(|e| e.into_download_error())?;
        if !info.duration.is_some_and(|d| d <= GIF_LIMIT) {
            return Err(failed(TOO_LONG));
        }
        if info.qualities.first().is_some_and(|q| cannot_decode(&q.codec)) && selected.video_stream.is_none() {
            return Err(failed(NOT_CONVERTIBLE));
        }
        job.duration(info.duration);
    }
    let args = convert_args(&selected, url, &task.part_path).map_err(failed)?;
    let program = lookup.find(Tool::Ffmpeg).map_err(failed)?;
    watch(job, &program, Tool::Ffmpeg, &args, cancel).await.map_err(|e| e.into_download_error())
}

/// Runs FFmpeg or yt-dlp, showing its progress four times a second.
async fn watch(job: &Job<'_>, program: &Path, tool: Tool, args: &[String], cancel: &CancellationToken) -> Result<(), MediaError> {
    let progress = Arc::new(Mutex::new(Progress::default()));
    let reading = progress.clone();
    let lines = Box::new(move |line: &str| reading.lock().unwrap_or_else(|e| e.into_inner()).line(line));
    let running = run(program, tool, args, Some(lines), cancel, LIMIT);
    tokio::pin!(running);
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let outcome = loop {
        tokio::select! {
            outcome = &mut running => break outcome,
            _ = tick.tick() => report(job, &progress),
        }
    };
    job.show(|t| t.bytes_per_second = 0.0);
    outcome.map(drop)
}

impl Job<'_> {
    /// `ApplyVideoTitle`: a name that is still the placeholder becomes the video's title. A name
    /// the person chose stays.
    fn name_after(&self, title: Option<&str>, url: &Url) -> Result<(), DownloadError> {
        let Some(title) = title.filter(|t| !t.trim().is_empty()) else { return Ok(()) };
        let storage = |reason: String| DownloadError::new(Failure::FileSystem, reason);
        let mut inner = self.shared.lock();
        let task = inner.tasks.get(&self.id).ok_or_else(|| storage(GONE.into()))?;
        let format = task.media_format.as_deref().unwrap_or_default();
        let quality = task.youtube_format.as_deref().map(|q| format!("-{q}")).unwrap_or_default();
        let named = |stem: String| {
            let name = format!("{stem}.{format}");
            task.clip.map_or(name.clone(), |clip| clip_filename(&name, &clip))
        };
        let placeholder = named(placeholder_stem(url) + &quality);
        let placeholder = placeholder.strip_suffix(&format!(".{format}")).unwrap_or(&placeholder);
        let current = task.destination.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let numbered = current.strip_prefix(&format!("{placeholder} (")).and_then(|rest| rest.strip_suffix(')')).is_some_and(|n| n.parse::<u32>().is_ok_and(|n| n >= 2));
        let chosen = task.extra.get("PreserveFilename").is_some_and(|v| *v == true);
        if chosen || current != placeholder && !numbered {
            return Ok(());
        }
        let folder = task.destination.parent().ok_or_else(|| storage("Choose a destination filename.".into()))?;
        let destination = free_destination(folder, &match task.clip {
            Some(clip) => clip_filename(&safe_filename(&format!("{title}.{format}")), &clip),
            None => safe_filename(&format!("{title}.{format}")),
        }, &inner.destinations_besides(self.id)).map_err(storage)?;
        inner.change(self.id, |t| t.destination = destination).map_err(storage)?;
        drop(inner);
        self.shared.notify();
        Ok(())
    }
}

/// The yt-dlp branch: `YoutubeTools.DownloadAsync`.
#[allow(clippy::too_many_arguments)]
async fn extract(
    job: &Job<'_>,
    lookup: &Lookup,
    task: &Task,
    url: &Url,
    mut context: Option<&RequestContext>,
    prepared: Option<MediaInfo>,
    protect: bool,
    tags: &mut Option<BTreeMap<String, String>>,
    cancel: &CancellationToken,
) -> Result<(), DownloadError> {
    let format = task.media_format.as_deref().unwrap_or_default();
    let page = canonical_url(url).map_err(failed)?;
    let quality = task.youtube_format.as_deref();
    let (duration_range, sleep_interval) = if let Some(track) = task.spotify_track.as_ref() {
        let seconds = f64::from(track.duration_ms) / 1000.0;
        job.duration(Some(seconds));
        job.estimate(estimate_audio_bytes(format, Some(seconds), true), "Duration and target audio bitrate.");
        let range = (!task.approved_spotify_version).then(|| {
            let min = ((seconds - DURATION_TOLERANCE_SECONDS).max(0.0) * 1000.0).round() / 1000.0;
            let max = ((seconds + DURATION_TOLERANCE_SECONDS) * 1000.0).round() / 1000.0;
            (min, max)
        });
        let sleep = task.spotify_collection.is_some().then_some((2, 5));
        (range, sleep)
    } else {
        let info = match prepared {
            Some(info) if context.is_none() => info,
            _ => {
                let (info, signed) = inspect_signed(lookup, &page, context, cancel).await.map_err(|e| e.into_download_error())?;
                context = context.filter(|_| signed);
                info
            }
        };
        let offered = |id: &str| info.available_video_formats.iter().flatten().any(|f| f == id) || info.qualities.iter().any(|q| q.youtube_format.as_deref() == Some(id));
        if quality.is_some_and(|id| id != PLAYLIST_1080 && !offered(id)) {
            return Err(failed("That video quality is no longer available. Refresh the video menu and choose again."));
        }
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        check_clip(task, info.duration)?;
        if format == "gif" && info.duration.is_some_and(|d| d > GIF_LIMIT) {
            return Err(failed(TOO_LONG));
        }
        let picked = quality.and_then(|id| info.qualities.iter().find(|q| q.youtube_format.as_deref() == Some(id)));
        if task.clip.is_some() && picked.is_some_and(|q| cannot_decode(&q.codec)) {
            return Err(failed(UNDECODABLE));
        }
        let size = quality.and_then(|id| info.qualities.iter().find(|q| q.youtube_format.as_deref() == Some(id))).and_then(|q| q.estimated_bytes);
        if let Some(size) = size.and_then(|s| u64::try_from(s).ok()).filter(|_| protect) {
            let share = task.clip.zip(info.duration).map_or(1.0, |(clip, whole)| (clip.length() / whole).min(1.0));
            ensure_space(&task.part_path, (size.saturating_mul(3) as f64 * share) as u64)?;
        }
        *tags = info.tags.clone();
        job.name_after(info.title.as_deref(), &page)?;
        job.duration(info.duration);
        if format == "gif" {
            // What the video weighs says nothing about the GIF.
        } else if format != "mp4" {
            job.estimate(estimate_audio_bytes(format, info.duration, true), "Duration and target audio bitrate.");
        } else {
            job.estimate(size, "Selected video and audio metadata; final container size may differ.");
        }
        (None, None)
    };
    if cancel.is_cancelled() {
        return Err(cancelled());
    }

    let program = lookup.find(Tool::YtDlp).map_err(failed)?;
    let node = lookup.find(Tool::Node).map_err(failed)?;
    let ffmpeg = lookup.find(Tool::Ffmpeg).map_err(failed)?;
    let jar = context.map(CookieFile::new).transpose().map_err(|_| failed("The browser sign-in could not be prepared."))?;
    if task.clip.is_some() {
        // A section cannot be carried on with, so an interrupted clip starts again.
        cleanup_partials(&task.part_path)?;
    }
    let args = download_args(&PageDownload {
        url: &page,
        format,
        quality,
        part: &task.part_path,
        node: &node,
        ffmpeg: &ffmpeg,
        context,
        cookies: jar.as_ref().map(CookieFile::path),
        cover: task.spotify_track.is_none(),
        duration_range,
        sleep_interval,
        clip: task.clip,
    })
    .map_err(failed)?;
    // A failed or stopped run keeps its partial files, for yt-dlp to carry on with.
    watch(job, &program, Tool::YtDlp, &args, cancel).await.map_err(|e| e.into_download_error())?;
    drop(jar);
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let output = download_output(&task.part_path, format);
    if !output.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
        if task.spotify_track.is_some() && !task.approved_spotify_version {
            return Err(failed("The matched video's duration changed. Find the Spotify track match again."));
        }
        return Err(failed("Video processing did not produce the requested output."));
    }
    let made = match format {
        "gif" => gif_from_file(job, lookup, &output, &task.part_path, cancel).await,
        _ => std::fs::rename(&output, &task.part_path).map_err(Into::into),
    };
    if made.as_ref().is_err_and(|error| error.failure == Failure::Cancelled) {
        return made;
    }
    if made.is_err() {
        let _ = std::fs::remove_file(&task.part_path);
    }
    // Whatever else yt-dlp left is only clutter now.
    let _ = cleanup_partials(&task.part_path);
    made
}

pub(super) async fn transfer(shared: &Arc<Shared>, id: Uuid, cancel: &CancellationToken) -> Result<(), DownloadError> {
    let storage = |reason: &str| DownloadError::new(Failure::FileSystem, reason);
    let job = Job { shared, id };
    let (task, lookup, spotify, context, tagging, protect, mut prepared) = {
        let inner = shared.lock();
        let task = inner.tasks.get(&id).ok_or_else(|| storage(GONE))?.clone();
        let url = Url::parse(&task.url).map_err(|_| failed("This media source could not be inspected."))?;
        let prepared = task.media_inspection_id.and_then(|key| inner.inspections.get(key, &url, Instant::now()));
        (task, inner.tools.clone(), inner.spotify.clone(), inner.contexts.get(&id).cloned(), inner.options.media_metadata_enabled, inner.options.disk_space_protection_enabled, prepared)
    };
    let url = Url::parse(&task.url).map_err(|_| failed("This media source could not be inspected."))?;
    let format = task.media_format.clone().unwrap_or_default();
    let gif = format == "gif";
    let audio_only = format != "mp4" && !gif && !is_caption_format(&format);
    let mut extractor = !gif && context.is_some() || requires_extractor(&task);
    if gif && !extractor && context.is_some() && !is_picture(&task) {
        // FFmpeg fetches a direct link without the sign-in, so yt-dlp does when that is refused.
        extractor = probe_stream(&lookup, &url, false, cancel).await.is_err();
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
        if gif {
            None
        } else if audio_only {
            estimate_audio_bytes(&format, info.duration, extractor)
        } else {
            choice.as_ref().and_then(|c| c.estimated_bytes)
        }
    };
    let mut tags = None;
    if let Some(info) = &prepared {
        job.duration(info.duration);
        job.estimate(selected_estimate(info, &choice), "Selected video and audio metadata; final container size may differ.");
        tags = info.tags.clone();
    } else if !extractor && task.media_inspection_id.is_some() {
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
    if !extractor {
        check_clip(&task, prepared.as_ref().and_then(|info| info.duration))?;
        if task.clip.is_some() && choice.as_ref().is_some_and(|c| cannot_decode(&c.codec)) {
            return Err(failed(UNDECODABLE));
        }
    }
    if is_picture(&task) {
        save_picture(&job, &lookup, &task, &url, context, cancel).await?;
    } else if extractor {
        extract(&job, &lookup, &task, &url, context.as_deref(), prepared, protect, &mut tags, cancel).await?;
    } else {
        let mut selected = Conversion { format: format.clone(), video_stream: task.video_stream, audio_stream: task.audio_stream, clip: task.clip };
        if let (Some(_), Some(choice)) = (&prepared, &choice) {
            (selected.video_stream, selected.audio_stream) = (Some(choice.video_stream), choice.audio_stream);
        }
        let unsized_choice = prepared.is_none() && task.media_inspection_id.is_none() && (task.video_stream.is_some() || format == "mp3");
        let estimating = async {
            if unsized_choice {
                let _ = tokio::time::timeout(Duration::from_secs(10), estimate_selected(&job, &lookup, &task, &url, cancel)).await;
            }
            std::future::pending::<()>().await
        };
        // The conversion never waits for the estimate; ending it drops one still being worked out.
        tokio::select! {
            converted = convert(&job, &lookup, &task, selected, &url, &mut tags, cancel) => converted?,
            () = estimating => {}
        }
    }
    if cancel.is_cancelled() {
        return Err(cancelled());
    }

    job.show(|t| t.message = format!("Verifying finished {}…", format.to_uppercase()));
    if let Some(track) = &task.spotify_track {
        let embedded = embed(&lookup, &spotify, &task.part_path, &format, track, cancel).await;
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        embedded.map_err(failed)?;
    } else if format == "mp3" && tagging {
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
