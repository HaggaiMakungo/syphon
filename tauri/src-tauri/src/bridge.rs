//! The page's protocol (the one the C# helper spoke) on top of the coordinator.
//!   in : {"id":1,"cmd":"list|add|pause|resume|remove|retry|confirm", ...}
//!   out: {"id":1,"ok":true,"result":...} | {"id":1,"ok":false,"error":"..."}
//! and, unasked: confirm (a browser download to allow), dismiss, notice.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use syphon_coordinator::{BoxFuture, Coordinator, Desktop, Offer, Receiver, Task, TransferOptions};
use tokio::sync::oneshot;
use url::Url;
use uuid::Uuid;

type Pending = BTreeMap<u64, (Offer, oneshot::Sender<bool>)>;

/// Browser downloads waiting for the person's yes or no, and the way to the window.
pub struct Offers {
    pending: Mutex<(u64, Pending)>,
    /// Sends one message to the page.
    emit: Box<dyn Fn(String) + Send + Sync>,
    /// Brings the window forward.
    front: Box<dyn Fn() + Send + Sync>,
}

impl Offers {
    pub fn new(emit: impl Fn(String) + Send + Sync + 'static, front: impl Fn() + Send + Sync + 'static) -> Self {
        Self { pending: Mutex::default(), emit: Box::new(emit), front: Box::new(front) }
    }

    fn pending(&self) -> MutexGuard<'_, (u64, Pending)> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn send(&self, message: Value) {
        (self.emit)(message.to_string());
    }

    fn ask(&self, id: u64, offer: &Offer) {
        self.send(json!({ "event": "confirm", "offer": id, "name": offer.name, "host": offer.host }));
    }

    fn answer(&self, id: u64, accept: bool) -> Result<(), String> {
        let (_, waiting) = self.pending().1.remove(&id).ok_or("That request is no longer waiting.")?;
        let _ = waiting.send(accept);
        Ok(())
    }

    /// For a page that was not listening yet when an offer was made, in a window that may not have
    /// existed to come forward.
    fn repeat(&self) {
        let waiting: Vec<(u64, Offer)> = self.pending().1.iter().map(|(id, (offer, _))| (*id, offer.clone())).collect();
        if !waiting.is_empty() {
            (self.front)();
        }
        for (id, offer) in waiting {
            self.ask(id, &offer);
        }
    }
}

/// Takes the sheet down when the request stops waiting for it: timed out, or the app is closing.
struct Waiting<'a>(&'a Offers, u64);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if self.0.pending().1.remove(&self.1).is_some() {
            self.0.send(json!({ "event": "dismiss", "offer": self.1 }));
        }
    }
}

impl Desktop for Offers {
    fn activate(&self) {
        (self.front)();
    }

    fn confirm(&self, offer: Offer) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let (answer, answered) = oneshot::channel();
            let id = {
                let mut pending = self.pending();
                pending.0 += 1;
                let id = pending.0;
                pending.1.insert(id, (offer.clone(), answer));
                id
            };
            let _sheet = Waiting(self, id);
            (self.front)();
            self.ask(id, &offer);
            answered.await.unwrap_or(false)
        })
    }
}

pub struct Engine {
    /// The reason, when the download folder could not be opened.
    coordinator: Result<Coordinator, String>,
    downloads: PathBuf,
    offers: Arc<Offers>,
    /// Something the person should know, such as browser handoff being off.
    pub notice: Option<String>,
}

impl Engine {
    pub async fn open(store: &Path, downloads: PathBuf, offers: Arc<Offers>) -> Self {
        let coordinator = Coordinator::open(store, TransferOptions::default()).await.map_err(|e| e.to_string());
        Self { coordinator, downloads, offers, notice: None }
    }

