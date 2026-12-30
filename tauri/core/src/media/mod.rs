//! Video and audio, ported from the media half of `Syphon.Engine`.

mod cookies;
mod pages;
mod pictures;
mod playlists;
mod streams;
mod tags;
mod tools;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use cookies::CookieFile;
pub use pages::*;
pub use pictures::*;
pub use playlists::*;
pub(crate) use pages::{common_arguments, is_youtube_video, PLAYLIST_1080};
pub use streams::*;
pub use tags::apply_tags;
pub(crate) use tags::{clean_tag, tags_from_json};
pub use tools::{run, Classifier, Lookup, MediaError, Tool};

/// One offered quality. Serialised as the C# app writes it for the extension's menu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaChoice {
    pub video_stream: i32,
    pub audio_stream: Option<i32>,
    pub width: i32,
    pub height: i32,
    pub codec: String,
    pub bitrate: Option<i64>,
    pub youtube_format: Option<String>,
    pub quality_height: Option<i32>,
    pub estimated_bytes: Option<i64>,
    pub resolve_at_download: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaCaption {
    pub label: String,
    pub note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    pub qualities: Vec<MediaChoice>,
    pub has_audio: bool,
    pub duration: Option<f64>,
    pub message: String,
    pub title: Option<String>,
    pub captions: Option<Vec<MediaCaption>>,
    pub tags: Option<BTreeMap<String, String>>,
    /// Every eligible format: the menu groups equivalents, download validation needs them all.
    #[serde(skip)]
    pub available_video_formats: Option<Vec<String>>,
}
