//! Downloads handed over by the browser, ported from `BrowserDownloads.cs`.

use super::{new_task, page_url, sorted, Coordinator, Inner, CLOSING};
use crate::media::{is_caption_format, is_known_video_page, is_page_candidate, valid_format};
use crate::names::{clip_filename, free_destination, media_filename, picture_filename, safe_filename};
use crate::store::browser_identity;
use crate::{Clip, State, Task};
use reqwest::Url;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use syphon_engine::{validate_url, DownloadError, Failure, RequestContext};
use uuid::Uuid;

/// One download the browser asks this app to take over.
#[derive(Debug, Clone, Default)]
pub struct BrowserDownload {
    pub request_id: Uuid,
    pub url: String,
    pub folder: PathBuf,
    /// The name the browser chose; without one the server's name is used.
    pub filename: Option<String>,
    pub title: Option<String>,
    pub source_page: Option<String>,
    /// The browser's sign-in, kept in memory only.
    pub context: Option<RequestContext>,
    /// The media choices; all unset for a plain file.
    pub format: Option<String>,
    pub video_stream: Option<i32>,
    pub audio_stream: Option<i32>,
    pub youtube_format: Option<String>,
    pub quality_height: Option<i32>,
    /// Save only this part of the video.
    pub clip: Option<Clip>,
    /// The link is a picture to save as a GIF, never a page.
    pub picture: bool,
    /// The menu lookup this choice came from.
    pub inspection_id: Option<Uuid>,
    /// `folder` is the downloads folder: a plain file goes into the folder for its kind.
    pub categorize: bool,
}

/// The task a browser request became. `task` is `None` once it has been removed.
#[derive(Debug, Clone)]
pub struct Acceptance {
    pub task_id: Uuid,
    pub task: Option<Task>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcceptError {
    /// This request will never be accepted.
    Rejected(String),
    /// Nothing was saved; the same request may be sent again.
    Unavailable(String),
}

fn rejected(message: impl Into<String>) -> AcceptError {
    AcceptError::Rejected(message.into())
}

/// The media checks of `AcceptBrowserDownload`. Gives the link to save and its format.
fn media_choice(request: &BrowserDownload) -> Result<(Url, Option<String>), AcceptError> {
    let url = Url::parse(&request.url).ok();
    let mut format = request.format.clone();
    if let Some(height) = request.quality_height {
        let tier = [144, 240, 360, 480, 720, 1080, 1440, 2160, 4320].contains(&height);
        let advertised = format.as_deref() == Some("mp4") && request.video_stream.is_none() && request.youtube_format.is_none();
        if !tier || !advertised || url.as_ref().is_some_and(is_known_video_page) {
            return Err(rejected("Invalid advertised video quality."));
        }
    }
    if request.request_id.is_nil() || request.url.len() > 8192 {
        return Err(rejected("Invalid browser request."));
    }
    let mut url = validate_url(&request.url).map_err(|e| rejected(e.message))?;
    if request.title.as_deref().is_some_and(|t| t.encode_utf16().count() > 512) {
        return Err(rejected("Invalid video title."));
    }
    if request.picture && format.as_deref() != Some("gif") {
        return Err(rejected("Invalid media selection."));
    }
    if !request.picture && !format.as_deref().is_some_and(is_caption_format) {
        if let Some(page) = page_url(&url).map_err(rejected)? {
            url = page;
            format.get_or_insert_with(|| "mp4".into());
        }
    }
    if request.youtube_format.as_deref().is_some_and(|id| !is_page_candidate(&url) || !valid_format(id)) {
        return Err(rejected("Invalid video format."));
    }
    let known = format.as_deref().is_none_or(|f| matches!(f, "mp3" | "wav" | "flac" | "m4a" | "opus" | "mp4" | "gif") || is_caption_format(f));
    let streams = [request.video_stream, request.audio_stream];
    if !known || streams.iter().flatten().any(|s| !(0..=255).contains(s)) || format.is_none() && streams.iter().any(Option::is_some) {
        return Err(rejected("Invalid media selection."));
    }
    if request.clip.is_some_and(|clip| !clip.is_valid() || format.as_deref() != Some("mp4")) {
        return Err(rejected("Invalid clip times."));
    }
    Ok((url, format))
}

/// The task and link hash first accepted under `request`.
fn receipt(inner: &Inner, request: Uuid) -> Result<Option<(Uuid, String)>, AcceptError> {
    if inner.closing {
        return Err(AcceptError::Unavailable(CLOSING.into()));
    }
    let store = inner.store.as_ref().ok_or_else(|| AcceptError::Unavailable(CLOSING.into()))?;
    store.find_browser_request(request).map_err(|e| AcceptError::Unavailable(e.to_string()))
}

fn acceptance(inner: &Inner, task_id: Uuid) -> Acceptance {
    Acceptance { task_id, task: inner.tasks.get(&task_id).cloned() }
}

fn matching_receipt(inner: &Inner, url: &Url, format: Option<&str>, request: &BrowserDownload) -> Result<Option<Acceptance>, AcceptError> {
    let Some((task_id, hash)) = receipt(inner, request.request_id)? else { return Ok(None) };
    // A plain download keeps its old receipt; media choices are part of the identity.
    if hash != browser_identity(url.as_str(), format, request.video_stream, request.audio_stream, request.youtube_format.as_deref(), request.quality_height, request.clip) {
        return Err(rejected("This request ID already belongs to a different link."));
    }
    Ok(Some(acceptance(inner, task_id)))
}

fn web_page(page: &str) -> Result<String, AcceptError> {
    Url::parse(page)
        .ok()
        .filter(|u| page.len() <= 8192 && matches!(u.scheme(), "http" | "https") && u.username().is_empty() && u.password().is_none())
        .map(String::from)
        .ok_or_else(|| rejected("Invalid original download page."))
}

impl Coordinator {
    /// What became of an earlier browser request, if it was accepted.
    pub fn browser_status(&self, request: Uuid) -> Result<Option<Acceptance>, AcceptError> {
        let inner = self.shared.lock();
        Ok(receipt(&inner, request)?.map(|(task, _)| acceptance(&inner, task)))
    }