    /// What answers the browser's requests.
    pub fn receiver(&self) -> Receiver {
        Receiver::new(self.coordinator.clone(), self.downloads.clone(), self.offers.clone())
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
        match message["cmd"].as_str() {
            Some("confirm") => {
                self.offers.answer(message["offer"].as_u64().unwrap_or_default(), message["accept"] == true)?;
                return Ok(Value::Null);
            }
            // The page asks for the list once it is listening.
            Some("list") => {
                if let Some(notice) = &self.notice {
                    self.offers.send(json!({ "event": "notice", "message": notice }));
                }
                self.offers.repeat();
            }
            _ => {}
        }
        let coordinator = self.coordinator()?;
        let task = || message["task"].as_str().and_then(|t| Uuid::parse_str(t).ok()).ok_or_else(|| "That download is no longer in the list.".to_string());
        Ok(match message["cmd"].as_str() {
            Some("list") => self.rows(),
            Some("add") => {
                let url = message["url"].as_str().and_then(|u| Url::parse(u.trim()).ok()).ok_or("Paste a full link.")?;
                let id = coordinator.add_link(url.as_str(), &self.downloads, message["name"].as_str())?.id;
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
        "estimatedTotal": task.estimated_total,
        "bytesPerSecond": task.bytes_per_second,
        "message": task.message,
        "failure": task.failure_code,
        "destination": task.destination,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use syphon_coordinator::{Coordinator, State, TransferOptions};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("syphon-app-{name}-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("downloads")).unwrap();
        dir
    }

    async fn engine(dir: &Path) -> Engine {
        Engine::open(&dir.join("store"), dir.join("downloads"), page().0).await
    }

    /// What the page would receive.
    type Seen = Arc<Mutex<Vec<Value>>>;

    fn page() -> (Arc<Offers>, Seen) {
        let (offers, seen, _) = window();
        (offers, seen)
    }

    /// Also counts the times the window is brought forward.
    fn window() -> (Arc<Offers>, Seen, Arc<AtomicUsize>) {
        let (seen, fronts) = (Seen::default(), Arc::new(AtomicUsize::new(0)));
        let (log, count) = (seen.clone(), fronts.clone());
        let offers = Offers::new(move |line| log.lock().unwrap().push(serde_json::from_str(&line).unwrap()), move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        (Arc::new(offers), seen, fronts)
    }

    fn offer() -> Offer {
        Offer { name: "<b>.zip".into(), host: "example.com".into() }
    }

    /// A confirm sheet that has been asked for and not yet answered.
    async fn asked(offers: &Arc<Offers>, seen: &Seen) -> (tokio::task::JoinHandle<bool>, u64) {
        let before = seen.lock().unwrap().len();
        let waiting = {
            let offers = offers.clone();
            tokio::spawn(async move { offers.confirm(offer()).await })
        };
        while seen.lock().unwrap().len() == before {
            tokio::task::yield_now().await;
        }
        let id = seen.lock().unwrap()[before]["offer"].as_u64().unwrap();
        (waiting, id)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_answer_to_an_offer_arrives_once() {
        let (offers, seen) = page();
        let e = Engine::open(&temp("confirm").join("store"), temp("confirm-files"), offers.clone()).await;
        for accept in [true, false] {
            let (waiting, id) = asked(&offers, &seen).await;
            assert_eq!(seen.lock().unwrap().last().unwrap(), &json!({"event":"confirm","offer":id,"name":"<b>.zip","host":"example.com"}));
            let answer = json!({"id":1,"cmd":"confirm","offer":id,"accept":accept}).to_string();
            assert_eq!(send(&e, &answer).await, json!({"id":1,"ok":true,"result":null}));
            assert_eq!(waiting.await.unwrap(), accept);
            assert_eq!(send(&e, &answer).await["ok"], false);
        }
        assert_eq!(send(&e, r#"{"cmd":"confirm","offer":99,"accept":true}"#).await["ok"], false);
        // An answered offer is not dismissed as well.
        assert!(seen.lock().unwrap().iter().all(|m| m["event"] == "confirm"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_page_that_loads_late_is_told_what_is_waiting() {
        let (offers, seen) = page();
        let mut e = Engine::open(&temp("late").join("store"), temp("late-files"), offers.clone()).await;
        e.notice = Some("Browser handoff is off: no.".into());
        let (_waiting, id) = asked(&offers, &seen).await;
        seen.lock().unwrap().clear();
        send(&e, r#"{"cmd":"list"}"#).await;
        assert_eq!(*seen.lock().unwrap(), [json!({"event":"notice","message":"Browser handoff is off: no."}), json!({"event":"confirm","offer":id,"name":"<b>.zip","host":"example.com"})]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_window_that_opens_after_an_offer_comes_forward() {
        let (offers, seen, fronts) = window();
        let e = Engine::open(&temp("cold").join("store"), temp("cold-files"), offers.clone()).await;
        // Before the window exists: nothing to bring forward yet.
        let (_waiting, _) = asked(&offers, &seen).await;
        let before = fronts.load(Ordering::SeqCst);
        send(&e, r#"{"cmd":"list"}"#).await;
        assert_eq!(fronts.load(Ordering::SeqCst), before + 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_list_with_nothing_waiting_leaves_the_window_alone() {
        let (offers, _, fronts) = window();
        let e = Engine::open(&temp("idle").join("store"), temp("idle-files"), offers).await;
        send(&e, r#"{"cmd":"list"}"#).await;
        assert_eq!(fronts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_request_that_gives_up_closes_its_sheet() {
        let (offers, seen) = page();
        let (waiting, id) = asked(&offers, &seen).await;
        waiting.abort();
        let _ = waiting.await;
        assert_eq!(seen.lock().unwrap().last().unwrap(), &json!({"event":"dismiss","offer":id}));
        let e = Engine::open(&temp("gone").join("store"), temp("gone-files"), offers).await;
        assert_eq!(send(&e, &json!({"cmd":"confirm","offer":id,"accept":true}).to_string()).await["ok"], false);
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

    #[test]
    fn a_media_row_without_a_total_carries_the_estimate() {
        let task: Task = serde_json::from_value(json!({
            "Id": Uuid::new_v4(), "Url": "http://127.0.0.1:9/talk.mp4", "Destination": "talk.mp3", "PartPath": ".talk.part",
            "State": 2, "Received": 500, "MediaFormat": "mp3", "EstimatedTotal": 2000
        }))
        .unwrap();
        let row = row(&task);
        assert_eq!((&row["total"], &row["estimatedTotal"]), (&Value::Null, &json!(2000)));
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
        assert_eq!(keys, ["bytesPerSecond", "destination", "estimatedTotal", "failure", "id", "message", "name", "received", "state", "total", "url"]);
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
