//! YouTube playlists: `InspectPlaylistAsync` of `YoutubeTools.cs`.

use super::pages::common_arguments;
use super::{run, Lookup, Tool};
use reqwest::Url;
use serde_json::Value;
use std::time::Duration;
use syphon_engine::validate_url;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistVideo {
    pub position: usize,
    pub title: String,
    /// Unset for a private, deleted or members-only entry.
    pub video_id: Option<String>,
    pub duration: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Playlist {
    pub title: String,
    pub videos: Vec<PlaylistVideo>,
}

pub async fn inspect_playlist(lookup: &Lookup, url: &Url, cancel: &CancellationToken) -> Result<Playlist, String> {
    inspect_playlist_within(lookup, url, Duration::from_secs(60), cancel).await
}

pub async fn inspect_playlist_within(lookup: &Lookup, url: &Url, limit: Duration, cancel: &CancellationToken) -> Result<Playlist, String> {
    validate_url(url.as_str()).map_err(|e| e.message)?;
    let youtube = matches!(url.host_str(), Some("youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com"));
    if url.port().is_some() || !youtube || url.path() != "/playlist" {
        return Err("Enter a YouTube playlist link.".into());
    }
    let ids: Vec<&str> = url.query().unwrap_or_default().split('&').filter_map(|part| part.strip_prefix("list=")).collect();
    let id = match ids.as_slice() {
        [id] if (2..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') => *id,
        _ => return Err("Enter a YouTube playlist link with a valid playlist ID.".into()),
    };

    let ytdlp = lookup.find(Tool::YtDlp)?;
    let node = lookup.find(Tool::Node)?;
    let mut args = common_arguments(url, &node);
    args.retain(|arg| arg != "--no-playlist");
    if let Some(at) = args.iter().position(|arg| arg == "--use-extractors") {
        args[at + 1] = "youtube:tab,youtube".into();
    }
    args.extend(["--yes-playlist", "--flat-playlist", "--dump-single-json", "--"].map(String::from));
    args.push(format!("https://www.youtube.com/playlist?list={id}"));
    let json = run(&ytdlp, Tool::YtDlp, &args, None, cancel, limit).await.map_err(|error| match error.category.as_str() {
        "timeout" => "Playlist discovery timed out.".into(),
        _ => error.message,
    })?;
    parse(json.trim())
}

fn parse(json: &str) -> Result<Playlist, String> {
    let root: Value = serde_json::from_str(json).map_err(|_| "YouTube did not return a readable playlist.")?;
    let entries = root["entries"].as_array().ok_or("YouTube did not return playlist entries.")?;
    let text = |value: &Value, key: &str| value[key].as_str().unwrap_or_default().to_string();
    let capped = |value: String| value.chars().take(500).collect::<String>();
    let videos = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let (title, id) = (text(entry, "title"), text(entry, "id"));
            let unavailable = id.len() != 11
                || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                || matches!(text(entry, "availability").as_str(), "private" | "premium_only" | "subscriber_only" | "needs_auth")
                || matches!(title.as_str(), "[Private video]" | "[Deleted video]");
            PlaylistVideo {
                position: index + 1,
                title: if title.is_empty() { "Unavailable video".into() } else { capped(title) },
                video_id: (!unavailable).then_some(id),
                duration: entry["duration"].as_f64().filter(|d| d.is_finite() && *d > 0.0),
            }
        })
        .collect();
    let name = text(&root, "title");
    Ok(Playlist { title: if name.is_empty() { "YouTube playlist".into() } else { capped(name) }, videos })
}
