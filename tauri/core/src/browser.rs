//! One browser request to one reply, ported from `BrowserIntegrationService.cs`.
//! A plain file that repeats a download asks what to do first.

use crate::media::{inspect_page, inspect_signed, inspect_stream, is_known_video_page, is_page_candidate, is_youtube_playlist, Lookup, MediaInfo};
use crate::names::{clip_filename, leaf_filename, media_filename, picture_filename, suggested_filename};
use crate::{category, is_spotify_collection, is_spotify_track, AcceptError, Acceptance, BrowserDownload, Clip, Cookie, Coordinator, Duplicate, RequestContext, State};
use reqwest::Url;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use syphon_host::{validate, BrowserReply, BrowserRequest, Context};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const UNREADABLE: &str = "This media source could not be inspected.";
const NOT_SAVED: &str = "Syphon could not save this request. Retry the same request from the extension.";

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A download waiting for the person to allow it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub name: String,
    pub host: String,
    pub link: Url,
    /// Video or audio, whose details are only known once it downloads.
    pub media: bool,
    pub format: Option<String>,
    /// The quality the person picked in the browser, and the size it should come to.
    pub quality: Option<String>,
    pub estimated_bytes: Option<i64>,
}

/// What the person set in the options window, besides saying yes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    /// A filename of their own; `None` keeps the offered one.
    pub name: Option<String>,
    /// A folder of their own; downloads there are not sorted by type.
    pub folder: Option<PathBuf>,
    /// Add to the queue without starting.
    pub paused: bool,
}

/// What to do with a download that repeats one already here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    Cancel,
    UseExisting,
    SaveNumbered,
    Replace,
}

#[derive(Debug, Clone)]
pub struct DuplicateOffer {
    pub duplicate: Duplicate,
    /// The name a second copy would get.
    pub numbered_name: String,
    /// What the new download would be called, and where it comes from.
    pub name: String,
    pub link: Url,
}

/// A file the browser is sending, which a download with an expired link may be waiting for.
pub struct Fresh {
    pub link: Url,
    /// What it would be saved as.
    pub name: String,
    pub context: Option<RequestContext>,
    pub request_id: Option<Uuid>,
    /// The page it was found on.
    pub page: Option<String>,
}

/// What a request can ask of the app's window.
pub trait Desktop: Send + Sync {
    fn activate(&self);
    /// Resolves to whether the person pressed Add.
    fn confirm(&self, offer: Offer) -> BoxFuture<'_, bool>;
    /// The options window: `None` when the person cancelled. A window with no options just asks.
    fn choose(&self, offer: Offer) -> BoxFuture<'_, Option<Choice>> {
        Box::pin(async move { self.confirm(offer).await.then(Choice::default) })
    }
    /// The answer the person asked to have remembered.
    fn duplicate_choice(&self) -> Option<Resolution> {
        None
    }
    fn duplicate(&self, offer: DuplicateOffer) -> BoxFuture<'_, Resolution>;
    /// Where downloads go, when it is not the folder the receiver was given.
    fn download_folder(&self) -> Option<PathBuf> {
        None
    }
    /// Lists a playlist or Spotify link's tracks for the person to choose from.
    fn sheet(&self, _url: &str) {}
    /// The download that takes this file as its new link, if one is waiting for it. It is then
    /// that download's, and the browser is told it was accepted.
    fn claim(&self, _fresh: Fresh) -> BoxFuture<'_, Option<Uuid>> {
        Box::pin(async { None })
    }
}

/// How long the browser is kept waiting for the duplicate prompt.
const PROMPT_LIMIT: Duration = Duration::from_secs(12);
const PROMPT_TIMED_OUT: &str = "Duplicate prompt timed out. Retry from the extension or Syphon.";

pub struct Receiver {
    /// The reason, when the engine could not be opened.
    coordinator: Result<Coordinator, String>,
    downloads: PathBuf,
    desktop: Arc<dyn Desktop>,
    prompt_limit: Duration,
}

fn reply(id: Uuid, status: &str, message: &str) -> BrowserReply {
    BrowserReply { version: 1, request_id: id, status: status.into(), task_id: None, message: message.into(), task_state: None, error_code: None, media: None }
}

fn receipt(id: Uuid, accepted: Acceptance) -> BrowserReply {
    let (status, message) = match accepted.task {
        Some(_) => ("accepted", "Added to Syphon."),
        None => ("removed", "The download was removed."),
    };
    BrowserReply { task_id: Some(accepted.task_id), task_state: accepted.task.map(|t| format!("{:?}", t.state)), ..reply(id, status, message) }
}