    /// What became of an earlier browser download if `request` matches its link and media choices;
    /// rejects mismatches with the same identity check as `accept_with`.
    pub fn browser_download_status(&self, request: &BrowserDownload) -> Result<Option<Acceptance>, AcceptError> {
        if receipt(&self.shared.lock(), request.request_id)?.is_none() {
            return Ok(None);
        }
        let (url, format) = media_choice(request)?;
        matching_receipt(&self.shared.lock(), &url, format.as_deref(), request)
    }

    /// Takes over one browser download. The task and its receipt are saved together before this
    /// returns, and the same request always gives the same task.
    pub fn accept(&self, request: BrowserDownload) -> Result<Acceptance, AcceptError> {
        self.accept_with(request, true, |_| {})
    }

    /// `accept`, leaving the new task paused for what has to happen before it starts.
    pub fn accept_paused(&self, request: BrowserDownload) -> Result<Acceptance, AcceptError> {
        self.accept_with(request, false, |_| {})
    }

    /// Whether `url` already has a task that only waits for the browser's sign-in again.
    pub(crate) fn awaits_sign_in(&self, task: Uuid) -> bool {
        let inner = self.shared.lock();
        inner.tasks.get(&task).is_some_and(|t| inner.signed_out(t) && matches!(t.state, State::Paused | State::Failed))
    }

