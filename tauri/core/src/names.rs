//! Safe filenames for downloads, ported from `BrowserDownloads.cs` and `DownloadPreview.cs`.
//! Lengths are in UTF-16 units, as C# counts them.

use crate::Clip;
use crate::media::{is_caption_format, is_caption_url, is_known_video_page, is_page_candidate, picture_name, placeholder_stem};
use reqwest::Url;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

fn is_bidi(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A single filename Windows accepts, at most 120 long.
pub fn safe_filename(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c.is_control() || is_bidi(c) || "\"<>|:*?\\/".contains(c) { '_' } else { c }).collect();
    let mut name = cleaned.trim_matches([' ', '.']).to_string();
    // Keep a short extension when truncating a long server-supplied name.
    if len16(&name) > 120 {
        let extension = Some(extension(&name)).filter(|e| len16(e) <= 16).unwrap_or_default().to_string();
        name = take16(&name, 119 - len16(&extension)).to_string() + &extension;
    }
    let name = name.trim_end_matches([' ', '.']);
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ').to_uppercase();
    let numbered_device = (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.chars().count() == 4
        && stem.chars().last().is_some_and(|c| "0123456789¹²³".contains(c));
    if name.is_empty() {
        "download.bin".into()
    } else if numbered_device || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$") {
        format!("_{name}")
    } else {
        name.into()
    }
}

/// The link's last path segment as a filename.
pub fn url_filename(url: &Url) -> String {
    safe_filename(&unescape(url.path().rsplit('/').next().unwrap_or_default()))
}

/// The name of the GIF a picture is saved as.
pub fn picture_filename(url: &Url) -> String {
    let name = url_filename(url);
    let stem = picture_name(url).unwrap_or_else(|| name[..name.len() - extension(&name).len()].into());
    safe_filename(&format!("{stem}.gif"))
}

/// The name for a browser download: the page's title if it has one, with the link's extension.
pub fn suggested_filename(url: &Url, title: Option<&str>) -> String {
    media_filename(url, None, title, None, None)
}

/// `SuggestedBrowserFilename`: as above, for a download that may be media.
pub fn media_filename(url: &Url, format: Option<&str>, title: Option<&str>, video_stream: Option<i32>, youtube_format: Option<&str>) -> String {
    let captions = format.is_some_and(is_caption_format);
    if is_caption_url(url) {
        let language = url.query().unwrap_or_default().split('&').find_map(|q| q.strip_prefix("lang="));
        let language = language.map_or_else(|| "subtitles".to_string(), unescape);
        return safe_filename(&format!("captions-{language}")) + "." + format.filter(|_| captions).unwrap_or("vtt");
    }
    let page = !captions && (is_known_video_page(url) || format.is_some() && video_stream.is_none() && is_page_candidate(url));
    let format = format.or(page.then_some("mp4"));
    let mut name = if page {
        placeholder_stem(url) + &youtube_format.map(|f| format!("-{f}")).unwrap_or_default() + ".mp4"
    } else {
        url_filename(url)
    };
    if let Some(format) = format {
        let stream = video_stream.map(|index| format!("-stream{index}")).unwrap_or_default();
        name = format!("{}{stream}.{format}", &name[..name.len() - extension(&name).len()]);
    }
    let Some(title) = title.filter(|t| !t.trim().is_empty()) else { return name };
    let extension_of_name = extension(&name);
    // URL-shaped browser titles must never become a full URL filename.
    let lower = title.to_ascii_lowercase();
    let absolute = if title.contains("://") { title.to_string() } else { format!("https://{title}") };
    let title = match Url::parse(&absolute) {
        Ok(link)
            if lower.starts_with("http://")
                || lower.starts_with("https://")
                || title.contains('/') && link.host_str().is_some_and(|h| h.contains('.')) =>
        {
            url_filename(&link)
        }
        _ => title.to_string(),
    };
    let mut stem = safe_filename(&title);
    if extension(&stem).to_lowercase() == extension_of_name.to_lowercase() {
        stem.truncate(stem.len() - extension(&stem).len());
    }
    take16(&stem, 100).trim_end_matches([' ', '.']).to_string() + extension_of_name
}

/// `name` with the clip's times, so it is told apart from the whole video and from other clips.
pub fn clip_filename(name: &str, clip: &Clip) -> String {
    let clock = |seconds: f64| {
        let tenths = (seconds * 10.0).round() as u64;
        let (hours, minutes, rest) = (tenths / 36_000, tenths / 600 % 60, tenths % 600);
        let seconds = format!("{:02}{}", rest / 10, if rest % 10 == 0 { String::new() } else { format!(".{}", rest % 10) });
        if hours > 0 { format!("{hours}.{minutes:02}.{seconds}") } else { format!("{minutes}.{seconds}") }
    };
    let extension = extension(name);
    let suffix = format!(" (clip {}-{})", clock(clip.start), clock(clip.end));
    let stem = take16(&name[..name.len() - extension.len()], 100usize.saturating_sub(len16(&suffix)));
    format!("{}{suffix}{extension}", stem.trim_end_matches([' ', '.']))
}