fn refusal(id: Uuid, error: AcceptError) -> BrowserReply {
    match error {
        AcceptError::Rejected(message) => reply(id, "rejected", &message),
        AcceptError::Unavailable(_) => reply(id, "unavailable", NOT_SAVED),
    }
}

fn sign_in(context: Context) -> RequestContext {
    let cookies = context.cookies.into_iter().flatten().map(|c| Cookie {
        name: c.name,
        value: c.value,
        domain: c.domain,
        path: c.path,
        secure: c.secure,
        host_only: c.host_only,
        expires: c.expires,
    });
    RequestContext { url: context.url, referrer: context.referrer, user_agent: context.user_agent, cookies: cookies.collect() }
}

/// Downloads beside the old file under a numbered name, to be swapped in once verified.
fn replace(coordinator: &Coordinator, download: &BrowserDownload, found: &Duplicate) -> Result<Acceptance, AcceptError> {
    let staged = coordinator.next_numbered(&found.destination, true, 120).map_err(AcceptError::Rejected)?;
    let unusable = || AcceptError::Rejected("Choose a destination filename.".into());
    let request = BrowserDownload {
        folder: staged.parent().ok_or_else(unusable)?.to_path_buf(),
        filename: Some(staged.file_name().and_then(|n| n.to_str()).ok_or_else(unusable)?.to_string()),
        categorize: false,
        ..download.clone()
    };
    let accepted = coordinator.accept_paused(request)?;
    let task = accepted.task_id;
    coordinator.configure_replacement(task, &found.destination, found.task.as_ref().map(|t| t.id)).map_err(AcceptError::Rejected)?;
    // A failure to start belongs on the task.
    let _ = coordinator.resume(task);
    Ok(Acceptance { task_id: task, task: coordinator.get(task) })
}

const CHOOSE_IN_SYPHON: &str = "Choose what to download in Syphon.";

/// Whether the link is a Spotify page or a playlist, which hold nothing to save by themselves.
fn lists_items(url: &Url) -> bool {
    is_youtube_playlist(url) || url.host_str() == Some("open.spotify.com")
}

/// `MediaTools.InspectAsync`: yt-dlp for a video page, otherwise FFprobe or the manifest. A link
/// that only might be a page is read as media when yt-dlp refuses it.
async fn look_up(tools: &Lookup, url: &Url) -> Result<MediaInfo, String> {
    let mut page_error = None;
    if is_known_video_page(url) || is_page_candidate(url) {
        match inspect_page(tools, url, None, &CancellationToken::new()).await {
            Ok(info) => return Ok(info),
            Err(error) if is_known_video_page(url) => return Err(error.message),
            Err(error) => page_error = Some(error.message),
        }
    }
    inspect_stream(tools, url, false, true).await.map_err(|error| page_error.unwrap_or(error))
}

/// `HandleMediaInspectAsync`.
async fn media_menu(coordinator: &Coordinator, id: Uuid, url: &str, context: Option<RequestContext>) -> BrowserReply {
    let Ok(source) = Url::parse(url) else { return reply(id, "rejected", UNREADABLE) };
    if lists_items(&source) {
        return reply(id, "rejected", CHOOSE_IN_SYPHON);
    }
    let tools = coordinator.media_tools();
    let found = match &context {
        Some(context) => inspect_signed(&tools, &source, Some(context), &CancellationToken::new()).await.map(|(info, _)| info).map_err(|e| e.message),
        None => look_up(&tools, &source).await,
    };
    let mut info = match found {
        Ok(info) => info,
        Err(message) => return reply(id, "rejected", &message),
    };
    if context.is_none() {
        // Stream numbers are better than advertised qualities, when they can be had.
        if info.qualities.iter().any(|q| q.resolve_at_download) {
            if let Ok(prepared) = inspect_stream(&tools, &source, true, false).await {
                info = prepared;
            }
        }
        coordinator.remember_inspection(id, &source, info.clone());
    }
    let Ok(media) = serde_json::to_value(&info) else { return reply(id, "rejected", UNREADABLE) };
    BrowserReply { media: Some(media), ..reply(id, "ready", &info.message) }
}

impl Receiver {
    pub fn new(coordinator: Result<Coordinator, String>, downloads: PathBuf, desktop: Arc<dyn Desktop>) -> Self {
        Self { coordinator, downloads, desktop, prompt_limit: PROMPT_LIMIT }
    }

