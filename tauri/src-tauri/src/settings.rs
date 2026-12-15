//! `settings.json`, with the C# app's names, defaults and limits (`AppPreferences`).

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use syphon_coordinator::TransferOptions;

const BAD_SPEED: &str = "Enter a non-negative whole number in KB/s (0 for unlimited).";
const MAX_SPEED_KIB: u64 = syphon_coordinator::MAXIMUM_RATE / 1024;
const CLOSE: [&str; 3] = ["ask", "tray", "quit"];

pub struct Settings {
    /// `None` for the usual downloads folder.
    pub save_folder: Option<PathBuf>,
    pub single: bool,
    pub connections: u32,
    pub concurrent: u32,
    /// In KB/s; 0 is unlimited.
    pub speed: u64,
    /// `existing`, `numbered`, `replace`, or empty to ask.
    pub duplicate: String,
    /// Minimising puts the window in the notification area.
    pub tray: bool,
    /// What closing the main window does: `ask`, `tray` or `quit`.
    pub close: String,
    /// A window pops up when a download finishes.
    pub completion: bool,
    /// Looks for a newer Syphon at startup and every 12 hours.
    pub updates: bool,
    /// The version the person chose not to be offered again.
    pub skipped: Option<String>,
}

fn read(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Changes one value and keeps the rest of the file.
pub fn write(path: &Path, key: &str, value: Value) -> Result<(), String> {
    let mut all = read(path);
    all.insert(key.into(), value);
    std::fs::write(path, Value::Object(all).to_string()).map_err(|e| format!("Settings could not be saved: {e}"))
}

/// Candidate `Settings` with `key` replaced by `value`, without writing the file.
pub fn with_entry(path: &Path, key: &str, value: &Value) -> Settings {
    let mut all = read(path);
    all.insert(key.into(), value.clone());
    Settings::from_map(&all)
}

impl Settings {
    fn from_map(all: &Map<String, Value>) -> Self {
        let number = |key: &str| all.get(key).and_then(Value::as_i64);
        Self {
            save_folder: all.get("SaveFolder").and_then(Value::as_str).filter(|f| !f.trim().is_empty()).map(PathBuf::from),
            single: all.get("PreferSingleConnection") == Some(&json!(true)),
            connections: number("MaximumConnectionsPerFile").unwrap_or(4).clamp(1, 16) as u32,
            concurrent: number("MaximumConcurrentDownloads").unwrap_or(2).clamp(1, 8) as u32,
            speed: number("GlobalSpeedLimitKiB").unwrap_or(0).clamp(0, MAX_SPEED_KIB as i64) as u64,
            duplicate: all.get("DuplicateAction").and_then(Value::as_str).filter(|d| ["existing", "numbered", "replace"].contains(d)).unwrap_or_default().into(),
            tray: all.get("MinimizeToTray") == Some(&json!(true)),
            // Before this was a choice of its own, closing followed the tray setting.
            close: all.get("CloseAction").and_then(Value::as_str).filter(|c| CLOSE.contains(c))
                .unwrap_or(if all.get("MinimizeToTray") == Some(&json!(true)) { "tray" } else { "ask" }).into(),
            completion: all.get("ShowCompletionDialogs") != Some(&json!(false)),
            updates: all.get("CheckForUpdates") != Some(&json!(false)),
            skipped: all.get("SkippedRelease").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(String::from),
        }
    }

    /// Anything missing or unreadable takes its default.
    pub fn load(path: &Path) -> Self {
        Self::from_map(&read(path))
    }

    pub fn options(&self) -> TransferOptions {
        TransferOptions {
            maximum_connections_per_file: self.connections,
            maximum_connections_per_origin: self.connections.max(4),
            maximum_concurrent_downloads: self.concurrent,
            global_bytes_per_second: self.speed * 1024,
            maximum_retries: 9,
            retry_maximum_delay: Duration::from_secs(15),
            ..TransferOptions::default()
        }
    }
}

/// The file's name and value for what the page sent, or why it cannot be saved.
pub fn entry(name: &str, value: &Value) -> Result<(&'static str, Value), String> {
    let whole = || value.as_i64().ok_or("That value is not a number.");
    Ok(match name {
        "single" => ("PreferSingleConnection", json!(value == &json!(true))),
        "completion" => ("ShowCompletionDialogs", json!(value == &json!(true))),
        "tray" => ("MinimizeToTray", json!(value == &json!(true))),
        "updates" => ("CheckForUpdates", json!(value == &json!(true))),
        "close" => ("CloseAction", json!(value.as_str().filter(|c| CLOSE.contains(c)).unwrap_or("ask"))),
        "connections" => ("MaximumConnectionsPerFile", json!(whole()?.clamp(1, 16))),
        "concurrent" => ("MaximumConcurrentDownloads", json!(whole()?.clamp(1, 8))),
        "speed" => {
            let typed = value.as_str().map(str::trim).unwrap_or_default();
            if typed.is_empty() || !typed.bytes().all(|b| b.is_ascii_digit()) {
                return Err(BAD_SPEED.into());
            }
            let speed: u64 = typed.parse().ok().filter(|&s| s <= MAX_SPEED_KIB).ok_or(syphon_coordinator::RATE_LIMIT_MESSAGE)?;
            ("GlobalSpeedLimitKiB", json!(speed))
        }
        "duplicate" => ("DuplicateAction", json!(value.as_str().filter(|d| ["existing", "numbered", "replace"].contains(d)).unwrap_or_default())),
        _ => return Err("Unknown setting.".into()),
    })
}
