//! One-time read-only migration from the C# desktop app's data files.
//!
//! Reads `%LOCALAPPDATA%\Syphon\tasks.db` and `download-preferences.json` into
//! `<data>/store/tasks.db` and `<data>/settings.json` on first run, without ever
//! modifying or locking the original C# files.

use serde_json::{json, Map, Value};
use std::path::Path;
use syphon_coordinator::Store;

/// Migrates C# store and preferences inside `data` if Tauri equivalents do not yet exist.
/// Returns an optional non-fatal notice if an import could not run cleanly.
pub fn from_csharp(data: &Path) -> Option<String> {
    let mut notices = Vec::new();
    if let Err(e) = Store::import_legacy(&data.join("tasks.db"), &data.join("store")) {
        notices.push(format!("Previous download history could not be imported: {e}"));
    }
    if let Err(e) = import_preferences(&data.join("download-preferences.json"), &data.join("settings.json")) {
        notices.push(format!("Previous settings could not be imported: {e}"));
    }
    (!notices.is_empty()).then(|| notices.join(" "))
}

/// Maps `download-preferences.json` into `settings.json` if `settings.json` does not exist yet.
fn import_preferences(legacy: &Path, target: &Path) -> Result<bool, String> {
    if target.exists() || !legacy.is_file() {
        return Ok(false);
    }
    let text = std::fs::read_to_string(legacy).map_err(|e| format!("{e}"))?;
    let source: Map<String, Value> = serde_json::from_str(&text).map_err(|e| format!("{e}"))?;
    let mut out = Map::new();

    if let Some(folder) = source.get("Folder").and_then(Value::as_str).map(str::trim).filter(|f| !f.is_empty()) {
        out.insert("SaveFolder".into(), json!(folder));
    }
    if let Some(single) = source.get("DefaultSingleConnection").and_then(Value::as_bool) {
        out.insert("PreferSingleConnection".into(), json!(single));
    }
    if let Some(transfer) = source.get("Transfer").and_then(Value::as_object) {
        if let Some(conns) = transfer.get("MaximumConnectionsPerFile").and_then(Value::as_i64) {
            out.insert("MaximumConnectionsPerFile".into(), json!(conns.clamp(1, 16)));
        }
        if let Some(conc) = transfer.get("MaximumConcurrentDownloads").and_then(Value::as_i64) {
            out.insert("MaximumConcurrentDownloads".into(), json!(conc.clamp(1, 8)));
        }
        if let Some(bps) = transfer.get("GlobalBytesPerSecond").and_then(Value::as_i64).filter(|&b| b >= 0) {
            out.insert("GlobalSpeedLimitKiB".into(), json!((bps / 1024).clamp(0, (syphon_coordinator::MAXIMUM_RATE / 1024) as i64)));
        }
    }
    if let Some(dup) = source.get("DuplicateChoice").and_then(Value::as_str) {
        if ["existing", "numbered", "replace"].contains(&dup) {
            out.insert("DuplicateAction".into(), json!(dup));
        }
    }
    let close_to_tray = source.get("CloseToTray").and_then(Value::as_bool);
    let min_to_tray = source.get("MinimizeToTray").and_then(Value::as_bool);
    if close_to_tray.is_some() || min_to_tray.is_some() {
        let tray = close_to_tray.unwrap_or(false) || min_to_tray.unwrap_or(false);
        out.insert("MinimizeToTray".into(), json!(tray));
    }
    if let Some(notify) = source.get("CompletionNotifications").and_then(Value::as_bool) {
        out.insert("ShowCompletionDialogs".into(), json!(notify));
    }

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{e}"))?;
    }
    let tmp = target.with_extension("json.tmp");
    std::fs::write(&tmp, Value::Object(out).to_string()).map_err(|e| format!("{e}"))?;
    std::fs::rename(&tmp, target).map_err(|e| format!("{e}"))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use std::path::PathBuf;
    use syphon_coordinator::{State, Task};
    use uuid::Uuid;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("syphon-app-tests").join(format!("migrate-{name}-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_task(name: &str) -> Task {
        let mut task: Task = serde_json::from_value(json!({
            "Id": Uuid::new_v4(),
            "Url": format!("https://example.com/{name}"),
            "Destination": format!("C:\\Downloads\\{name}"),
            "PartPath": format!("C:\\Downloads\\{name}.part"),
        }))
        .unwrap();
        task.state = State::Completed;
        task
    }

    #[test]
    fn imports_csharp_database_and_preferences_without_modifying_sources() {
        let dir = temp("full");
        // Seed a schema v9 tasks.db directly in `dir` as C# places it.
        let seed_dir = temp("seed");
        let task = sample_task("archive.zip");
        let request_id = Uuid::new_v4();
        let mut with_receipt = task.clone();
        with_receipt.browser_request_id = Some(request_id);
        {
            let store = Store::open(&seed_dir).unwrap();
            store.save(&with_receipt).unwrap();
        }
        std::fs::copy(seed_dir.join("tasks.db"), dir.join("tasks.db")).unwrap();
        for suffix in ["-wal", "-shm"] {
            let src = PathBuf::from(format!("{}{}", seed_dir.join("tasks.db").display(), suffix));
            if src.is_file() {
                let dst = PathBuf::from(format!("{}{}", dir.join("tasks.db").display(), suffix));
                std::fs::copy(&src, &dst).unwrap();
            }
        }

        let prefs_path = dir.join("download-preferences.json");
        let prefs_json = json!({
            "Folder": "C:\\Users\\Test\\CustomDownloads",
            "DefaultSingleConnection": true,
            "CloseToTray": false,
            "MinimizeToTray": true,
            "CompletionNotifications": false,
            "DuplicateChoice": "numbered",
            "Transfer": {
                "MaximumConnectionsPerFile": 6,
                "MaximumConcurrentDownloads": 3,
                "GlobalBytesPerSecond": 524288
            }
        });
        std::fs::write(&prefs_path, prefs_json.to_string()).unwrap();

        let original_db = std::fs::read(dir.join("tasks.db")).unwrap();
        let original_prefs = std::fs::read(&prefs_path).unwrap();

        assert!(from_csharp(&dir).is_none());

        // Original C# files must remain byte-for-byte untouched.
        assert_eq!(std::fs::read(dir.join("tasks.db")).unwrap(), original_db);
        assert_eq!(std::fs::read(&prefs_path).unwrap(), original_prefs);

        // Migrated store opens cleanly and retains tasks and browser receipts.
        let migrated_store = Store::open(&dir.join("store")).unwrap();
        let loaded = migrated_store.load().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, with_receipt.id);
        assert_eq!(loaded[0].url, "https://example.com/archive.zip");
        assert_eq!(migrated_store.find_browser_request(request_id).unwrap().unwrap().0, with_receipt.id);

        // Migrated settings load cleanly with mapped values.
        let settings = Settings::load(&dir.join("settings.json"));
        assert_eq!(settings.save_folder, Some(PathBuf::from("C:\\Users\\Test\\CustomDownloads")));
        assert!(settings.single);
        assert_eq!(settings.connections, 6);
        assert_eq!(settings.concurrent, 3);
        assert_eq!(settings.speed, 512);
        assert_eq!(settings.duplicate, "numbered");
        assert!(settings.tray);
        assert!(!settings.completion);

        // Idempotent on subsequent launches: changing Tauri settings is preserved.
        drop(migrated_store);
        crate::settings::write(&dir.join("settings.json"), "MaximumConcurrentDownloads", json!(5)).unwrap();
        assert!(from_csharp(&dir).is_none());
        assert_eq!(Settings::load(&dir.join("settings.json")).concurrent, 5);
    }

    #[test]
    fn ask_duplicate_choice_and_empty_folder_are_not_written_as_overrides() {
        let dir = temp("defaults");
        std::fs::write(
            dir.join("download-preferences.json"),
            json!({
                "Folder": "   ",
                "DuplicateChoice": "ask",
                "CloseToTray": false,
                "MinimizeToTray": false,
                "CompletionNotifications": true
            })
            .to_string(),
        )
        .unwrap();

        assert!(from_csharp(&dir).is_none());
        let settings = Settings::load(&dir.join("settings.json"));
        assert_eq!(settings.save_folder, None);
        assert_eq!(settings.duplicate, "");
        assert!(!settings.tray);
        assert!(settings.completion);
    }

    #[test]
    fn migrated_speed_limit_above_1_gib_is_clamped() {
        let dir = temp("speed-clamp");
        std::fs::write(
            dir.join("download-preferences.json"),
            json!({ "Transfer": { "GlobalBytesPerSecond": 2_000_000i64 * 1024 } }).to_string(),
        )
        .unwrap();
        assert!(from_csharp(&dir).is_none());
        assert_eq!(Settings::load(&dir.join("settings.json")).speed, 1_048_576);
    }
}