    pub fn prompt_limit(mut self, limit: Duration) -> Self {
        self.prompt_limit = limit;
        self
    }

    fn folder(&self) -> PathBuf {
        self.desktop.download_folder().unwrap_or_else(|| self.downloads.clone())
    }

    /// What a plain file would be called, and the download or file it repeats.
    fn repeated(&self, coordinator: &Coordinator, download: &BrowserDownload, link: &Url) -> Option<(String, Duplicate)> {
        let name = download.filename.clone().unwrap_or_else(|| suggested_filename(link, download.title.as_deref()));
        let found = coordinator.find_duplicate(&download.url, &self.folder().join(category(&name, None)).join(&name))?;
        // The same request arriving twice at once is not a second copy.
        if matches!(coordinator.browser_download_status(download), Ok(Some(_))) {
            return None;
        }
        // A fresh sign-in for a waiting job is not a second copy.
        if download.context.is_some() && found.task.as_ref().is_some_and(|t| coordinator.awaits_sign_in(t.id)) {
            return None;
        }
        Some((name, found))
    }

    /// For a plain file that repeats a download or a file: asks what to do and does it. `None`
    /// carries on with an ordinary, numbered download.
    async fn resolve_duplicate(&self, coordinator: &Coordinator, download: &BrowserDownload, link: &Url, name: String, mut found: Duplicate) -> Option<BrowserReply> {
        let id = download.request_id;
        let destination = self.folder().join(category(&name, None)).join(&name);
        let remembered = self.desktop.duplicate_choice().filter(|choice| match choice {
            Resolution::UseExisting | Resolution::SaveNumbered => true,
            Resolution::Replace => found.can_replace,
            Resolution::Cancel => false,
        });
        let resolution = match remembered {
            Some(choice) => choice,
            None => {
                let numbered = coordinator.next_numbered(&found.destination, true, 120).ok()?;
                let numbered_name = numbered.file_name()?.to_string_lossy().into_owned();
                let asked = self.desktop.duplicate(DuplicateOffer { duplicate: found.clone(), numbered_name, name: name.clone(), link: link.clone() });
                match tokio::time::timeout(self.prompt_limit, asked).await {
                    Ok(answer) => answer,
                    Err(_) => return Some(reply(id, "cancelled", PROMPT_TIMED_OUT)),
                }
            }
        };
        let _adding = coordinator.adding();
        // Things may have moved on while the person decided.
        found = coordinator.find_duplicate(&download.url, &destination).unwrap_or(found);
        match resolution {
            Resolution::Cancel => Some(reply(id, "cancelled", "Download cancelled.")),
            Resolution::SaveNumbered => None,
            Resolution::UseExisting => {
                let Some(task) = found.task else { return Some(reply(id, "cancelled", "Existing file was kept on disk.")) };
                Some(match coordinator.use_existing(task.id, download.clone()) {
                    Ok(accepted) => {
                        if matches!(task.state, State::Paused | State::Failed) {
                            // A download that cannot resume keeps its own explanation.
                            let _ = coordinator.resume(task.id);
                        }
                        receipt(id, accepted)
                    }
                    Err(error) => refusal(id, error),
                })
            }
            Resolution::Replace => Some(match replace(coordinator, download, &found) {
                Ok(accepted) => receipt(id, accepted),
                Err(error) => refusal(id, error),
            }),
        }
    }

