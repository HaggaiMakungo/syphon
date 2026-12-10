//! One browser request to one reply, ported from `BrowserIntegrationService.cs`.
//! The "use the existing file or replace it" question is not ported: a repeat gets a numbered name.

use crate::coordinator::is_video_page;
use crate::names::{leaf_filename, suggested_filename};
use crate::{AcceptError, Acceptance, BrowserDownload, Cookie, Coordinator, RequestContext};
use reqwest::Url;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use syphon_host::{validate, BrowserReply, BrowserRequest, Context};
use uuid::Uuid;

const NEEDS_CURRENT_APP: &str = "This download needs the current Syphon app for now.";
const NOT_SAVED: &str = "Syphon could not save this request. Retry the same request from the extension.";

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A download waiting for the person to allow it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub name: String,
    pub host: String,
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
        if request.action != "download" || request.format.is_some() || is_video_page(&url) {
            return reply(id, "rejected", NEEDS_CURRENT_APP);
        }
        let filename = request.suggested_filename.as_deref().and_then(leaf_filename);
        if request.show_options && known.is_none() {
            let Ok(link) = Url::parse(&url) else { return reply(id, "rejected", "This browser link is not a valid HTTP(S) download URL.") };
            let name = filename.clone().unwrap_or_else(|| suggested_filename(&link, request.title.as_deref()));
            let offer = Offer { name, host: link.host_str().unwrap_or_default().to_string() };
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
            ..Default::default()
        };
        match coordinator.accept(download) {
            Ok(accepted) => receipt(id, accepted),
            Err(error) => refusal(id, error),
        }
    }
}
