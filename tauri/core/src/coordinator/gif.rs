//! GIFs made from a whole file already on disk: a picture found on a page, or a short video that
//! yt-dlp fetched.

use super::media::{failed, Job};
use super::engine_options;
use crate::media::{cannot_decode, cleanup_partials, gif_file_args, original_gif, probe_file, run, Lookup, MediaError, Tool, GIF_LIMIT};
use crate::policy::ensure_space;
use crate::{State, Task};
use reqwest::Url;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use syphon_engine::{transfer, Checkpoint, DownloadError, Failure, Options, RequestContext, Sink};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(super) const TOO_LONG: &str = "GIFs can be up to 15 seconds.";
pub(super) const NOT_CONVERTIBLE: &str = "This video's format can't be made into a GIF.";
const STILL: &str = "This picture doesn't move.";
const NOT_A_PICTURE: &str = "This link isn't a picture Syphon can save as a GIF.";

/// Whether the link is a picture to save as a GIF, never a page.
pub(super) fn is_picture(task: &Task) -> bool {
    task.extra.get("Picture").is_some_and(|v| *v == Value::Bool(true))
}

/// Shows how much of a picture has arrived. Nothing is kept: a stopped picture starts again.
struct Fetching {
    shared: Arc<super::Shared>,
    id: Uuid,
    scratch: PathBuf,
    protect: bool,
    started: Instant,
    checked: AtomicBool,
    full: Mutex<Option<DownloadError>>,
}

impl Sink for Fetching {
    fn commit(&self, checkpoint: &Checkpoint) -> std::io::Result<()> {
        let Some(total) = checkpoint.total.filter(|_| self.protect && !self.checked.swap(true, Ordering::Relaxed)) else { return Ok(()) };
        ensure_space(&self.scratch, total).map_err(|error| {
            let told = std::io::Error::other(error.message.clone());
            *self.full.lock().unwrap_or_else(|e| e.into_inner()) = Some(error);
            told
        })
    }

    fn progress(&self, received: u64, connections: u32) {
        let job = Job { shared: &self.shared, id: self.id };
        job.show(|t| {
            (t.received, t.connections) = (received, connections);
            t.bytes_per_second = received as f64 / self.started.elapsed().as_secs_f64().max(0.25);
            if t.state == State::Downloading {
                t.message = "Downloading picture…".into();
            }
        });
    }
}

/// Fetches the first of `sources` that answers, into `scratch`. All but the last also have to be GIFs.
async fn fetch(job: &Job<'_>, sources: &[Url], scratch: &Path, options: &Options, protect: bool, cancel: &CancellationToken) -> Result<(), DownloadError> {
    for (at, source) in sources.iter().enumerate() {
        match std::fs::remove_file(scratch) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        let sink = Arc::new(Fetching { shared: job.shared.clone(), id: job.id, scratch: scratch.into(), protect, started: Instant::now(), checked: AtomicBool::new(false), full: Mutex::new(None) });
        let fetched = transfer(source.as_str(), scratch, Checkpoint::default(), options, sink.clone(), cancel.clone()).await;
        if let Some(full) = sink.full.lock().unwrap_or_else(|e| e.into_inner()).take() {
            return Err(full);
        }
        let last = at + 1 == sources.len();
        match fetched {
            Ok(_) if last || is_gif(scratch)? => return Ok(()),
            Ok(_) => {}
            // A busy server is tried again later, not given up for a preview.
            Err(error) if last || error.transient || error.failure == Failure::Cancelled => return Err(error),
            Err(_) => {}
        }
    }
    Err(failed(NOT_A_PICTURE))
}

fn is_gif(file: &Path) -> std::io::Result<bool> {
    let mut start = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(std::fs::File::open(file)?, 6), &mut start)?;
    Ok(start == b"GIF87a" || start == b"GIF89a")
}

