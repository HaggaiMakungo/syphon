//! Browser handoff protocol: framing, request validation and the reply type.
//! Mirrors Syphon.BrowserBridge/Protocol.cs and Syphon.Core/DownloadRequestContext.cs rule for rule.

pub mod transport;

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use uuid::Uuid;

pub const HOST_NAME: &str = "com.syphon.downloads";
pub const MAXIMUM_FRAME_BYTES: usize = 16384;

/// The browser names the calling extension; only the ones Setup listed may connect.
pub fn origin_allowed(allowed: &[String], origin: Option<&str>) -> bool {
    origin.is_some_and(|o| allowed.iter().any(|a| a == o))
}

/// A request the extension is not allowed to make. The message is safe to show.
#[derive(Debug)]
pub struct InvalidData(pub String);
impl InvalidData {
    fn new(m: &str) -> Self {
        Self(m.to_string())
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    #[serde(default = "slash")]
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(default = "yes")]
    pub host_only: bool,
    pub expires: Option<f64>,
}
fn slash() -> String {
    "/".into()
}
fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Context {
    pub url: String,
    pub referrer: Option<String>,
    pub user_agent: Option<String>,
    pub cookies: Option<Vec<Cookie>>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BrowserRequest {
    pub version: i64,
    pub action: String,
    pub request_id: Uuid,
    pub url: Option<String>,
    pub format: Option<String>,
    pub video_stream: Option<i64>,
    pub audio_stream: Option<i64>,
    pub youtube_format: Option<String>,
    pub title: Option<String>,
    #[serde(default)]
    pub show_options: bool,
    pub quality: Option<String>,
    pub estimated_bytes: Option<i64>,
    pub context: Option<Context>,
    pub quality_height: Option<i64>,
    pub inspection_id: Option<Uuid>,
    pub suggested_filename: Option<String>,
    pub source_page: Option<String>,
    /// The part of the video a `clip` saves, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_start: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_end: Option<f64>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BrowserReply {
    pub version: i64,
    pub request_id: Uuid,
    pub status: String,
    pub task_id: Option<Uuid>,
    pub message: String,
    pub task_state: Option<String>,
    pub error_code: Option<String>,
    pub media: Option<serde_json::Value>,
}

impl BrowserReply {
    pub fn unavailable(request_id: Uuid, message: &str, error_code: String) -> Self {
        Self { version: 1, request_id, status: "unavailable".into(), task_id: None, message: message.into(), task_state: None, error_code: Some(error_code), media: None }
    }
}

/// UTF-16 length, matching the C# `string.Length` limits.
fn len16(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Absolute http(s) link with no embedded credentials.
fn plain_web_url(text: &str) -> Option<url::Url> {
    let u = url::Url::parse(text).ok()?;
    (matches!(u.scheme(), "http" | "https") && u.username().is_empty() && u.password().is_none()).then_some(u)
}

fn printable(value: &Option<String>, max: usize) -> bool {
    value.as_ref().is_none_or(|v| len16(v) <= max && v.chars().all(|c| c as u32 >= 32 && c as u32 != 127))
}

impl Context {
    pub fn validate(&self, download_url: &str) -> Result<(), ()> {
        let scope = url::Url::parse(&self.url).map_err(|_| ())?;
        if !matches!(scope.scheme(), "http" | "https")
            || !scope.username().is_empty()
            || scope.password().is_some()
            || self.url != download_url
            || len16(&self.url) > 8192
            || self.cookies.as_ref().is_some_and(|c| c.len() > 64)
        {
            return Err(());
        }
        let referrer_ok = self.referrer.as_ref().is_none_or(|r| plain_web_url(r).is_some());
        if !printable(&self.user_agent, 512) || !printable(&self.referrer, 2048) || !referrer_ok {
            return Err(());
        }
        let host = scope.host_str().unwrap_or("");
        let mut size = 0;
        for cookie in self.cookies.iter().flatten() {
            let name_ok = !cookie.name.is_empty()
                && len16(&cookie.name) <= 256
                && cookie.name.chars().all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c));
            // Browsers send quotes, commas and spaces as they are. A semicolon or a line break would start something new.
            let value_ok = cookie.value.chars().all(|c| matches!(c, ' '..='~') && c != ';');
            let path_ok = !cookie.path.is_empty() && cookie.path.starts_with('/') && printable(&Some(cookie.path.clone()), 2048);
            let domain_ok = !cookie.domain.is_empty()
                && len16(&cookie.domain) <= 253
                && cookie.domain.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'));
            if !(name_ok && value_ok && path_ok && domain_ok) || cookie.expires.is_some_and(|e| !e.is_finite()) {
                return Err(());
            }
            let domain = cookie.domain.trim_start_matches('.').to_ascii_lowercase();
            let host = host.to_ascii_lowercase();
            let matches_site = if cookie.host_only { host == domain } else { host == domain || host.ends_with(&format!(".{domain}")) };
            if !matches_site {
                return Err(());
            }
            size += len16(&cookie.name) + len16(&cookie.value) + len16(&cookie.domain) + len16(&cookie.path);
        }
        if size > 6000 {
            return Err(());
        }
        Ok(())
    }
}

