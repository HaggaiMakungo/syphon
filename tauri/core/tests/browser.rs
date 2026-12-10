use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use syphon_coordinator::*;
use syphon_engine::testserver::{start, Behavior, Server};
use syphon_host::{BrowserReply, BrowserRequest};
use uuid::Uuid;

const MB: u64 = 1024 * 1024;
const NEEDS_CURRENT: &str = "This download needs the current Syphon app for now.";

#[derive(Default)]
struct Window {
    accept: bool,
    activations: Mutex<u32>,
    offers: Mutex<Vec<Offer>>,
}
impl Desktop for Window {
    fn activate(&self) {
        *self.activations.lock().unwrap() += 1;
    }
    fn confirm(&self, offer: Offer) -> BoxFuture<'_, bool> {
        self.offers.lock().unwrap().push(offer);
        Box::pin(async move { self.accept })
    }
}

struct App {
    dir: PathBuf,
    coordinator: Coordinator,
    window: Arc<Window>,
    receiver: Receiver,
    server: Server,
}

async fn app(accept: bool) -> App {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("browser-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    let coordinator = Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap();
    let window = Arc::new(Window { accept, ..Window::default() });
    let receiver = Receiver::new(Ok(coordinator.clone()), dir.join("in"), window.clone());
    let server = start(Behavior::new(MB), 0).await;
    App { dir, coordinator, window, receiver, server }
}

fn request(action: &str, extra: Value) -> BrowserRequest {
    let mut message = json!({ "version": 1, "action": action, "requestId": Uuid::new_v4() });
    for (key, value) in extra.as_object().unwrap() {
        message[key] = value.clone();
    }
    serde_json::from_value(message).unwrap()
}

impl App {
    fn download(&self, extra: Value) -> BrowserRequest {
        let mut request = request("download", extra);
        request.url.get_or_insert_with(|| self.server.url());
        request
    }

    async fn send(&self, request: &BrowserRequest) -> BrowserReply {
        let reply = self.receiver.handle(request.clone()).await;
        assert_eq!((reply.version, reply.request_id), (1, request.request_id));
        reply
    }

    fn folder(&self) -> PathBuf {
        self.dir.join("in")
    }
}

fn said(reply: &BrowserReply) -> (&str, &str) {
    (&reply.status, &reply.message)
}

fn cookie(domain: &str) -> Value {
    json!({ "name": "session", "value": "abc", "domain": domain })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ping_and_activate_are_ready() {
    let a = app(true).await;
    assert_eq!(said(&a.send(&request("ping", json!({}))).await), ("ready", "Syphon is ready."));
    assert_eq!(*a.window.activations.lock().unwrap(), 0);
    assert_eq!(said(&a.send(&request("activate", json!({}))).await), ("ready", "Syphon is ready."));
    assert_eq!(*a.window.activations.lock().unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_is_accepted_and_its_status_follows_it() {
    let a = app(true).await;
    let download = a.download(json!({ "suggestedFilename": "chosen.bin" }));
    let status = BrowserRequest { action: "status".into(), url: None, suggested_filename: None, ..download.clone() };
    assert_eq!(said(&a.send(&status).await), ("not_found", "No download was accepted for this request."));

    let reply = a.send(&download).await;
    assert_eq!(said(&reply), ("accepted", "Added to Syphon."));
    assert_eq!(reply.task_state.as_deref(), Some("Queued"));
    let id = reply.task_id.unwrap();
    a.coordinator.wait_idle(id).await;
    assert!(a.folder().join("chosen.bin").exists());

    for again in [&status, &download] {
        let reply = a.send(again).await;
        assert_eq!((said(&reply), reply.task_id, reply.task_state.as_deref()), (("accepted", "Added to Syphon."), Some(id), Some("Completed")));
    }
    a.coordinator.remove(id, false).await.unwrap();
    let reply = a.send(&status).await;
    assert_eq!((said(&reply), reply.task_id, reply.task_state.as_deref()), (("removed", "The download was removed."), Some(id), None));
    assert!(a.window.offers.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_suggested_name_is_made_safe() {
    let a = app(true).await;
    let reply = a.send(&a.download(json!({ "suggestedFilename": "CON" }))).await;
    assert_eq!(a.coordinator.get(reply.task_id.unwrap()).unwrap().destination, a.folder().join("_CON"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn options_wait_for_the_person() {
    let declined = app(false).await;
    let request = declined.download(json!({ "showOptions": true, "title": "Notes" }));
    assert_eq!(said(&declined.send(&request).await), ("cancelled", "Download cancelled."));
    assert!(declined.coordinator.tasks().is_empty());
    assert_eq!(*declined.window.offers.lock().unwrap(), [Offer { name: "Notes.bin".into(), host: "127.0.0.1".into() }]);

    let accepted = app(true).await;
    let request = accepted.download(json!({ "showOptions": true, "suggestedFilename": "pick.bin" }));
    let first = accepted.send(&request).await;
    assert_eq!((first.status.as_str(), accepted.coordinator.tasks().len()), ("accepted", 1));
    // A repeat of an accepted request never asks again.
    assert_eq!(accepted.send(&request).await.task_id, first.task_id);
    assert_eq!(*accepted.window.offers.lock().unwrap(), [Offer { name: "pick.bin".into(), host: "127.0.0.1".into() }]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_cannot_be_accepted_is_rejected_without_asking() {
    let a = app(true).await;
    let url = a.server.url();
    for (case, message) in [
        (a.download(json!({ "url": "file:///c:/x" })), "Syphon this supports HTTP and HTTPS links without embedded credentials."),
        (a.download(json!({ "context": { "url": url, "cookies": [cookie("other.example")] } })), "Invalid browser download context."),
        (a.download(json!({ "format": "mp3", "showOptions": true })), NEEDS_CURRENT),
        (a.download(json!({ "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "showOptions": true })), NEEDS_CURRENT),
        (request("media-inspect", json!({ "url": url })), NEEDS_CURRENT),
    ] {
        assert_eq!(said(&a.send(&case).await), ("rejected", message), "{case:?}");
    }
    assert!(a.coordinator.tasks().is_empty() && a.window.offers.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeat_with_sign_in_signs_the_task_in() {
    let a = app(true).await;
    let download = a.download(json!({}));
    let id = a.send(&download).await.task_id.unwrap();
    let signed = |url: &str| BrowserRequest {
        url: Some(url.into()),
        context: serde_json::from_value(json!({ "url": url, "cookies": [cookie("127.0.0.1")] })).unwrap(),
        ..download.clone()
    };
    assert_eq!(a.send(&signed(&a.server.url())).await.task_id, Some(id));
    assert!(a.coordinator.get(id).unwrap().requires_browser_context);
    let other = format!("http://{}/other", a.server.addr);
    assert_eq!(said(&a.send(&signed(&other)).await), ("rejected", "This request ID already belongs to a different link."));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_engine_that_cannot_save_says_so() {
    let a = app(true).await;
    a.coordinator.close().await;
    let reply = a.send(&a.download(json!({}))).await;
    assert_eq!(said(&reply), ("unavailable", "Syphon could not save this request. Retry the same request from the extension."));

    let closed = Receiver::new(Err("Another copy of Syphon is using this folder.".into()), Path::new("x").into(), a.window.clone());
    let reply = closed.handle(request("ping", json!({}))).await;
    assert_eq!(said(&reply), ("unavailable", "Another copy of Syphon is using this folder."));
}
