use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use syphon_coordinator::media::{Lookup, Tool};
use syphon_coordinator::*;
use syphon_engine::testserver::{start, Behavior, Server};
use syphon_host::{BrowserReply, BrowserRequest};
use uuid::Uuid;

const MB: u64 = 1024 * 1024;
const CHOOSE: &str = "Choose what to download in Syphon.";

#[derive(Default)]
struct Window {
    accept: bool,
    activations: Mutex<u32>,
    offers: Mutex<Vec<Offer>>,
    /// The answer to the duplicate prompt; without one it is never answered.
    answer: Option<Resolution>,
    choice: Option<Resolution>,
    /// The numbered name each prompt offered.
    duplicates: Mutex<Vec<String>>,
    /// Links the window was asked to list.
    sheets: Mutex<Vec<String>>,
    folder: Option<PathBuf>,
    /// What the options window returns, when it is to return more than a yes.
    made: Option<Choice>,
}
impl Desktop for Window {
    fn choose(&self, offer: Offer) -> BoxFuture<'_, Option<Choice>> {
        self.offers.lock().unwrap().push(offer);
        Box::pin(async move { self.accept.then(|| self.made.clone().unwrap_or_default()) })
    }
    fn download_folder(&self) -> Option<PathBuf> {
        self.folder.clone()
    }
    fn activate(&self) {
        *self.activations.lock().unwrap() += 1;
    }
    fn sheet(&self, url: &str) {
        self.sheets.lock().unwrap().push(url.into());
    }
    fn confirm(&self, offer: Offer) -> BoxFuture<'_, bool> {
        self.offers.lock().unwrap().push(offer);
        Box::pin(async move { self.accept })
    }
    fn duplicate_choice(&self) -> Option<Resolution> {
        self.choice
    }
    fn duplicate(&self, offer: DuplicateOffer) -> BoxFuture<'_, Resolution> {
        self.duplicates.lock().unwrap().push(offer.numbered_name);
        Box::pin(async move {
            match self.answer {
                Some(answer) => answer,
                None => std::future::pending().await,
            }
        })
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
    app_choosing(accept, Resolution::SaveNumbered, None).await
}

