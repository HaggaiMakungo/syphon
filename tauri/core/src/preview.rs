//! What a link's headers say about it, before it is accepted (`DownloadPreviewReader`).

use crate::media::{is_known_video_page, is_manifest_url};
use crate::names::{media_filename, response_filename};
use reqwest::{header, redirect, Method, Url};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const LATER: &str = "Media details will be resolved when downloading.";
const SERVER: &str = "Server preview; actual filename, size and resume support are checked when downloading.";
const UNAVAILABLE: &str = "Preview unavailable. You can still queue this link.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub filename: String,
    pub bytes: Option<u64>,
    pub message: String,
}

/// Asks for headers only: no body, no sign-in, three seconds. A server that cannot say leaves the
/// link just as queueable.
pub async fn read_preview(url: &Url, cancel: CancellationToken) -> Result<Preview, String> {
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Use a link without embedded credentials.".into());
    }
    let url = syphon_engine::validate_url(url.as_str()).map_err(|e| e.message)?;
    let manifest = is_manifest_url(&url);
    let name = media_filename(&url, manifest.then_some("mp4"), None, None, None);
    let found = |filename: String, bytes, message: &str| Ok(Preview { filename, bytes, message: message.into() });
    if manifest || is_known_video_page(&url) {
        return found(name, None, LATER);
    }
    let ask = async {
        let client = reqwest::Client::builder().redirect(redirect::Policy::limited(5)).no_gzip().no_brotli().no_deflate().build()?;
        client.request(Method::HEAD, url).send().await
    };
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err("Cancelled.".into()),
        response = tokio::time::timeout(Duration::from_secs(3), ask) => response,
    };
    let Ok(Ok(response)) = response else { return found(name, None, UNAVAILABLE) };
    if !response.status().is_success() {
        return found(name, None, UNAVAILABLE);
    }
    let text = |name| response.headers().get(name).and_then(|v| v.to_str().ok());
    let filename = response_filename(response.url().as_str(), text(header::CONTENT_DISPOSITION)).unwrap_or(name);
    // A compressed length is not the file's size.
    let bytes = text(header::CONTENT_LENGTH).filter(|_| text(header::CONTENT_ENCODING).is_none()).and_then(|v| v.parse().ok());
    found(filename, bytes, SERVER)
}
