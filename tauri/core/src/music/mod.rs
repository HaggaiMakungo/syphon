//! Spotify tracks and collections, ported from `MusicMatching.cs` and the group records of `StoredDownload.cs`.
//! The records keep the C# names; like C#, an unset member is written as `null`.

mod artwork;
mod matching;
mod spotify;

use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// How far an upload's length may differ from the Spotify track.
pub const DURATION_TOLERANCE_SECONDS: f64 = 5.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SpotifyTrack {
    pub title: String,
    pub artist: String,
    pub duration_ms: i32,
    pub artwork: String,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub album_artist: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub track_number: Option<String>,
    #[serde(default)]
    pub disc_number: Option<String>,
    #[serde(default)]
    pub spotify_url: Option<String>,
    #[serde(default)]
    pub primary_artist: Option<String>,
    #[serde(default)]
    pub explicit: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SpotifyCollection {
    pub id: Uuid,
    pub name: String,
    pub track_count: i32,
    pub unmatched: Vec<String>,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub positions: Option<BTreeMap<String, i32>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct YoutubePlaylistDownload {
    pub id: Uuid,
    pub title: String,
    pub video_count: i32,
}

/// One row of an album's or playlist's track list.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumTrack {
    pub title: String,
    pub url: String,
    pub artist: String,
    pub duration_ms: i32,
    pub track_number: Option<String>,
    pub disc_number: Option<String>,
    pub explicit: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Album {
    pub title: String,
    pub tracks: Vec<AlbumTrack>,
    pub artwork: Option<String>,
    /// `album` or `playlist`.
    pub kind: String,
    pub artist: Option<String>,
    pub release_date: Option<String>,
}

/// A Spotify track and the upload chosen for it.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicMatch {
    pub track: SpotifyTrack,
    pub video: Url,
    pub video_title: String,
    pub video_seconds: f64,
}

/// `https://open.spotify.com/{kind}/{22 letters or digits}`, with an optional trailing slash.
fn is_spotify(url: &Url, kinds: &[&str]) -> bool {
    let plain = url.scheme() == "https" && url.port().is_none() && url.username().is_empty() && url.password().is_none();
    if !plain || url.host_str() != Some("open.spotify.com") {
        return false;
    }
    let path = url.path().strip_prefix('/').unwrap_or_default();
    let Some((kind, id)) = path.strip_suffix('/').unwrap_or(path).split_once('/') else { return false };
    kinds.contains(&kind) && id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub fn is_spotify_track(url: &Url) -> bool {
    is_spotify(url, &["track"])
}

pub fn is_spotify_collection(url: &Url) -> bool {
    is_spotify(url, &["album", "playlist"])
}

pub use artwork::embed;
pub use matching::*;
pub use spotify::Spotify;