    /// `accept` for the app's own queuing: a new task can be left paused, and `mark` records the
    /// group it belongs to before it is first saved.
    pub(super) fn accept_with(&self, request: BrowserDownload, start: bool, mark: impl FnOnce(&mut Task)) -> Result<Acceptance, AcceptError> {
        let (url, format) = media_choice(&request)?;
        let page = request.source_page.as_deref().map(web_page).transpose()?;
        if request.filename.as_deref().is_some_and(|name| name != safe_filename(name)) {
            return Err(rejected("Choose a filename up to 120 characters without reserved names or characters such as / \\ : * ?."));
        }
        let mut inner = self.shared.lock();
        if let Some(accepted) = matching_receipt(&inner, &url, format.as_deref(), &request)? {
            if let (Some(context), true) = (request.context.map(Arc::new), inner.tasks.contains_key(&accepted.task_id)) {
                inner.contexts.insert(accepted.task_id, context);
                inner.change(accepted.task_id, |t| t.requires_browser_context = true).map_err(AcceptError::Unavailable)?;
                return Ok(acceptance(&inner, accepted.task_id));
            }
            return Ok(accepted);
        }
        let context = request.context.map(Arc::new);
        let youtube = request.youtube_format.as_deref();

        // Signing in again after reopening carries on with the job already there.
        let waiting = context.as_ref().and_then(|_| {
            inner.tasks.values().find(|t| {
                t.url == url.as_str()
                    && t.clip == request.clip
                    && (t.media_format.as_deref() == Some("gif")) == (format.as_deref() == Some("gif"))
                    && t.requires_browser_context
                    && !inner.contexts.contains_key(&t.id)
                    && !inner.removing.contains(&t.id)
                    && !t.restart_required
                    && request.filename.as_deref().is_none_or(|name| t.destination.file_name().is_some_and(|n| n == name))
                    && matches!(t.state, State::Paused | State::Failed)
            })
        });
        let id = match waiting.map(|t| t.id) {
            Some(id) => {
                inner
                    .change(id, |t| {
                        t.browser_request_id = Some(request.request_id);
                        t.message = "Browser sign-in refreshed. Ready to resume.".into();
                    })
                    .map_err(AcceptError::Unavailable)?;
                inner.contexts.extend(context.map(|c| (id, c)));
                id
            }
            None => {
                let folder = std::path::absolute(&request.folder).map_err(|_| rejected("Choose a destination filename."))?;
                let name = request.filename.clone().unwrap_or_else(|| {
                    if request.picture {
                        return picture_filename(&url);
                    }
                    let name = media_filename(&url, format.as_deref(), request.title.as_deref(), request.video_stream, youtube);
                    request.clip.map_or(name.clone(), |clip| clip_filename(&name, &clip))
                });
                let wanted = request.filename.as_ref().and(format.as_deref());
                if let Some(wanted) = wanted.filter(|f| !name.rsplit_once('.').is_some_and(|(_, e)| e.eq_ignore_ascii_case(f))) {
                    return Err(rejected(format!("Keep the .{wanted} extension for this download.")));
                }
                // Only a name the server may still change is sorted again when it arrives.
                let sort = request.categorize && format.is_none();
                let folder = match request.categorize && crate::sorts_by_type(format.as_deref()) {
                    true => sorted(&folder, &name).map_err(AcceptError::Unavailable)?,
                    false => folder,
                };
                let destination = free_destination(&folder, &name, &inner.destinations_besides(Uuid::nil())).map_err(rejected)?;
                let mut task = new_task(&url, &destination).map_err(rejected)?;
                task.single_connection = inner.single_by_default;
                task.browser_request_id = Some(request.request_id);
                task.requires_browser_context = context.is_some();
                task.resolve_filename_from_response = request.filename.is_none() && format.is_none();
                task.media_format = format;
                (task.video_stream, task.audio_stream, task.quality_height) = (request.video_stream, request.audio_stream, request.quality_height);
                task.youtube_format = request.youtube_format.clone();
                task.clip = request.clip;
                task.media_inspection_id = request.inspection_id;
                task.extra.insert("PreserveFilename".into(), Value::Bool(request.filename.is_some()));
                if request.picture {
                    task.extra.insert("Picture".into(), Value::Bool(true));
                }
                if sort {
                    task.extra.insert("Categorize".into(), Value::Bool(true));
                }
                if let Some(page) = page {
                    task.extra.insert("SourcePage".into(), Value::String(page));
                }
                if !start {
                    task.state = State::Paused;
                    task.message = "Added to queue. Select Resume to start.".into();
                }
                mark(&mut task);
                let id = task.id;
                inner.set(task).map_err(AcceptError::Unavailable)?;
                inner.contexts.extend(context.map(|c| (id, c)));
                id
            }
        };
        // What the browser is told: the task as accepted, before it starts moving.
        let accepted = acceptance(&inner, id);
        drop(inner);
        // The browser's download is ours now, so a failure to start belongs on the task.
        if let Some(Err(reason)) = start.then(|| self.resume(id)) {
            self.shared.lock().fail(id, &DownloadError::new(Failure::FileSystem, reason));
        }
        self.shared.notify();
        Ok(accepted)
    }
}