/// The filename a `Content-Disposition` header asks for, if it asks for one.
pub fn disposition_filename(header: &str) -> Option<String> {
    let mut parts = parameters(header).into_iter();
    // The header starts with its type, e.g. `attachment`.
    if parts.next().is_none_or(|kind| kind.trim().is_empty() || kind.contains('=')) {
        return None;
    }
    let (mut extended, mut plain) = (None, None);
    for part in parts {
        let Some((key, value)) = part.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        if key.eq_ignore_ascii_case("filename*") {
            extended = utf8_value(value.trim_matches('"'));
        } else if key.eq_ignore_ascii_case("filename") {
            plain = Some(value.trim_matches('"').to_string());
        }
    }
    [extended, plain].into_iter().flatten().find_map(|value| leaf_filename(&value))
}

/// The last part of a name that may carry a path, made safe; nothing if none is left.
pub(crate) fn leaf_filename(value: &str) -> Option<String> {
    let leaf = value.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    (!leaf.trim_matches('.').is_empty()).then(|| safe_filename(leaf))
}

/// The name a response asks for: its header, else the last segment of the link that answered.
pub(crate) fn response_filename(url: &str, disposition: Option<&str>) -> Option<String> {
    disposition.and_then(disposition_filename).or_else(|| {
        let url = Url::parse(url).ok()?;
        leaf_filename(&unescape(url.path().rsplit('/').next().unwrap_or_default()))
    })
}

/// `name` in `folder`, or `name (2)` and so on while a file or another download has it.
pub fn free_destination(folder: &Path, name: &str, taken: &[PathBuf]) -> Result<PathBuf, String> {
    let key = |path: &Path| path.to_string_lossy().to_lowercase();
    let taken: HashSet<String> = taken.iter().map(|p| key(p)).collect();
    let extension = extension(name);
    let stem = &name[..name.len() - extension.len()];
    let mut path = folder.join(name);
    let mut number = 2;
    // `symlink_metadata` also sees a link whose target is gone.
    while path.symlink_metadata().is_ok() || taken.contains(&key(&path)) {
        if number > 10000 {
            return Err("Too many files have that name. Choose a destination in Syphon.".into());
        }
        path = folder.join(format!("{stem} ({number}){extension}"));
        number += 1;
    }
    Ok(path)
}

/// `.ext` including the dot, or nothing.
fn extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(dot) if dot + 1 < name.len() => &name[dot..],
        _ => "",
    }
}

fn len16(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The longest prefix of at most `units` UTF-16 units that splits no character.
fn take16(text: &str, units: usize) -> &str {
    let mut used = 0;
    let end = text.char_indices().find(|(_, c)| {
        used += c.len_utf16();
        used > units
    });
    end.map_or(text, |(at, _)| &text[..at])
}

/// Splits a header on `;`, leaving quoted text whole.
fn parameters(header: &str) -> Vec<&str> {
    let (mut parts, mut start, mut quoted, mut escaped) = (Vec::new(), 0, false, false);
    for (at, c) in header.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ';' if !quoted => {
                parts.push(&header[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(&header[start..]);
    parts
}

/// `UTF-8'language'percent-encoded`; other character sets fall back to the plain name.
fn utf8_value(value: &str) -> Option<String> {
    let (charset, rest) = value.split_once('\'')?;
    let (_, encoded) = rest.split_once('\'')?;
    charset.eq_ignore_ascii_case("utf-8").then(|| unescape(encoded))
}

/// Percent-decodes, leaving escapes that are not valid UTF-8 as they were.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let escape = |at: usize| {
        let hex = text.get(at + 1..at + 3)?;
        (bytes.get(at) == Some(&b'%') && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| u8::from_str_radix(hex, 16).ok())
            .flatten()
    };
    let (mut out, mut at) = (String::new(), 0);
    while at < bytes.len() {
        let start = at;
        let mut run = Vec::new();
        while let Some(byte) = escape(at) {
            run.push(byte);
            at += 3;
        }
        if run.is_empty() {
            let c = text[at..].chars().next().unwrap_or_default();
            out.push(c);
            at += c.len_utf8();
            continue;
        }
        let mut offset = start;
        for chunk in run.utf8_chunks() {
            out.push_str(chunk.valid());
            offset += 3 * chunk.valid().len();
            let invalid = 3 * chunk.invalid().len();
            out.push_str(&text[offset..offset + invalid]);
            offset += invalid;
        }
    }
    out
}
