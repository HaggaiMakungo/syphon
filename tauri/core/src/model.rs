//! Task records and settings. `Task` is the `snapshot` column the C# app reads and writes.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use std::path::PathBuf;
use std::time::Duration;
use syphon_engine::{Block, Segment, MAXIMUM_RATE, RATE_LIMIT_MESSAGE};
use uuid::Uuid;

/// Stored as a number, in the C# `DownloadState` order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Queued,
    Starting,
    Downloading,
    Pausing,
    Paused,
    RetryWaiting,
    Assembling,
    Publishing,
    Completed,
    Failed,
    Cancelled,
}

const STATES: [State; 11] = [
    State::Queued,
    State::Starting,
    State::Downloading,
    State::Pausing,
    State::Paused,
    State::RetryWaiting,
    State::Assembling,
    State::Publishing,
    State::Completed,
    State::Failed,
    State::Cancelled,
];

impl Serialize for State {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u8(*self as u8)
    }
}

impl<'de> Deserialize<'de> for State {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let number = u8::deserialize(d)?;
        STATES.get(number as usize).copied().ok_or_else(|| serde::de::Error::custom(format!("unknown download state {number}")))
    }
}

/// C# writes a whole double as `0`, not `0.0`.
fn csharp_double<S: Serializer>(value: &f64, s: S) -> Result<S::Ok, S::Error> {
    if value.fract() == 0.0 && value.abs() < 9e15 {
        s.serialize_i64(*value as i64)
    } else {
        s.serialize_f64(*value)
    }
}

fn csharp_optional_double<S: Serializer>(value: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) => csharp_double(value, s),
        None => s.serialize_none(),
    }
}

fn ready() -> String {
    "Ready to download.".into()
}

/// The part of a video to save, in seconds from its start.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct Clip {
    pub start: f64,
    pub end: f64,
}

impl Clip {
    /// Slightly under a second is let through, because times in tenths do not subtract exactly.
    pub fn is_valid(&self) -> bool {
        self.start.is_finite() && self.end.is_finite() && self.start >= 0.0 && self.end - self.start >= 0.999
    }