/// An app whose window answers the duplicate prompt with `answer`, or already has a `choice`.
async fn app_choosing(accept: bool, answer: Resolution, choice: Option<Resolution>) -> App {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("browser-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    let coordinator = Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap();
    let window = Arc::new(Window { accept, answer: Some(answer), choice, ..Window::default() });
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
    assert!(a.folder().join("Misc").join("chosen.bin").exists());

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
    assert_eq!(a.coordinator.get(reply.task_id.unwrap()).unwrap().destination, a.folder().join("Misc").join("_CON"));
}

/// The offer for a plain file at the test server.
fn offered(app: &App, name: &str) -> Offer {
    Offer { name: name.into(), host: "127.0.0.1".into(), link: app.server.url().parse().unwrap(), media: false, format: None, quality: None, estimated_bytes: None }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_options_window_can_set_the_name_the_folder_and_the_queue() {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("options-{}", Uuid::new_v4().simple()));
    let mine = dir.join("mine");
    fs::create_dir_all(&mine).unwrap();
    let mut a = app(true).await;
    let window = Arc::new(Window { accept: true, answer: Some(Resolution::SaveNumbered), made: Some(Choice { name: Some("renamed.bin".into()), folder: Some(mine.clone()), paused: true }), ..Window::default() });
    a.receiver = Receiver::new(Ok(a.coordinator.clone()), a.dir.join("in"), window);
    let reply = a.send(&a.download(json!({ "showOptions": true, "suggestedFilename": "pick.bin" }))).await;
    let task = a.coordinator.get(reply.task_id.unwrap()).unwrap();
    // Their folder is used as it is, not sorted into a folder for the kind of file.
    assert_eq!(task.destination, mine.join("renamed.bin"));
    assert_eq!(task.state, State::Paused);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn options_wait_for_the_person() {
    let declined = app(false).await;
    let request = declined.download(json!({ "showOptions": true, "title": "Notes" }));
    assert_eq!(said(&declined.send(&request).await), ("cancelled", "Download cancelled."));
    assert!(declined.coordinator.tasks().is_empty());
    assert_eq!(*declined.window.offers.lock().unwrap(), [offered(&declined, "Notes.bin")]);

    let accepted = app(true).await;
    let request = accepted.download(json!({ "showOptions": true, "suggestedFilename": "pick.bin" }));
    let first = accepted.send(&request).await;
    assert_eq!((first.status.as_str(), accepted.coordinator.tasks().len()), ("accepted", 1));
    // A repeat of an accepted request never asks again.
    assert_eq!(accepted.send(&request).await.task_id, first.task_id);
    assert_eq!(*accepted.window.offers.lock().unwrap(), [offered(&accepted, "pick.bin")]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_cannot_be_accepted_is_rejected_without_asking() {
    let a = app(true).await;
    let url = a.server.url();
    for (case, message) in [
        (a.download(json!({ "url": "file:///c:/x" })), "Syphon this supports HTTP and HTTPS links without embedded credentials."),
        (a.download(json!({ "context": { "url": url, "cookies": [cookie("other.example")] } })), "Invalid browser download context."),
        // Nothing for the sheet to list, and nothing to save but a web page.
        (a.download(json!({ "url": "https://open.spotify.com/artist/abc" })), CHOOSE),
        (request("media-inspect", json!({ "url": "https://www.youtube.com/playlist?list=PL123" })), CHOOSE),
        (request("media-inspect", json!({ "url": "https://open.spotify.com/track/abc" })), CHOOSE),
    ] {
        assert_eq!(said(&a.send(&case).await), ("rejected", message), "{case:?}");
    }
    assert!(a.coordinator.tasks().is_empty() && a.window.offers.lock().unwrap().is_empty());
    assert!(a.window.sheets.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_collection_link_is_chosen_in_the_window() {
    let a = app(true).await;
    let links = [
        "https://open.spotify.com/album/4aawyAB9vmqN3uQ7FjRGTy",
        "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
        "https://www.youtube.com/playlist?list=PL123",
    ];
    for link in links {
        let reply = a.send(&a.download(json!({ "url": link, "showOptions": true, "format": "mp3" }))).await;
        assert_eq!((said(&reply), reply.task_id), (("rejected", CHOOSE), None));
    }
    assert_eq!(*a.window.sheets.lock().unwrap(), links);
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
async fn a_reused_request_id_without_sign_in_rejects_a_different_link_or_media_choice() {
    let a = app(true).await;
    let first = a.download(json!({ "format": "mp4", "qualityHeight": 720 }));
    let id = a.send(&first).await.task_id.unwrap();

    // Honest repeat (even with showOptions) keeps its receipt without asking again.
    let repeat = BrowserRequest { show_options: true, ..first.clone() };
    assert_eq!(a.send(&repeat).await.task_id, Some(id));
    assert!(a.window.offers.lock().unwrap().is_empty());

    // A status lookup has no link and keeps working.
    let status = BrowserRequest { action: "status".into(), url: None, format: None, quality_height: None, ..first.clone() };
    assert_eq!(a.send(&status).await.task_id, Some(id));

    // A different URL or different media choice under the same requestId is rejected.
    let other_url = BrowserRequest { url: Some(format!("http://{}/other", a.server.addr)), ..first.clone() };
    assert_eq!(said(&a.send(&other_url).await), ("rejected", "This request ID already belongs to a different link."));
    let other_media = BrowserRequest { format: Some("mp3".into()), quality_height: None, ..first };
    assert_eq!(said(&a.send(&other_media).await), ("rejected", "This request ID already belongs to a different link."));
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

fn ffmpeg(args: &[&str]) {
    let program = Lookup::from_environment().find(Tool::Ffmpeg).unwrap();
    let done = std::process::Command::new(program).args(["-v", "error", "-y"]).args(args).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
}

/// The app with a folder of media being served.
async fn media_app() -> App {
    let mut a = app(true).await;
    let site = a.dir.join("site");
    fs::create_dir_all(&site).unwrap();
    ffmpeg(&["-f", "lavfi", "-i", "testsrc=size=320x240:rate=25", "-f", "lavfi", "-i", "sine=frequency=440", "-t", "4", "-c:v", "mpeg4", "-c:a", "aac", site.join("talk.mp4").to_str().unwrap()]);
    fs::write(site.join("locked.m3u8"), "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n").unwrap();
    a.server = start(Behavior::folder(site), 0).await;
    a
}

const PAGE: &str = "https://youtu.be/dQw4w9WgXcQ";

/// Puts a stand-in yt-dlp and node beside the real FFmpeg and FFprobe.
fn fake_tools(a: &App) -> PathBuf {
    let dir = a.dir.join("tools");
    fs::create_dir_all(&dir).unwrap();
    for name in ["yt-dlp.exe", "node.exe"] {
        fs::copy(env!("CARGO_BIN_EXE_fake-media-tool"), dir.join(name)).unwrap();
    }
    let info = json!({ "title": "A talk", "duration": 10, "formats": [
        { "format_id": "137", "vcodec": "avc1", "acodec": "none", "ext": "mp4", "height": 1080, "width": 1920, "filesize": 5000 }] });
    let script = json!({ "stdout": info.to_string(), "download": { "write": { "ext": "mp4", "bytes": 3000 } } });
    fs::write(dir.join("fake.json"), script.to_string()).unwrap();
    a.coordinator.use_media_tools(Lookup { directory: Some(dir.clone()), ..Lookup::from_environment() });
    dir
}

/// How many times the fake was asked about a page rather than to download it.
fn inspections(tools: &Path) -> usize {
    let calls = fs::read_to_string(tools.join("calls.jsonl")).unwrap_or_default();
    calls.lines().filter(|l| l.contains("--skip-download")).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_media_menu_looks_up_a_file_and_refuses_a_protected_stream() {
    let a = media_app().await;
    let url = |name: &str| format!("http://{}/{name}", a.server.addr);
    let reply = a.send(&request("media-inspect", json!({ "url": url("talk.mp4") }))).await;
    assert_eq!(said(&reply), ("ready", "Detected streams. Login sessions and protected playback are not transferred."));
    let media = reply.media.unwrap();
    assert_eq!((media["qualities"].as_array().unwrap().len(), media["hasAudio"].as_bool()), (1, Some(true)), "{media}");
    assert!((media["duration"].as_f64().unwrap() - 4.0).abs() < 0.5, "{media}");

    let reply = a.send(&request("media-inspect", json!({ "url": url("locked.m3u8") }))).await;
    assert_eq!(reply.status, "rejected");
    assert!(reply.message.starts_with("Encrypted or protected HLS is not supported."), "{}", reply.message);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_video_page_is_looked_up_once_and_then_downloaded() {
    let a = app(true).await;
    let tools = fake_tools(&a);
    let look = request("media-inspect", json!({ "url": PAGE }));
    let reply = a.send(&look).await;
    assert_eq!(reply.status, "ready", "{}", reply.message);
    assert_eq!(reply.media.unwrap()["qualities"][0]["youtubeFormat"], "137");

    let download = a.download(json!({ "url": PAGE, "format": "mp4", "youtubeFormat": "137", "inspectionId": look.request_id, "title": "A talk", "showOptions": true }));
    let reply = a.send(&download).await;
    assert_eq!(said(&reply), ("accepted", "Added to Syphon."));
    let id = reply.task_id.unwrap();
    a.coordinator.wait_idle(id).await;
    let t = a.coordinator.get(id).unwrap();
    assert_eq!((t.state, &t.destination), (State::Completed, &a.folder().join("A talk.mp4")), "{t:?}");
    assert_eq!(a.window.offers.lock().unwrap()[0].name, "A talk.mp4");
    assert_eq!(inspections(&tools), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn thirty_two_qualities_fit_in_one_reply() {
    let a = media_app().await;
    let file = a.dir.join("site").join("many.mp4");
    let mut args = vec!["-f", "lavfi", "-i", "testsrc=size=320x240:rate=5", "-t", "1"];
    for _ in 0..32 {
        args.extend(["-map", "0:v"]);
    }
    args.extend(["-c:v", "mpeg4", file.to_str().unwrap()]);
    ffmpeg(&args);
    let reply = a.send(&request("media-inspect", json!({ "url": format!("http://{}/many.mp4", a.server.addr) }))).await;
    assert_eq!(reply.media.as_ref().unwrap()["qualities"].as_array().unwrap().len(), 32);
    syphon_host::write_frame(&mut Vec::new(), &reply).unwrap();
}

const PROMPT_TIMED_OUT: &str = "Duplicate prompt timed out. Retry from the extension or Syphon.";

/// Downloads the test file once, so the next request for it is a duplicate.
async fn once(a: &App) -> Uuid {
    let id = a.send(&a.download(json!({}))).await.task_id.unwrap();
    a.coordinator.wait_idle(id).await;
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeated_link_asks_and_does_what_was_chosen() {
    let a = app_choosing(true, Resolution::UseExisting, None).await;
    let first = once(&a).await;
    let reply = a.send(&a.download(json!({}))).await;
    assert_eq!((reply.status.as_str(), reply.task_id, a.coordinator.tasks().len()), ("accepted", Some(first), 1));
    assert_eq!(*a.window.duplicates.lock().unwrap(), ["file (2).bin"]);

    let a = app_choosing(true, Resolution::SaveNumbered, None).await;
    once(&a).await;
    let second = once(&a).await;
    assert_eq!(a.coordinator.get(second).unwrap().destination, a.folder().join("Misc").join("file (2).bin"));

    let a = app_choosing(true, Resolution::Replace, None).await;
    let first = once(&a).await;
    let second = once(&a).await;
    let new = a.coordinator.get(second).unwrap();
    assert_eq!((new.destination, new.message.as_str()), (a.folder().join("Misc").join("file.bin"), "Download complete. Replaced the previous file."));
    assert!(a.coordinator.get(first).unwrap().destination.to_string_lossy().contains("(replaced "));

    let a = app_choosing(true, Resolution::Cancel, None).await;
    once(&a).await;
    assert_eq!(said(&a.send(&a.download(json!({}))).await), ("cancelled", "Download cancelled."));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_remembered_choice_asks_nothing() {
    let a = app_choosing(true, Resolution::Cancel, Some(Resolution::SaveNumbered)).await;
    once(&a).await;
    once(&a).await;
    assert_eq!(a.coordinator.tasks().len(), 2);
    assert!(a.window.duplicates.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_link_sent_twice_at_once_is_one_download() {
    for _ in 0..20 {
        let a = Arc::new(app_choosing(true, Resolution::UseExisting, None).await);
        let sending = |request: BrowserRequest| {
            let a = a.clone();
            tokio::spawn(async move { a.send(&request).await })
        };
        let (one, two) = (sending(a.download(json!({}))), sending(a.download(json!({}))));
        let (one, two) = (one.await.unwrap(), two.await.unwrap());
        assert_eq!((one.status.as_str(), two.status.as_str(), one.task_id), ("accepted", "accepted", two.task_id));
        assert_eq!((a.coordinator.tasks().len(), a.window.duplicates.lock().unwrap().len()), (1, 1));

        // One request repeated at once is the same request, and nothing is asked.
        let a = Arc::new(app_choosing(true, Resolution::Cancel, None).await);
        let sending = |request: BrowserRequest| {
            let a = a.clone();
            tokio::spawn(async move { a.send(&request).await })
        };
        let request = a.download(json!({}));
        let (one, two) = (sending(request.clone()), sending(request));
        let (one, two) = (one.await.unwrap(), two.await.unwrap());
        assert_eq!((one.status.as_str(), two.status.as_str(), one.task_id), ("accepted", "accepted", two.task_id));
        assert!(a.window.duplicates.lock().unwrap().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unanswered_prompt_times_out() {
    let mut a = app_choosing(true, Resolution::Cancel, None).await;
    once(&a).await;
    let window = Arc::new(Window { accept: true, ..Window::default() });
    a.receiver = Receiver::new(Ok(a.coordinator.clone()), a.folder(), window).prompt_limit(Duration::from_millis(100));
    assert_eq!(said(&a.send(&a.download(json!({}))).await), ("cancelled", PROMPT_TIMED_OUT));
    assert_eq!(a.coordinator.tasks().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_browser_download_goes_to_the_folder_the_window_names() {
    let mut a = app(true).await;
    let chosen = a.dir.join("chosen");
    a.window = Arc::new(Window { accept: true, folder: Some(chosen.clone()), ..Window::default() });
    a.receiver = Receiver::new(Ok(a.coordinator.clone()), a.dir.join("in"), a.window.clone());
    let reply = a.send(&a.download(json!({ "suggestedFilename": "moved.bin" }))).await;
    a.coordinator.wait_idle(reply.task_id.unwrap()).await;
    assert!(chosen.join("Misc").join("moved.bin").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clip_is_offered_under_its_own_name() {
    let a = app(true).await;
    let clip = request("clip", json!({ "url": format!("http://{}/talk.mp4", a.server.addr), "format": "mp4", "title": "A talk", "clipStart": 21, "clipEnd": 51.5, "showOptions": true, "quality": "1080p" }));
    let reply = a.send(&clip).await;
    assert_eq!(reply.status, "accepted", "{}", reply.message);
    assert_eq!(a.window.offers.lock().unwrap()[0].name, "A talk (clip 0.21-0.51.5).mp4");
    assert_eq!(a.coordinator.get(reply.task_id.unwrap()).unwrap().clip, Some(Clip { start: 21.0, end: 51.5 }));
    assert_eq!(a.send(&clip).await.task_id, reply.task_id);
    let other = BrowserRequest { clip_start: Some(30.0), ..clip };
    assert_eq!(a.send(&other).await.status, "rejected");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_request_is_accepted_once() {
    let a = app(true).await;
    let link = format!("http://{}/cat-cats.webp", a.server.addr);
    let picture = request("gif", json!({ "url": link, "format": "gif", "showOptions": true }));
    let first = a.send(&picture).await;
    assert_eq!(first.status, "accepted", "{first:?}");
    let task = a.coordinator.get(first.task_id.unwrap()).unwrap();
    assert_eq!((&task.url, task.extra.get("Picture")), (&link, Some(&Value::Bool(true))));
    assert_eq!(a.send(&picture).await.task_id, first.task_id);
    let offers = a.window.offers.lock().unwrap();
    assert_eq!((offers.len(), offers[0].name.as_str(), offers[0].media), (1, "cat-cats.gif", true));
    drop(offers);
    a.coordinator.pause(task.id, false).await;
}
