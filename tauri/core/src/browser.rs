//! One browser request to one reply, ported from `BrowserIntegrationService.cs`.
//! The "use the existing file or replace it" question is not ported: a repeat gets a numbered name.

use crate::media::{inspect_page, inspect_stream, is_known_video_page, is_page_candidate, is_youtube_playlist, Lookup, MediaInfo};
use crate::names::{leaf_filename, media_filename, suggested_filename};
use crate::{AcceptError, Acceptance, BrowserDownload, Cookie, Coordinator, RequestContext};
use reqwest::Url;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use syphon_host::{validate, BrowserReply, BrowserRequest, Context};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const NEEDS_CURRENT_APP: &str = "This download needs the current Syphon app for now.";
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
}

/// What a request can ask of the app's window.
pub trait Desktop: Send + Sync {
    fn activate(&self);
    /// Resolves to whether the person pressed Add.
    fn confirm(&self, offer: Offer) -> BoxFuture<'_, bool>;
}

pub struct Receiver {
    /// The reason, when the engine could not be opened.
    coordinator: Result<Coordinator, String>,
    downloads: PathBuf,
    desktop: Arc<dyn Desktop>,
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

/// Spotify links and YouTube playlists are still the C# app's.
fn stays_with_current_app(url: &Url) -> bool {
    is_youtube_playlist(url) || url.host_str().is_some_and(|host| host == "open.spotify.com")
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
    if stays_with_current_app(&source) {
        return reply(id, "rejected", NEEDS_CURRENT_APP);
    }
    let tools = coordinator.media_tools();
    let found = match &context {
        Some(context) => inspect_page(&tools, &source, Some(context), &CancellationToken::new()).await.map_err(|e| e.message),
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
        Self { coordinator, downloads, desktop }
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
        let known = match coordinator.browser_status(id) {
            Ok(known) => known,
            Err(error) => return refusal(id, error),
        };
        // A repeat carrying sign-in goes on to `accept`, which checks the link and signs the task in.
        let signing_in = request.action == "download" && request.context.is_some();
        match known {
            Some(accepted) if !signing_in => return receipt(id, accepted),
            None if request.action == "status" => return reply(id, "not_found", "No download was accepted for this request."),
            _ => {}
        }
        let url = request.url.unwrap_or_default();
        if request.action == "media-inspect" {
            return media_menu(coordinator, id, &url, request.context.map(sign_in)).await;
        }
        let link = Url::parse(&url).ok();
        if request.action != "download" || link.as_ref().is_some_and(stays_with_current_app) {
            return reply(id, "rejected", NEEDS_CURRENT_APP);
        }
        let media = request.format.is_some() || link.as_ref().is_some_and(is_known_video_page);
        // A video is named after its title, never after the page's own file name.
        let filename = request.suggested_filename.as_deref().filter(|_| !media).and_then(leaf_filename);
        let video_stream = request.video_stream.and_then(|s| i32::try_from(s).ok());
        let audio_stream = request.audio_stream.and_then(|s| i32::try_from(s).ok());
        let quality_height = request.quality_height.and_then(|h| i32::try_from(h).ok());
        if request.show_options && known.is_none() {
            let Some(link) = link else { return reply(id, "rejected", "This browser link is not a valid HTTP(S) download URL.") };
            let name = filename.clone().unwrap_or_else(|| {
                if media {
                    let format = request.format.as_deref().unwrap_or("mp4");
                    media_filename(&link, Some(format), request.title.as_deref(), video_stream, request.youtube_format.as_deref())
                } else {
                    suggested_filename(&link, request.title.as_deref())
                }
            });
            let offer = Offer { name, host: link.host_str().unwrap_or_default().to_string(), link, media };
            if !self.desktop.confirm(offer).await {
                return reply(id, "cancelled", "Download cancelled.");
            }
        }
        let download = BrowserDownload {
            request_id: id,
            url,
            folder: self.downloads.clone(),
            filename,
            title: request.title,
            source_page: request.source_page,
            context: request.context.map(sign_in),
            format: request.format,
            video_stream,
            audio_stream,
            youtube_format: request.youtube_format,
            quality_height,
            inspection_id: request.inspection_id,
            categorize: true,
        
        };
        match coordinator.accept(download) {
            Ok(accepted) => receipt(id, accepted),
            Err(error) => refusal(id, error),
        }
    }
}