/// Makes the GIF `part` from the file `source`. A real GIF is moved there as it is.
pub(super) async fn gif_from_file(job: &Job<'_>, lookup: &Lookup, source: &Path, part: &Path, cancel: &CancellationToken) -> Result<(), DownloadError> {
    // Without an exit code, FFprobe did not get to say anything about the file.
    let stopped = |error: &MediaError| error.category == "cancelled" || error.exit_code.is_none();
    let file = match probe_file(lookup, source, cancel).await {
        Ok(file) => file,
        Err(error) if stopped(&error) => return Err(error.into_download_error()),
        Err(_) => return Err(failed(NOT_A_PICTURE)),
    };
    if file.frames < 2 {
        return Err(failed(if file.frames == 0 { NOT_A_PICTURE } else { STILL }));
    }
    if is_gif(source)? {
        std::fs::rename(source, part)?;
        return Ok(());
    }
    if cannot_decode(&file.codec) {
        return Err(failed(NOT_CONVERTIBLE));
    }
    if file.seconds > GIF_LIMIT {
        return Err(failed(TOO_LONG));
    }
    job.duration(Some(file.seconds));
    job.show(|t| t.message = "Making the GIF…".into());
    let program = lookup.find(Tool::Ffmpeg).map_err(failed)?;
    run(&program, Tool::Ffmpeg, &gif_file_args(source, part), None, cancel, Duration::from_secs(600)).await.map(drop).map_err(|e| e.into_download_error())
}

/// Saves the picture `task` links to as a GIF.
pub(super) async fn save_picture(job: &Job<'_>, lookup: &Lookup, task: &Task, url: &Url, context: Option<Arc<RequestContext>>, cancel: &CancellationToken) -> Result<(), DownloadError> {
    let (protect, options) = {
        let inner = job.shared.lock();
        let options = engine_options(&inner.options, task, job.shared.limiter.clone());
        (inner.options.disk_space_protection_enabled, Options { connections: 1, context, ..options })
    };
    let mut scratch = task.part_path.as_os_str().to_os_string();
    scratch.push(".yt.source");
    let scratch = PathBuf::from(scratch);
    let sources: Vec<Url> = original_gif(url).filter(|original| original != url).into_iter().chain([url.clone()]).collect();
    let saved = async {
        fetch(job, &sources, &scratch, &options, protect, cancel).await?;
        gif_from_file(job, lookup, &scratch, &task.part_path, cancel).await
    }
    .await;
    let _ = cleanup_partials(&task.part_path);
    if saved.is_err() {
        let _ = std::fs::remove_file(&task.part_path);
    }
    saved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Coordinator, TransferOptions};
    use syphon_engine::testserver::{start, Behavior};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_preview_is_used_only_when_the_full_size_gif_is_not_there() {
        let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("gif-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, bytes) in [("full.gif", "GIF89a full"), ("page.gif", "<html>"), ("preview.webp", "preview")] {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        let server = start(Behavior::folder(dir.clone()), 0).await;
        let busy = start(Behavior { status: Some(503), ..Behavior::new(1) }, 0).await;
        let c = Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap();
        let job = Job { shared: &c.shared, id: Uuid::new_v4() };
        let scratch = dir.join("scratch");
        let at = |name: &str| Url::parse(&format!("http://{}/{name}", server.addr)).unwrap();
        let options = Options { connections: 1, max_retries: 0, ..Options::default() };
        let cancel = CancellationToken::new();
        for (first, saved) in [("full.gif", "GIF89a full"), ("gone.gif", "preview"), ("page.gif", "preview")] {
            fetch(&job, &[at(first), at("preview.webp")], &scratch, &options, true, &cancel).await.unwrap();
            assert_eq!(std::fs::read_to_string(&scratch).unwrap(), saved, "{first}");
        }
        let asked = server.heads.lock().unwrap().len();
        let error = fetch(&job, &[Url::parse(&busy.url()).unwrap(), at("preview.webp")], &scratch, &options, true, &cancel).await.unwrap_err();
        assert!(error.transient, "{error:?}");
        cancel.cancel();
        let error = fetch(&job, &[at("full.gif"), at("preview.webp")], &scratch, &options, true, &cancel).await.unwrap_err();
        assert_eq!((error.failure, server.heads.lock().unwrap().len()), (Failure::Cancelled, asked));
    }
}
