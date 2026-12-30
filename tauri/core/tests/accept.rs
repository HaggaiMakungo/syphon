use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use syphon_coordinator::*;
use syphon_engine::testserver::{expected_sha256, start, Behavior, Server};
use uuid::Uuid;

const MB: u64 = 1024 * 1024;
const SIGN_IN_AGAIN: &str = "Open the original page and use Syphon This to refresh browser sign-in before resuming.";
const PAGE: &str = "The site returned a web page instead of the file. Send a fresh direct link from your browser.";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("accept-{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

async fn open(dir: &Path) -> Coordinator {
    Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap()
}

async fn serve(total: u64, change: impl FnOnce(&mut Behavior)) -> Server {
    let mut behavior = Behavior::new(total);
    change(&mut behavior);
    start(behavior, 0).await
}

fn download(dir: &Path, url: &str) -> BrowserDownload {
    BrowserDownload { request_id: Uuid::new_v4(), url: url.into(), folder: dir.join("in"), filename: None, title: None, source_page: None, context: None, ..Default::default() }
}

fn sign_in(url: &str) -> RequestContext {
    let cookie = Cookie { name: "session".into(), value: "topsecretvalue".into(), domain: "127.0.0.1".into(), path: "/".into(), secure: false, host_only: true, expires: None };
    RequestContext { url: url.into(), referrer: None, user_agent: None, cookies: vec![cookie] }
}

fn signed(dir: &Path, url: &str) -> BrowserDownload {
    BrowserDownload { context: Some(sign_in(url)), ..download(dir, url) }
}

async fn finish(c: &Coordinator, id: Uuid) -> Task {
    c.wait_idle(id).await;
    c.get(id).unwrap()
}

fn files(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).map(|entries| entries.map(|e| e.unwrap().path()).collect()).unwrap_or_default()
}