    pub fn length(&self) -> f64 {
        self.end - self.start
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct Task {
    pub id: Uuid,
    pub url: String,
    pub destination: PathBuf,
    pub part_path: PathBuf,
    #[serde(default)]
    pub state: State,
    #[serde(default)]
    pub received: u64,
    #[serde(default)]
    pub committed: u64,
    #[serde(default)]
    pub total: Option<u64>,
    #[serde(default, rename = "ETag")]
    pub etag: Option<String>,
    #[serde(default)]
    pub effective_url: Option<String>,
    #[serde(default)]
    pub blocks: Vec<Block>,
    #[serde(default)]
    pub segments: Vec<Segment>,
    /// Segments share the part file. Left out when false, so older records are written back unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub single_file: bool,
    #[serde(default)]
    pub connections: u32,
    #[serde(default)]
    pub single_connection: bool,
    #[serde(default)]
    pub speed_limit_bytes_per_second: u64,
    #[serde(default)]
    pub requires_browser_context: bool,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub queue_order: u64,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default, serialize_with = "csharp_double")]
    pub active_seconds: f64,
    #[serde(default)]
    pub has_timing: bool,
    #[serde(default)]
    pub browser_request_id: Option<Uuid>,
    #[serde(default)]
    pub media_format: Option<String>,
    #[serde(default)]
    pub video_stream: Option<i32>,
    #[serde(default)]
    pub audio_stream: Option<i32>,
    /// A height advertised by the player, matched to a stream when downloading.
    #[serde(default)]
    pub quality_height: Option<i32>,
    #[serde(default)]
    pub youtube_format: Option<String>,
    /// Left out for a whole video, so older records are written back unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<Clip>,
    /// Advisory only: never used for ranges, checkpoints or publication.
    #[serde(default)]
    pub estimated_total: Option<u64>,
    #[serde(default)]
    pub size_estimate_source: Option<String>,
    #[serde(default, serialize_with = "csharp_optional_double")]
    pub media_duration_seconds: Option<f64>,
    /// The inspection the browser's menu used; the C# app does not save it either.
    #[serde(skip)]
    pub media_inspection_id: Option<Uuid>,
    #[serde(default)]
    pub resolve_filename_from_response: bool,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub expected_sha256: Option<String>,
    #[serde(default)]
    pub server_sha256: Option<String>,
    #[serde(default)]
    pub publication_pending: bool,
    #[serde(default = "ready")]
    pub message: String,
    #[serde(default)]
    pub restart_required: bool,
    #[serde(default, serialize_with = "csharp_double")]
    pub bytes_per_second: f64,
    #[serde(default)]
    pub retry_count: u32,
    #[serde(default)]
    pub retry_at: Option<String>,
    #[serde(default)]
    pub diagnostic: Option<String>,
    #[serde(default)]
    pub failure_code: Option<String>,
    #[serde(default)]
    pub spotify_collection: Option<crate::music::SpotifyCollection>,
    #[serde(default)]
    pub youtube_playlist: Option<crate::music::YoutubePlaylistDownload>,
    /// The person chose this upload for the Spotify track, so its length is not checked.
    #[serde(default)]
    pub approved_spotify_version: bool,
    #[serde(default)]
    pub spotify_track: Option<crate::music::SpotifyTrack>,
    /// Where this download goes once verified, when it replaces a file.
    #[serde(default)]
    pub replacement_target: Option<PathBuf>,
    /// Where the replaced file is kept.
    #[serde(default)]
    pub replacement_backup: Option<PathBuf>,
    /// The replaced file as it was when confirmed: its SHA-256, or `metadata:length:ticks`.
    #[serde(default)]
    pub replacement_expected_sha256: Option<String>,
    #[serde(default)]
    pub replacement_old_task_id: Option<Uuid>,
    /// Fields this port does not model; kept as they were.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Task {
    /// Whether finishing will write the file a second time, joining separate segment files.
    pub fn needs_second_copy(&self) -> bool {
        !self.single_file && !self.segments.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueSchedule {
    pub enabled: bool,
    pub start_minute: u16,
    pub stop_minute: u16,
}

impl Default for QueueSchedule {
    fn default() -> Self {
        Self { enabled: false, start_minute: 0, stop_minute: 360 }
    }
}

impl QueueSchedule {
    pub fn validate(&self) -> Result<(), String> {
        if self.start_minute > 1439 || self.stop_minute > 1439 || self.enabled && self.start_minute == self.stop_minute {
            return Err("Choose different start and stop times within the day.".into());
        }
        Ok(())
    }

    pub fn is_open(&self, minute_of_day: u16) -> bool {
        if !self.enabled {
            return true;
        }
        let (start, stop, now) = (self.start_minute, self.stop_minute, minute_of_day);
        if start < stop {
            now >= start && now < stop
        } else {
            now >= start || now < stop
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferOptions {
    pub mark_of_the_web_enabled: bool,
    pub media_metadata_enabled: bool,
    pub adaptive_connections_enabled: bool,
    pub disk_space_protection_enabled: bool,
    pub connect_timeout: Duration,
    pub header_timeout: Duration,
    pub body_idle_timeout: Duration,
    pub maximum_redirects: u32,
    pub maximum_concurrent_downloads: u32,
    pub maximum_connections_per_file: u32,
    pub maximum_connections_per_origin: u32,
    pub segmentation_threshold: u64,
    pub maximum_retries: u32,
    pub global_bytes_per_second: u64,
    pub schedule: Option<QueueSchedule>,
    pub retry_base_delay: Duration,
    pub retry_maximum_delay: Duration,
    pub maximum_server_retry_delay: Duration,
}

impl Default for TransferOptions {
    fn default() -> Self {
        Self {
            mark_of_the_web_enabled: true,
            media_metadata_enabled: true,
            adaptive_connections_enabled: true,
            disk_space_protection_enabled: true,
            connect_timeout: Duration::from_secs(10),
            header_timeout: Duration::from_secs(20),
            body_idle_timeout: Duration::from_secs(30),
            maximum_redirects: 10,
            maximum_concurrent_downloads: 2,
            maximum_connections_per_file: 4,
            maximum_connections_per_origin: 4,
            segmentation_threshold: 16 * 1024 * 1024,
            maximum_retries: 5,
            global_bytes_per_second: 0,
            schedule: None,
            retry_base_delay: Duration::from_secs(1),
            retry_maximum_delay: Duration::from_secs(30),
            maximum_server_retry_delay: Duration::from_secs(300),
        }
    }
}

impl TransferOptions {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(schedule) = &self.schedule {
            schedule.validate()?;
        }
        // Same bounds as BandwidthLimiter.ValidateRate.
        let rate = self.global_bytes_per_second;
        if rate != 0 && !(1024..=MAXIMUM_RATE).contains(&rate) {
            return Err(RATE_LIMIT_MESSAGE.into());
        }
        if self.connect_timeout.is_zero() || self.header_timeout.is_zero() || self.body_idle_timeout.is_zero() {
            return Err("Timeouts must be positive.".into());
        }
        if self.maximum_redirects > 20
            || !(1..=16).contains(&self.maximum_connections_per_file)
            || !(1..=16).contains(&self.maximum_connections_per_origin)
            || self.segmentation_threshold < 65536
            || !(1..=8).contains(&self.maximum_concurrent_downloads)
            || self.maximum_retries > 10
            || self.retry_base_delay.is_zero()
            || self.retry_maximum_delay < self.retry_base_delay
            || self.retry_maximum_delay > Duration::from_secs(300)
            || self.maximum_server_retry_delay.is_zero()
            || self.maximum_server_retry_delay > Duration::from_secs(3600)
        {
            return Err("Choose valid queue and retry limits.".into());
        }
        Ok(())
    }
}