pub fn validate(r: &BrowserRequest) -> Result<(), InvalidData> {
    let act = r.action.as_str();
    // A clip is a download with an action of its own, so that apps without clips refuse it.
    // So is a picture, which apps without this would take for a video.
    let picture = act == "gif";
    let downloads = picture || matches!(act, "download" | "clip");
    let dl_or_inspect = downloads || act == "media-inspect";
    if let Some(page) = &r.source_page {
        if !dl_or_inspect || len16(page) > 8192 || plain_web_url(page).is_none() {
            return Err(InvalidData::new("Invalid original download page."));
        }
    }
    if let Some(id) = r.inspection_id {
        if id.is_nil() || !downloads || r.format.is_none() {
            return Err(InvalidData::new("Invalid video inspection reference."));
        }
    }
    if let Some(ctx) = &r.context {
        if !dl_or_inspect {
            return Err(InvalidData::new("Browser sign-in is supported for downloads and media inspection."));
        }
        if ctx.validate(r.url.as_deref().unwrap_or("")).is_err() {
            return Err(InvalidData::new("Invalid browser download context."));
        }
    }
    if ((r.show_options || r.quality.is_some() || r.estimated_bytes.is_some()) && !downloads)
        || r.quality.as_ref().is_some_and(|q| len16(q) > 120)
        || r.estimated_bytes.is_some_and(|b| b < 1)
    {
        return Err(InvalidData::new("Invalid download options."));
    }
    if let Some(name) = &r.suggested_filename {
        if !downloads || r.format.is_some() || !(1..=512).contains(&len16(name)) || name.contains('/') || name.contains('\\') || name.chars().any(char::is_control) {
            return Err(InvalidData::new("Invalid browser filename."));
        }
    }
    if let Some(title) = &r.title {
        if !downloads || len16(title) > 512 {
            return Err(InvalidData::new("Invalid video title."));
        }
    }
    if r.version != 1 || r.request_id.is_nil() || !matches!(act, "download" | "clip" | "gif" | "status" | "ping" | "media-inspect" | "activate") {
        return Err(InvalidData::new("Unsupported Syphon browser request."));
    }
    let clip_ok = match (r.clip_start, r.clip_end) {
        (None, None) => act != "clip",
        // Slightly under a second, because times in tenths do not subtract exactly.
        (Some(start), Some(end)) => act == "clip" && r.format.as_deref() == Some("mp4") && start.is_finite() && end.is_finite() && start >= 0.0 && end - start >= 0.999,
        _ => false,
    };
    if !clip_ok {
        return Err(InvalidData::new("Invalid clip times."));
    }
    if act == "activate" && r.url.is_some() {
        return Err(InvalidData::new("Activation cannot contain a download URL."));
    }
    if let Some(h) = r.quality_height {
        if !downloads || r.format.as_deref() != Some("mp4") || r.video_stream.is_some() || r.youtube_format.is_some() || !matches!(h, 144 | 240 | 360 | 480 | 720 | 1080 | 1440 | 2160 | 4320) {
            return Err(InvalidData::new("Invalid advertised video quality."));
        }
    }
    let format_ok = matches!(r.format.as_deref(), None | Some("mp3" | "wav" | "flac" | "m4a" | "opus" | "mp4" | "gif" | "srt" | "vtt" | "ass"));
    let stream_bad = |s: Option<i64>| s.is_some_and(|v| !(0..=255).contains(&v));
    let whole_picture = r.format.as_deref() == Some("gif") && r.video_stream.is_none() && r.audio_stream.is_none() && r.youtube_format.is_none();
    if !format_ok
        || picture && !whole_picture
        || stream_bad(r.video_stream)
        || stream_bad(r.audio_stream)
        || ((r.video_stream.is_some() || r.audio_stream.is_some()) && r.format.is_none())
        || (!downloads && (r.format.is_some() || r.video_stream.is_some() || r.audio_stream.is_some()))
    {
        return Err(InvalidData::new("Unsupported media output or stream selection."));
    }
    if let Some(sel) = &r.youtube_format {
        let first_ok = sel.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
        if !downloads || r.format.is_none() || !(1..=64).contains(&len16(sel)) || !first_ok || sel.chars().any(|c| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '.')) {
            return Err(InvalidData::new("Unsupported video format identifier."));
        }
    }
    if dl_or_inspect && r.url.as_ref().is_none_or(|u| len16(u) > 8192 || plain_web_url(u).is_none()) {
        return Err(InvalidData::new("Syphon this supports HTTP and HTTPS links without embedded credentials."));
    }
    Ok(())
}

#[derive(Debug)]
pub enum FrameError {
    Eof,
    TooLarge,
    Io(std::io::Error),
    Utf8,
    Json(String),
}

/// Native messaging frame: u32 little-endian length, then UTF-8 JSON.
pub fn read_frame<T: serde::de::DeserializeOwned>(input: &mut impl Read) -> Result<T, FrameError> {
    let mut header = [0u8; 4];
    match input.read(&mut header[..1]) {
        Ok(0) => return Err(FrameError::Eof),
        Ok(_) => {}
        Err(e) => return Err(FrameError::Io(e)),
    }
    input.read_exact(&mut header[1..]).map_err(FrameError::Io)?;
    let length = u32::from_le_bytes(header) as usize;
    if length == 0 || length > MAXIMUM_FRAME_BYTES {
        return Err(FrameError::TooLarge);
    }
    let mut bytes = vec![0u8; length];
    input.read_exact(&mut bytes).map_err(FrameError::Io)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| FrameError::Utf8)?;
    serde_json::from_str(text).map_err(|e| FrameError::Json(e.to_string()))
}

pub fn write_frame<T: Serialize>(output: &mut impl Write, value: &T) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if bytes.is_empty() || bytes.len() > MAXIMUM_FRAME_BYTES {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Syphon browser response exceeds its size limit."));
    }
    // One write so a frame is never split between header and body.
    let mut frame = Vec::with_capacity(4 + bytes.len());
    frame.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    frame.extend_from_slice(&bytes);
    output.write_all(&frame)?;
    output.flush()
}
