//! Downloads handed over by the browser, ported from `BrowserDownloads.cs`.

use super::{is_video_page, new_task, Coordinator, Inner, CLOSING, NEEDS_CURRENT_APP};
use crate::names::{free_destination, safe_filename, suggested_filename};
use crate::store::url_hash;
use crate::{State, Task};
use reqwest::Url;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use syphon_engine::{validate_url, DownloadError, Failure, RequestContext};
use uuid::Uuid;

/// One download the browser asks this app to take over.
#[derive(Debug, Clone)]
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

    /// Takes over one browser download. The task and its receipt are saved together before this
    /// returns, and the same request always gives the same task.
    pub fn accept(&self, request: BrowserDownload) -> Result<Acceptance, AcceptError> {
        if request.request_id.is_nil() || request.url.len() > 8192 {
            return Err(rejected("Invalid browser request."));
        }
        let url = validate_url(&request.url).map_err(|e| rejected(e.message))?;
        if is_video_page(url.as_str()) {
            return Err(rejected(NEEDS_CURRENT_APP));
        }
        let page = request.source_page.as_deref().map(web_page).transpose()?;
        if request.filename.as_deref().is_some_and(|name| name != safe_filename(name)) {
            return Err(rejected("Choose a filename up to 120 characters without reserved names or characters such as / \\ : * ?."));
        }
        let context = request.context.map(Arc::new);

        let mut inner = self.shared.lock();
        if let Some((task_id, hash)) = receipt(&inner, request.request_id)? {
            if hash != url_hash(url.as_str()) {
                return Err(rejected("This request ID already belongs to a different link."));
            }
            if let (Some(context), true) = (context, inner.tasks.contains_key(&task_id)) {
                inner.contexts.insert(task_id, context);
                inner.change(task_id, |t| t.requires_browser_context = true).map_err(AcceptError::Unavailable)?;
            }
            return Ok(acceptance(&inner, task_id));
        }

        // Signing in again after reopening carries on with the job already there.
        let waiting = context.as_ref().and_then(|_| {
            inner.tasks.values().find(|t| {
                t.url == url.as_str()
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
                let name = request.filename.clone().unwrap_or_else(|| suggested_filename(&url, request.title.as_deref()));
                let destination = free_destination(&folder, &name, &inner.destinations_besides(Uuid::nil())).map_err(rejected)?;
                let mut task = new_task(&url, &destination).map_err(rejected)?;
                task.browser_request_id = Some(request.request_id);
                task.requires_browser_context = context.is_some();
                task.resolve_filename_from_response = request.filename.is_none();
                task.extra.insert("PreserveFilename".into(), Value::Bool(request.filename.is_some()));
                if let Some(page) = page {
                    task.extra.insert("SourcePage".into(), Value::String(page));
                }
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
        if let Err(reason) = self.resume(id) {
            self.shared.lock().fail(id, &DownloadError::new(Failure::FileSystem, reason));
        }
        self.shared.notify();
        Ok(accepted)
    }
}