    pub async fn handle(&self, request: BrowserRequest) -> BrowserReply {
        let id = request.request_id;
        if let Err(invalid) = validate(&request) {
            return reply(id, "rejected", &invalid.0);
        }
        let coordinator = match &self.coordinator {
            Ok(coordinator) => coordinator,
            Err(reason) => return reply(id, "unavailable", reason),
        };
        if matches!(request.action.as_str(), "ping" | "activate") {
            if request.action == "activate" {
                self.desktop.activate();
            }
            return reply(id, "ready", "Syphon is ready.");
        }
        let url = request.url.unwrap_or_default();
        let video_stream = request.video_stream.and_then(|s| i32::try_from(s).ok());
        let audio_stream = request.audio_stream.and_then(|s| i32::try_from(s).ok());
        let quality_height = request.quality_height.and_then(|h| i32::try_from(h).ok());
        let clip = request.clip_start.zip(request.clip_end).map(|(start, end)| Clip { start, end });
        let picture = request.action == "gif";
        let downloads = picture || matches!(request.action.as_str(), "download" | "clip");
        let check = BrowserDownload {
            request_id: id,
            url: url.clone(),
            format: request.format.clone(),
            video_stream,
            audio_stream,
            youtube_format: request.youtube_format.clone(),
            quality_height,
            clip,
            picture,
            ..BrowserDownload::default()
        };
        let known = match request.action.as_str() {
            "download" | "clip" | "gif" => coordinator.browser_download_status(&check),
            _ => coordinator.browser_status(id),
        };
        let known = match known {
            Ok(known) => known,
            Err(error) => return refusal(id, error),
        };
        // A repeat carrying sign-in goes on to `accept`, which checks the link and signs the task in.
        let signing_in = downloads && request.context.is_some();
        match known {
            Some(accepted) if !signing_in => return receipt(id, accepted),
            None if request.action == "status" => return reply(id, "not_found", "No download was accepted for this request."),
            _ => {}
        }
        if request.action == "media-inspect" {
            return media_menu(coordinator, id, &url, request.context.map(sign_in)).await;
        }
        let link = Url::parse(&url).ok();
        // `validate` leaves only downloads here.
        if let Some(link) = link.as_ref().filter(|link| lists_items(link)) {
            if is_youtube_playlist(link) || is_spotify_track(link) || is_spotify_collection(link) {
                self.desktop.sheet(&url);
            }
            return reply(id, "rejected", CHOOSE_IN_SYPHON);
        }
        let media = request.format.is_some() || link.as_ref().is_some_and(is_known_video_page);
        // A video is named after its title, never after the page's own file name.
        let filename = request.suggested_filename.as_deref().filter(|_| !media).and_then(leaf_filename);
        if let (false, true, Some(link)) = (media, known.is_none(), link.as_ref().filter(|l| matches!(l.scheme(), "http" | "https"))) {
            let name = filename.clone().unwrap_or_else(|| suggested_filename(link, request.title.as_deref()));
            let fresh = Fresh { link: link.clone(), name, context: request.context.clone().map(sign_in), request_id: Some(id), page: request.source_page.clone() };
            if let Some(task) = self.desktop.claim(fresh).await {
                return BrowserReply { task_id: Some(task), task_state: Some("Queued".into()), ..reply(id, "accepted", "Added to Syphon.") };
            }
        }
        let mut choice = Choice::default();
        if request.show_options && known.is_none() {
            let Some(link) = link else { return reply(id, "rejected", "This browser link is not a valid HTTP(S) download URL.") };
            let format = media.then(|| request.format.as_deref().unwrap_or("mp4").to_string());
            let name = filename.clone().unwrap_or_else(|| {
                if picture {
                    picture_filename(&link)
                } else if let Some(format) = format.as_deref() {
                    let name = media_filename(&link, Some(format), request.title.as_deref(), video_stream, request.youtube_format.as_deref());
                    clip.map_or(name.clone(), |clip| clip_filename(&name, &clip))
                } else {
                    suggested_filename(&link, request.title.as_deref())
                }
            });
            let offer = Offer { name, host: link.host_str().unwrap_or_default().to_string(), link, media, format, quality: request.quality.clone(), estimated_bytes: request.estimated_bytes };
            match self.desktop.choose(offer).await {
                Some(made) => choice = made,
                None => return reply(id, "cancelled", "Download cancelled."),
            }
        }
        let chosen_folder = choice.folder.is_some();
        let download = BrowserDownload {
            request_id: id,
            url,
            folder: choice.folder.unwrap_or_else(|| self.folder()),
            filename: choice.name.or(filename),
            title: request.title,
            source_page: request.source_page,
            context: request.context.map(sign_in),
            format: request.format,
            video_stream,
            audio_stream,
            youtube_format: request.youtube_format,
            quality_height,
            clip,
            picture,
            inspection_id: request.inspection_id,
            categorize: !chosen_folder,
        
        };
        let accept = |download| match if choice.paused { coordinator.accept_paused(download) } else { coordinator.accept(download) } {
            Ok(accepted) => receipt(id, accepted),
            Err(error) => refusal(id, error),
        };
        if let (false, true, Some(link)) = (media, known.is_none(), Url::parse(&download.url).ok()) {
            let (name, found) = {
                let _adding = coordinator.adding();
                match self.repeated(coordinator, &download, &link) {
                    Some(repeated) => repeated,
                    None => return accept(download),
                }
            };
            if let Some(reply) = self.resolve_duplicate(coordinator, &download, &link, name, found).await {
                return reply;
            }
        }
        accept(download)
    }
}
