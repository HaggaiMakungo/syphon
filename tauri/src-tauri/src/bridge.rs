//! The page's protocol (the one the C# helper spoke) on top of the coordinator.
//!   in : {"id":1,"cmd":"list|add|pause|resume|remove|retry", ...}
//!   out: {"id":1,"ok":true,"result":...} | {"id":1,"ok":false,"error":"..."}

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use syphon_coordinator::{Coordinator, Task, TransferOptions};
use url::Url;
use uuid::Uuid;

pub struct Engine {
    /// The reason, when the download folder could not be opened.
    coordinator: Result<Coordinator, String>,
    downloads: PathBuf,
}

impl Engine {
    pub async fn open(store: &Path, downloads: PathBuf) -> Self {
        let coordinator = Coordinator::open(store, TransferOptions::default()).await.map_err(|e| e.to_string());
        Self { coordinator, downloads }
    }

    fn coordinator(&self) -> Result<&Coordinator, String> {
        self.coordinator.as_ref().map_err(Clone::clone)
    }

    /// The list the page shows.
    pub fn rows(&self) -> Value {
        self.coordinator().map_or_else(|_| json!([]), |c| c.tasks().iter().map(row).collect())
    }

    /// Answers one message from the page.
    pub async fn handle(&self, line: &str) -> String {
        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(error) => return json!({ "id": null, "ok": false, "error": error.to_string() }).to_string(),
        };
        match self.act(&message).await {
            Ok(result) => json!({ "id": message["id"], "ok": true, "result": result }),
            Err(error) => json!({ "id": message["id"], "ok": false, "error": error }),
        }
        .to_string()
    }

    async fn act(&self, message: &Value) -> Result<Value, String> {
        let coordinator = self.coordinator()?;
        let task = || message["task"].as_str().and_then(|t| Uuid::parse_str(t).ok()).ok_or_else(|| "That download is no longer in the list.".to_string());
        Ok(match message["cmd"].as_str() {
            Some("list") => self.rows(),
            Some("add") => {
                let url = message["url"].as_str().and_then(|u| Url::parse(u.trim()).ok()).ok_or("Paste a full link.")?;
                let destination = free_path(&self.downloads, &name_for(&url, message["name"].as_str()));
                let id = coordinator.add(url.as_str(), &destination, false)?.id;
                coordinator.resume(id)?;
                coordinator.get(id).as_ref().map(row).unwrap_or_default()
            }
            Some("pause") => {
                coordinator.pause(task()?, false).await;
                Value::Null
            }
            Some("resume") => {
                coordinator.resume(task()?)?;
                Value::Null
            }
            Some("retry") => coordinator.retry_failed(task()?)?.into(),
            Some("remove") => {
                coordinator.remove(task()?, false).await?;
                Value::Null
            }
            _ => return Err("Unknown command.".into()),
        })
    }

    /// Saves progress and releases the database.
    pub async fn close(&self) {
        if let Ok(coordinator) = self.coordinator() {
            coordinator.close().await;
        }
    }
}

fn row(task: &Task) -> Value {
    json!({
        "id": task.id,
        "name": task.destination.file_name().map(|n| n.to_string_lossy()),
        "url": task.url,
        "state": format!("{:?}", task.state),
        "received": task.received,
        "total": task.total,
        "bytesPerSecond": task.bytes_per_second,
        "message": task.message,
        "failure": task.failure_code,
        "destination": task.destination,
    })
}

/// A filename from the given name or the link's last segment, never a path.
fn name_for(url: &Url, given: Option<&str>) -> String {
    let text = match given.filter(|g| !g.trim().is_empty()) {
        Some(given) => given.to_string(),
        None => percent_decode(url.path().trim_end_matches('/').rsplit('/').next().unwrap_or_default()),
    };
    // Decoding can bring separators back, so split after it.
    let tail = text.rsplit(['/', '\\']).next().unwrap_or_default();
    let name: String = tail.chars().map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c }).collect();
    let name = name.trim().trim_end_matches(['.', ' ']);
    if name.is_empty() { "download.bin".into() } else { name.into() }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        decoded.push(escaped.unwrap_or(bytes[i]));
        i += if escaped.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// `name`, or `name (2)` and so on while a file is already there.