/// No file the store keeps may hold any of the cookie.
fn assert_not_saved(store: &Path) {
    let all = files(store);
    assert!(!all.is_empty());
    for file in all {
        let Ok(bytes) = fs::read(&file) else { continue };
        assert!(!bytes.windows(9).any(|w| w == b"topsecret"), "{file:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn one_request_makes_one_task_however_often_it_arrives() {
    let d = temp("once");
    let c = open(&d).await;
    let server = serve(MB, |_| {}).await;
    let request = download(&d, &server.url());
    let calls: Vec<_> = (0..8)
        .map(|_| {
            let (c, request) = (c.clone(), request.clone());
            tokio::task::spawn_blocking(move || c.accept(request).unwrap().task_id)
        })
        .collect();
    let mut ids = Vec::new();
    for call in calls {
        ids.push(call.await.unwrap());
    }
    ids.dedup();
    assert_eq!((ids.len(), c.tasks().len()), (1, 1));
    let task = finish(&c, ids[0]).await;
    assert_eq!((task.state, task.browser_request_id), (State::Completed, Some(request.request_id)), "{task:?}");
    assert_eq!(files(&d.join("in")), [d.join("in").join("file.bin")]);
    c.close().await;

    let c = open(&d).await;
    let again = c.accept(request.clone()).unwrap();
    assert_eq!((again.task_id, again.task.unwrap().state), (ids[0], State::Completed));
    assert_eq!(c.browser_status(request.request_id).unwrap().unwrap().task_id, ids[0]);
    assert!(c.browser_status(Uuid::new_v4()).unwrap().is_none());
    let other = BrowserDownload { url: format!("http://{}/other", server.addr), ..request.clone() };
    assert_eq!(c.accept(other).unwrap_err(), AcceptError::Rejected("This request ID already belongs to a different link.".into()));

    c.remove(ids[0], true).await.unwrap();
    let removed = c.accept(request.clone()).unwrap();
    assert_eq!((removed.task_id, removed.task.is_none()), (ids[0], true));
    assert!(c.browser_status(request.request_id).unwrap().unwrap().task.is_none());
    assert!(c.tasks().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_name_page_and_title_are_taken_from_the_request() {
    let d = temp("names");
    let c = open(&d).await;
    let server = serve(MB, |b| b.disposition = Some("attachment; filename=served.bin".into())).await;
    let chosen = BrowserDownload { filename: Some("chosen.bin".into()), source_page: Some("https://example.com/page".into()), ..download(&d, &server.url()) };
    let task = finish(&c, c.accept(chosen).unwrap().task_id).await;
    assert_eq!((task.state, &task.destination), (State::Completed, &d.join("in").join("chosen.bin")), "{task:?}");
    assert_eq!(task.extra["SourcePage"], "https://example.com/page");
    // A title only names the file until the server answers.
    let titled = BrowserDownload { title: Some("My notes".into()), ..download(&d, &server.url()) };
    let task = finish(&c, c.accept(titled).unwrap().task_id).await;
    assert_eq!(task.destination, d.join("in").join("served.bin"), "{task:?}");

    let rejected = |request: BrowserDownload| match c.accept(request) {
        Err(AcceptError::Rejected(message)) => message,
        other => panic!("{other:?}"),
    };
    assert!(rejected(BrowserDownload { filename: Some("..\\x".into()), ..download(&d, &server.url()) }).starts_with("Choose a filename"));
    assert_eq!(rejected(BrowserDownload { source_page: Some("file:///c:/x".into()), ..download(&d, &server.url()) }), "Invalid original download page.");
    assert_eq!(rejected(BrowserDownload { request_id: Uuid::nil(), ..download(&d, &server.url()) }), "Invalid browser request.");
    assert_eq!(rejected(download(&d, "https://www.youtube.com/playlist?list=PL1")), "This download needs the current Syphon app for now.");
    assert_eq!(c.tasks().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn closing_is_reported_as_unavailable_not_refused() {
    let d = temp("closing");
    let c = open(&d).await;
    c.close().await;
    assert!(matches!(c.accept(download(&d, "http://127.0.0.1:9/a")), Err(AcceptError::Unavailable(_))));
    assert!(matches!(c.browser_status(Uuid::new_v4()), Err(AcceptError::Unavailable(_))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_signed_in_download_continues_after_signing_in_again() {
    let d = temp("again");
    let total = 8 * MB;
    let server = serve(total, |b| b.chunk_delay = Some(Duration::from_millis(15))).await;
    let c = open(&d).await;
    let id = c.accept(signed(&d, &server.url())).unwrap().task_id;
    for _ in 0..500 {
        if c.get(id).unwrap().committed > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    c.close().await;
    assert_not_saved(&d.join("store"));

    let c = open(&d).await;
    let paused = c.get(id).unwrap();
    assert!(paused.requires_browser_context && paused.committed > 0 && paused.committed < total, "{paused:?}");
    assert_eq!(c.resume(id).unwrap_err(), SIGN_IN_AGAIN);
    c.resume_all().unwrap();
    assert_eq!(c.get(id).unwrap().state, State::Paused);

    let (before, asked) = (server.served.load(std::sync::atomic::Ordering::SeqCst), server.heads.lock().unwrap().len());
    let again = c.accept(signed(&d, &server.url())).unwrap();
    assert_eq!(again.task_id, id);
    assert_eq!(again.task.unwrap().message, "Browser sign-in refreshed. Ready to resume.");
    let task = finish(&c, id).await;
    assert_eq!((task.state, c.tasks().len()), (State::Completed, 1), "{task:?}");
    assert_eq!(task.sha256.as_deref(), Some(expected_sha256(total).as_str()));
    // The saved bytes were not fetched again (the server may count a chunk or two sent as we paused).
    assert!(server.served.load(std::sync::atomic::Ordering::SeqCst) - before <= total - paused.committed + 512 * 1024);
    for head in &server.heads.lock().unwrap()[asked..] {
        assert!(head.contains("cookie: session=topsecretvalue"), "{head}");
    }
    c.close().await;
    assert_not_saved(&d.join("store"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repeating_a_request_signs_the_same_task_in_again() {
    let d = temp("replay");
    let server = serve(8 * MB, |b| b.chunk_delay = Some(Duration::from_millis(10))).await;
    let c = open(&d).await;
    let request = signed(&d, &server.url());
    let id = c.accept(request.clone()).unwrap().task_id;
    c.close().await;
    let c = open(&d).await;
    assert_eq!(c.accept(request).unwrap().task_id, id);
    c.resume(id).unwrap();
    assert_eq!(finish(&c, id).await.state, State::Completed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_web_page_instead_of_the_file_fails_plain_downloads() {
    let d = temp("page");
    let c = open(&d).await;
    for kind in ["text/html; charset=utf-8", "application/xhtml+xml"] {
        let server = serve(MB, |b| b.content_type = Some(kind.into())).await;
        for id in [
            c.accept(signed(&d, &server.url())).unwrap().task_id,
            c.add_link(&server.url(), &d.join("in"), None).map(|t| {
                c.resume(t.id).unwrap();
                t.id
            }).unwrap(),
        ] {
            let task = finish(&c, id).await;
            assert_eq!((task.state, task.message.as_str()), (State::Failed, PAGE), "{task:?}");
            assert_eq!(task.failure_code.as_deref(), Some("account-required"));
            assert!(!task.destination.exists() && !task.part_path.exists());
            assert!(c.retry_failed(id).unwrap_err().starts_with("The source needs permission"));
        }
    }
    // Saved on purpose (.html, .htm, .xhtml) or offered as an attachment: all fine.
    let page = serve(MB, |b| b.content_type = Some("text/html".into())).await;
    let attached = serve(MB, |b| {
        b.content_type = Some("text/html".into());
        b.disposition = Some("attachment".into());
    })
    .await;
    for request in [
        signed(&d, &format!("http://{}/saved.html", page.addr)),
        download(&d, &format!("http://{}/saved.htm", page.addr)),
        download(&d, &format!("http://{}/saved.xhtml", page.addr)),
        signed(&d, &attached.url()),
        download(&d, &attached.url()),
    ] {
        let task = finish(&c, c.accept(request).unwrap().task_id).await;
        assert_eq!(task.state, State::Completed, "{task:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_web_page_the_server_names_as_a_file_is_the_file() {
    let d = temp("named-page");
    let c = open(&d).await;
    let named = |name: &'static str| serve(MB, move |b| {
        b.content_type = Some("text/html".into());
        b.disposition = Some(format!("inline; filename={name}"));
    });
    let report = named("report.html").await;
    let link = format!("http://{}/export?id=5", report.addr);
    let pasted = c.add_link(&link, &d.join("in"), None).unwrap().id;
    c.resume(pasted).unwrap();
    for id in [pasted, c.accept(signed(&d, &link)).unwrap().task_id] {
        let task = finish(&c, id).await;
        assert_eq!((task.state, task.destination.file_name().unwrap().to_str()), (State::Completed, Some("report.html")), "{task:?}");
    }
    // Asked for by another name, or named as something a page is not: still not the file.
    let chosen = c.add_link(&link, &d.join("in"), Some("setup.exe")).unwrap().id;
    let other = named("setup.exe").await;
    let wrong = c.add_link(&format!("http://{}/get", other.addr), &d.join("in"), None).unwrap().id;
    for id in [chosen, wrong] {
        c.resume(id).unwrap();
        let task = finish(&c, id).await;
        assert_eq!((task.state, task.message.as_str()), (State::Failed, PAGE), "{task:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn media_requests_are_checked_named_and_remembered_with_their_options() {
    let d = temp("media");
    let c = open(&d).await;
    let server = serve(MB, |_| {}).await;
    let base = server.url().replace("file.bin", "talk.mp4");
    let media = |format: &str| BrowserDownload { format: Some(format.into()), ..download(&d, &base) };

    let request = media("mp3");
    let task = c.accept(request.clone()).unwrap().task.unwrap();
    assert_eq!((task.media_format.as_deref(), task.destination.file_name().unwrap().to_str()), (Some("mp3"), Some("talk.mp3")));
    assert!(!task.resolve_filename_from_response);
    finish(&c, task.id).await;
    assert_eq!(c.accept(request.clone()).unwrap().task_id, task.id);
    let other = BrowserDownload { format: Some("wav".into()), ..request };
    assert_eq!(c.accept(other).unwrap_err(), AcceptError::Rejected("This request ID already belongs to a different link.".into()));

    let streamed = BrowserDownload { video_stream: Some(2), audio_stream: Some(3), title: Some("A talk".into()), ..media("mp4") };
    let task = c.accept(streamed).unwrap().task.unwrap();
    assert_eq!((task.video_stream, task.audio_stream, task.destination.file_name().unwrap().to_str()), (Some(2), Some(3), Some("A talk.mp4")));
    finish(&c, task.id).await;
    let inspection = Uuid::new_v4();
    let task = c.accept(BrowserDownload { inspection_id: Some(inspection), quality_height: Some(720), ..media("mp4") }).unwrap().task.unwrap();
    assert_eq!((task.quality_height, task.media_inspection_id), (Some(720), Some(inspection)));
    finish(&c, task.id).await;

    let rejected = |request: BrowserDownload| match c.accept(request) {
        Err(AcceptError::Rejected(message)) => message,
        other => panic!("{other:?}"),
    };
    const SELECTION: &str = "Invalid media selection.";
    assert_eq!(rejected(BrowserDownload { audio_stream: Some(1), ..download(&d, &base) }), SELECTION);
    assert_eq!(rejected(media("exe")), SELECTION);
    assert_eq!(rejected(BrowserDownload { video_stream: Some(256), ..media("mp4") }), SELECTION);
    assert_eq!(rejected(BrowserDownload { youtube_format: Some("1 2".into()), ..download(&d, "https://example.com/clip") }), "Invalid video format.");
    assert_eq!(rejected(BrowserDownload { youtube_format: Some("137".into()), ..media("mp4") }), "Invalid video format.");
    assert_eq!(rejected(BrowserDownload { quality_height: Some(721), ..media("mp4") }), "Invalid advertised video quality.");
    assert_eq!(rejected(BrowserDownload { quality_height: Some(720), ..media("mp3") }), "Invalid advertised video quality.");
    assert_eq!(rejected(BrowserDownload { title: Some("x".repeat(513)), ..media("mp4") }), "Invalid video title.");
    assert_eq!(rejected(BrowserDownload { filename: Some("a.mp4".into()), ..media("mp3") }), "Keep the .mp3 extension for this download.");
}

#[test]
fn media_names_follow_the_c_sharp_app() {
    let name = |link: &str, format: Option<&str>, title: Option<&str>, stream: Option<i32>, id: Option<&str>| {
        media_filename(&reqwest::Url::parse(link).unwrap(), format, title, stream, id)
    };
    assert_eq!(name("https://youtu.be/dQw4w9WgXcQ", None, None, None, Some("137")), "youtube-dQw4w9WgXcQ-137.mp4");
    assert_eq!(name("https://youtu.be/dQw4w9WgXcQ", Some("mp3"), Some("Song"), None, None), "Song.mp3");
    assert_eq!(name("https://a.example/v/talk.mp4", Some("mp4"), None, Some(2), None), "talk-stream2.mp4");
    assert_eq!(name("https://www.youtube.com/api/timedtext?v=1&lang=fr", Some("srt"), Some("ignored"), None, None), "captions-fr.srt");
    assert_eq!(name("https://www.youtube.com/api/timedtext?v=1", None, None, None, None), "captions-subtitles.vtt");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plain_file_saved_to_the_downloads_folder_is_sorted_by_kind() {
    let d = temp("sorted");
    let c = open(&d).await;
    let server = serve(MB, |_| {}).await;
    let named = BrowserDownload { filename: Some("report.pdf".into()), categorize: true, ..download(&d, &server.url()) };
    let task = c.accept(named.clone()).unwrap().task.unwrap();
    assert_eq!(task.destination, d.join("in").join("Documents").join("report.pdf"));
    assert!(CATEGORIES.iter().all(|kind| d.join("in").join(kind).is_dir()));
    assert_eq!(finish(&c, task.id).await.state, State::Completed);
    // The same request again keeps the record where it is.
    assert_eq!(c.accept(named).unwrap().task.unwrap().destination, task.destination);

    // A later name from the server moves sorted downloads to the folder for its real type.
    let renaming = serve(MB, |b| b.disposition = Some("attachment; filename=\"song.mp3\"".into())).await;
    let task = c.accept(BrowserDownload { categorize: true, ..download(&d, &renaming.url()) }).unwrap().task.unwrap();
    assert_eq!(finish(&c, task.id).await.destination, d.join("in").join("Music").join("song.mp3"));

    // A folder the person chose (even named Misc) is never changed.
    let chosen_misc = d.join("chosen").join("Misc");
    std::fs::create_dir_all(&chosen_misc).unwrap();
    let stayed = c.accept(BrowserDownload { folder: chosen_misc.clone(), categorize: false, ..download(&d, &renaming.url()) }).unwrap().task.unwrap();
    assert_eq!(finish(&c, stayed.id).await.destination, chosen_misc.join("song.mp3"));

    // Media stays where it was asked to go.
    let media = BrowserDownload { format: Some("mp3".into()), categorize: true, ..download(&d, &server.url()) };
    assert_eq!(c.accept(media).unwrap().task.unwrap().destination.parent(), Some(d.join("in").as_path()));

    let pasted = c.add_link(&server.url().replace("file.bin", "photo.png"), &d.join("in"), None).unwrap();
    assert_eq!(pasted.destination, d.join("in").join("Images").join("photo.png"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sorted_server_renames_pause_reopen_restart_remove_and_avoid_overwrites() {
    let d = temp("resorted-ops");
    let store_dir = d.join("store");
    let root = d.join("in");
    let slow = serve(8 * MB, |b| {
        b.chunk_delay = Some(Duration::from_millis(15));
        b.disposition = Some("attachment; filename=\"report.pdf\"".into());
    })
    .await;

    // Seed an existing report.pdf so free_destination must number in the new category folder.
    std::fs::create_dir_all(root.join("Documents")).unwrap();
    std::fs::write(root.join("Documents").join("report.pdf"), b"keep-me").unwrap();

    let c = Coordinator::open(&store_dir, TransferOptions::default()).await.unwrap();
    let task = c.add_link(&slow.url(), &root, None).unwrap();
    c.resume(task.id).unwrap();
    for _ in 0..500 {
        if c.get(task.id).unwrap().committed > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Pause, reopen (simulating crash recovery), then resume to completion.
    c.pause(task.id, false).await;
    let paused = c.get(task.id).unwrap();
    assert_eq!(paused.destination, root.join("Documents").join("report (2).pdf"));
    assert!(paused.part_path.starts_with(root.join("Misc")));
    assert!(paused.part_path.exists());
    drop(c);

    let c = Coordinator::open(&store_dir, TransferOptions::default()).await.unwrap();
    c.resume(task.id).unwrap();
    let done = finish(&c, task.id).await;
    assert_eq!((done.state, &done.destination), (State::Completed, &root.join("Documents").join("report (2).pdf")));
    assert_eq!(std::fs::read(root.join("Documents").join("report.pdf")).unwrap(), b"keep-me");
    assert_eq!(done.sha256.as_deref(), Some(expected_sha256(8 * MB).as_str()));

    // Restart and Remove with part_path in first folder, plus an old task without Categorize staying put.
    let task2 = c.add_link(&slow.url(), &root, None).unwrap();
    c.resume(task2.id).unwrap();
    for _ in 0..500 {
        if c.get(task2.id).unwrap().committed > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    c.pause(task2.id, false).await;
    c.restart(task2.id, None).unwrap();
    let restarted = finish(&c, task2.id).await;
    assert_eq!((restarted.state, &restarted.destination), (State::Completed, &root.join("Documents").join("report (3).pdf")));

    let task3 = c.add_link(&slow.url(), &root, None).unwrap();
    c.resume(task3.id).unwrap();
    for _ in 0..500 {
        if c.get(task3.id).unwrap().committed > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let part3 = c.get(task3.id).unwrap().part_path;
    c.remove(task3.id, true).await.unwrap();
    assert!(!part3.exists());
    c.close().await;

    // An old task without the Categorize record in extra stays in its original folder.
    let legacy_id = {
        let store = Store::open(&store_dir).unwrap();
        let mut legacy: Task = serde_json::from_value(serde_json::json!({
            "Id": Uuid::new_v4(),
            "Url": slow.url(),
            "Destination": root.join("Misc").join("old.bin"),
            "PartPath": root.join("Misc").join(".old.bin.part"),
            "ResolveFilenameFromResponse": true,
        }))
        .unwrap();
        legacy.state = State::Paused;
        store.save(&legacy).unwrap();
        legacy.id
    };
    let c = Coordinator::open(&store_dir, TransferOptions::default()).await.unwrap();
    c.resume(legacy_id).unwrap();
    let done_legacy = finish(&c, legacy_id).await;
    assert_eq!(done_legacy.destination, root.join("Misc").join("report.pdf"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clip_is_its_own_download() {
    let d = temp("clip");
    let c = Coordinator::open(&d.join("store"), TransferOptions::default()).await.unwrap();
    let whole = BrowserDownload { format: Some("mp4".into()), title: Some("A talk".into()), ..download(&d, "https://www.youtube.com/watch?v=dQw4w9WgXcQ") };
    let cut = |start, end| BrowserDownload { request_id: Uuid::new_v4(), clip: Some(Clip { start, end }), ..whole.clone() };
    let name = |r: BrowserDownload| c.accept_paused(r).unwrap().task.unwrap().destination.file_name().unwrap().to_str().unwrap().to_string();
    assert_eq!(name(whole.clone()), "A talk.mp4");
    let first = cut(21.0, 51.0);
    assert_eq!(name(first.clone()), "A talk (clip 0.21-0.51).mp4");
    assert_eq!(name(cut(60.0, 90.5)), "A talk (clip 1.00-1.30.5).mp4");
    assert_eq!(name(cut(21.0, 51.0)), "A talk (clip 0.21-0.51) (2).mp4");
    // The times are part of what a request ID stands for.
    let task = c.accept_paused(first.clone()).unwrap().task_id;
    assert_eq!(c.browser_download_status(&first).unwrap().unwrap().task_id, task);
    let moved = BrowserDownload { clip: Some(Clip { start: 22.0, end: 51.0 }), ..first.clone() };
    assert!(matches!(c.accept_paused(moved), Err(AcceptError::Rejected(m)) if m.contains("different link")));
    for bad in [BrowserDownload { format: Some("mp3".into()), ..cut(1.0, 5.0) }, cut(5.0, 1.0), cut(-1.0, 5.0), cut(1.0, f64::INFINITY)] {
        assert!(matches!(c.accept_paused(bad), Err(AcceptError::Rejected(m)) if m == "Invalid clip times."));
    }
    // Kept across a restart; a whole video's record does not mention clips.
    let saved = serde_json::to_string(&c.get(task).unwrap()).unwrap();
    assert_eq!(serde_json::from_str::<Task>(&saved).unwrap().clip, first.clip);
    let plain = c.accept_paused(whole).unwrap().task.unwrap();
    assert!(!serde_json::to_string(&plain).unwrap().contains("\"Clip\""));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_x_gif_is_named_and_sorted() {
    let d = temp("x-gif");
    let c = open(&d).await;
    let x = "https://video.twimg.com/tweet_video/GYWCeZAaMAQ32uh.mp4";
    let of = |format: &str| BrowserDownload { format: Some(format.into()), title: Some("Silly doods".into()), categorize: true, ..download(&d, x) };
    let gif = c.accept_paused(of("gif")).unwrap().task.unwrap();
    assert_eq!((gif.media_format.as_deref(), &gif.destination), (Some("gif"), &d.join("in").join("Images").join("Silly doods.gif")));
    assert!(!gif.extra.contains_key("Categorize"));
    let mp4 = c.accept_paused(of("mp4")).unwrap().task.unwrap();
    assert_eq!(mp4.destination, d.join("in").join("Silly doods.mp4"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_can_be_saved_as_a_gif() {
    let d = temp("page-gif");
    let c = open(&d).await;
    let of = |page: &str, title: &str| BrowserDownload { format: Some("gif".into()), title: Some(title.into()), categorize: true, ..download(&d, page) };
    for (page, title) in [("https://www.youtube.com/shorts/dQw4w9WgXcQ", "Cat"), ("https://x.com/u/status/1", "Dog"), ("https://example.com/watch", "Bird")] {
        let gif = c.accept_paused(of(page, title)).unwrap().task.unwrap();
        assert_eq!((gif.media_format.as_deref(), &gif.destination), (Some("gif"), &d.join("in").join("Images").join(format!("{title}.gif"))));
        assert!(!gif.extra.contains_key("Picture"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_keeps_its_own_address() {
    let d = temp("picture");
    let c = open(&d).await;
    let of = |url: &str, format: &str| BrowserDownload { format: Some(format.into()), picture: true, categorize: true, ..download(&d, url) };
    for (url, name) in [("https://site.test/watch/123", "123.gif"), ("https://www.instagram.com/p/abc", "abc.gif"), ("https://a.test/funny%20cat.webp?w=1", "funny cat.gif"),
        ("https://media2.giphy.com/media/v1.abc/774uK11mxE3W0cjE8L/200w.webp", "giphy-774uK11mxE3W0cjE8L.gif"), ("https://media.tenor.com/WlMtHcJhyNcAAAA1/cat-cats.webp", "cat-cats.gif")] {
        let task = c.accept_paused(of(url, "gif")).unwrap().task.unwrap();
        assert_eq!((task.url.as_str(), &task.destination), (url, &d.join("in").join("Images").join(name)));
        assert_eq!(task.extra.get("Picture"), Some(&serde_json::Value::Bool(true)));
    }
    for format in ["mp4", "mp3"] {
        assert!(matches!(c.accept_paused(of("https://site.test/a.webp", format)), Err(AcceptError::Rejected(m)) if m == "Invalid media selection."));
    }
}
