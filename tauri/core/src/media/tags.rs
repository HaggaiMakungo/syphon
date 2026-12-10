//! Audio tags: `MediaTags` in `DownloadSafety.cs`.

use super::{run, Lookup, Tool};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// `MediaTags.Clean`: no control or invisible formatting characters, at most 512.
pub(crate) fn clean_tag(text: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{180e}'
                | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
                | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}')
    };
    text.chars().filter(|c| !hidden(*c)).take(512).collect::<String>().trim().to_string()
}

/// `MediaTags.FromJson`: later keys win, as in C#.
pub(crate) fn tags_from_json(root: &Value) -> BTreeMap<String, String> {
    const KEYS: [(&str, &str); 8] = [("title", "title"), ("artist", "artist"), ("album", "album"), ("track_number", "track"), ("release_year", "date"), ("track", "track"), ("date", "date"), ("year", "date")];
    let mut tags = BTreeMap::new();
    for (from, to) in KEYS {
        let text = match root.get(from) {
            Some(Value::String(text)) => clean_tag(text),
            Some(Value::Number(number)) => number.to_string(),
            _ => continue,
        };
        if !text.is_empty() {
            tags.insert(to.to_string(), text);
        }
    }
    tags
}

/// Rewrites an MP3's tags, from `tags` or else its own cleaned ones. Tagging is a nicety: whatever
/// goes wrong, the file stays as it was.
pub async fn apply_tags(lookup: &Lookup, path: &Path, tags: Option<&BTreeMap<String, String>>, cancel: &CancellationToken) {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tags.mp3");
    let scratch = PathBuf::from(name);
    let _ = tokio::time::timeout(Duration::from_secs(30), retag(lookup, path, &scratch, tags, cancel)).await;
    let _ = std::fs::remove_file(&scratch);
}

async fn retag(lookup: &Lookup, path: &Path, scratch: &Path, tags: Option<&BTreeMap<String, String>>, cancel: &CancellationToken) -> Option<()> {
    let limit = Duration::from_secs(30);
    let file = path.to_string_lossy().into_owned();
    let tags = match tags.filter(|tags| !tags.is_empty()) {
        Some(tags) => tags.clone(),
        None => {
            let args = ["-v", "error", "-i", &file, "-show_entries", "format_tags", "-of", "json"].map(String::from);
            let json = run(&lookup.find(Tool::Ffprobe).ok()?, Tool::Ffprobe, &args, None, cancel, limit).await.ok()?;
            let root: Value = serde_json::from_str(&json).ok()?;
            tags_from_json(root.get("format")?.get("tags")?)
        }
    };
    if tags.is_empty() {
        return None;
    }
    // This task owns the scratch name, including leftovers after a crash.
    let _ = std::fs::remove_file(scratch);
    let mut args = ["-nostdin", "-hide_banner", "-n", "-i", &file, "-map", "0", "-map_metadata", "-1", "-c", "copy", "-id3v2_version", "3"].map(String::from).to_vec();
    for (key, value) in &tags {
        args.extend(["-metadata".to_string(), format!("{key}={}", clean_tag(value))]);
    }
    args.push(scratch.to_string_lossy().into_owned());
    run(&lookup.find(Tool::Ffmpeg).ok()?, Tool::Ffmpeg, &args, None, cancel, limit).await.ok()?;
    if std::fs::metadata(scratch).ok()?.len() == 0 {
        return None;
    }
    std::fs::rename(scratch, path).ok()
}