fn free_path(folder: &Path, name: &str) -> PathBuf {
    let given = Path::new(name);
    let stem = given.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let extension = given.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut path = folder.join(name);
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{stem} ({n}){extension}"));
        n += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use syphon_coordinator::{Coordinator, State, TransferOptions};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("syphon-app-{name}-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("downloads")).unwrap();
        dir
    }

    async fn engine(dir: &Path) -> Engine {
        Engine::open(&dir.join("store"), dir.join("downloads")).await
    }

    async fn send(engine: &Engine, line: &str) -> Value {
        serde_json::from_str(&engine.handle(line).await).unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn replies_match_the_sidecar_protocol() {
        let dir = temp("protocol");
        let e = engine(&dir).await;
        assert_eq!(send(&e, r#"{"id":1,"cmd":"list"}"#).await, json!({"id":1,"ok":true,"result":[]}));
        assert_eq!(send(&e, r#"{"id":2,"cmd":"nonsense"}"#).await, json!({"id":2,"ok":false,"error":"Unknown command."}));
        assert_eq!(send(&e, r#"{"id":3,"cmd":"add","url":"not a link"}"#).await, json!({"id":3,"ok":false,"error":"Paste a full link."}));
        assert_eq!(send(&e, "{").await["ok"], false);
        // The page's own messages carry no id.
        assert_eq!(send(&e, r#"{"cmd":"list"}"#).await["id"], Value::Null);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_download_is_added_listed_paused_resumed_and_removed() {
        let dir = temp("flow");
        let e = engine(&dir).await;
        let mut behavior = syphon_engine::testserver::Behavior::new(4 * 1024 * 1024);
        behavior.chunk_delay = Some(std::time::Duration::from_millis(20));
        let server = syphon_engine::testserver::start(behavior, 0).await;

        let added = send(&e, &json!({"id":1,"cmd":"add","url":server.url()}).to_string()).await;
        assert_eq!(added["ok"], true, "{added}");
        let mut keys: Vec<&String> = added["result"].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["bytesPerSecond", "destination", "failure", "id", "message", "name", "received", "state", "total", "url"]);
        assert_eq!(added["result"]["name"], "file.bin");
        let task = added["result"]["id"].as_str().unwrap().to_string();

        let act = |cmd: &str| json!({"id":2,"cmd":cmd,"task":task}).to_string();
        assert_eq!(send(&e, &act("pause")).await, json!({"id":2,"ok":true,"result":null}));
        assert_eq!(e.rows()[0]["state"], "Paused");
        assert_eq!(send(&e, &act("retry")).await["result"], false);
        assert_eq!(send(&e, &act("resume")).await["ok"], true);
        let id = Uuid::parse_str(&task).unwrap();
        e.coordinator().unwrap().wait_idle(id).await;
        assert_eq!(e.coordinator().unwrap().get(id).unwrap().state, State::Completed);
        assert_eq!(e.rows()[0]["state"], "Completed");
        assert_eq!(e.rows()[0]["total"], 4 * 1024 * 1024);

        // The same name again does not touch the finished file.
        let again = send(&e, &json!({"cmd":"add","url":server.url()}).to_string()).await;
        assert_eq!(again["result"]["name"], "file (2).bin");

        assert_eq!(send(&e, &act("remove")).await["ok"], true);
        assert_eq!(e.rows().as_array().unwrap().len(), 1);
        assert!(dir.join("downloads").join("file.bin").exists());
        e.close().await;
    }

    #[test]
    fn a_link_cannot_name_a_file_outside_the_downloads_folder() {
        let name = |url: &str| name_for(&reqwest_url(url), None);
        assert_eq!(name("http://h/a%20b.zip"), "a b.zip");
        assert_eq!(name("http://h/..%5C..%5Cevil.exe"), "evil.exe");
        assert_eq!(name("http://h/..%2F..%2Fevil.exe"), "evil.exe");
        assert_eq!(name("http://h/c%3Aevil%3F.txt"), "c_evil_.txt");
        assert_eq!(name("http://h/"), "download.bin");
        assert_eq!(name("http://h/%2E%2E%5C"), "download.bin");
        assert_eq!(name_for(&reqwest_url("http://h/x"), Some(r"..\given.bin")), "given.bin");
    }

    fn reqwest_url(url: &str) -> Url {
        Url::parse(url).unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_folder_held_by_another_syphon_is_reported_to_the_page() {
        let dir = temp("held");
        let held = Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap();
        let e = engine(&dir).await;
        let reply = send(&e, r#"{"cmd":"list"}"#).await;
        assert_eq!(reply["ok"], false);
        assert!(!reply["error"].as_str().unwrap().is_empty());
        held.close().await;
    }
}
