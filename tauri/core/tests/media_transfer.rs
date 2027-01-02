use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use syphon_coordinator::media::{Lookup, MediaInfo, Tool};
use syphon_coordinator::*;
use syphon_engine::testserver::{start, Behavior, Server};
use uuid::Uuid;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("transfer-{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn tool(tool: Tool) -> PathBuf {
    Lookup::from_environment().find(tool).unwrap()
}

fn ffmpeg(args: &[&str]) {
    let done = std::process::Command::new(tool(Tool::Ffmpeg)).args(["-v", "error", "-y"]).args(args).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
}

/// A test picture and tone, as an MP4 and as an HLS stream.
fn clip(dir: &Path, seconds: &str) {
    let mp4 = dir.join("talk.mp4");
    ffmpeg(&["-f", "lavfi", "-i", "testsrc=size=320x240:rate=25", "-f", "lavfi", "-i", "sine=frequency=440", "-t", seconds,
        "-c:v", "mpeg4", "-b:v", "2M", "-c:a", "aac", "-movflags", "+faststart", mp4.to_str().unwrap()]);
    ffmpeg(&["-i", mp4.to_str().unwrap(), "-c", "copy", "-bsf:v", "dump_extra", "-f", "hls", "-hls_time", "1", "-hls_playlist_type", "vod", dir.join("talk.m3u8").to_str().unwrap()]);
}

async fn served(name: &str, seconds: &str, delay: Option<Duration>) -> (PathBuf, Server, Coordinator) {
    let dir = temp(name);
    clip(&dir, seconds);
    let mut behavior = Behavior::folder(dir.clone());
    behavior.chunk_delay = delay;
    let server = start(behavior, 0).await;
    let coordinator = open(&dir).await;
    (dir, server, coordinator)
}

async fn open(dir: &Path) -> Coordinator {
    Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap()
}

fn request(dir: &Path, server: &Server, name: &str, format: &str) -> BrowserDownload {
    BrowserDownload { request_id: Uuid::new_v4(), url: format!("http://{}/{name}", server.addr), folder: dir.join("in"), format: Some(format.into()), ..Default::default() }
}

async fn finish(c: &Coordinator, request: BrowserDownload) -> Task {
    let id = c.accept(request).unwrap().task_id;
    c.wait_idle(id).await;
    c.get(id).unwrap()
}

/// The codec of every stream FFprobe finds.
fn codecs(file: &Path) -> Vec<String> {
    let out = std::process::Command::new(tool(Tool::Ffprobe)).args(["-v", "error", "-show_entries", "stream=codec_name", "-of", "csv=p=0"]).arg(file).output().unwrap();
    String::from_utf8_lossy(&out.stdout).split_whitespace().map(String::from).collect()
}

fn processes_naming(text: &str) -> usize {
    let query = format!("@(Get-CimInstance Win32_Process -Filter \"Name='ffmpeg.exe'\" | Where-Object {{ $_.CommandLine -like '*{text}*' }}).Count");
    let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &query]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_media_file_and_a_stream_are_saved_in_each_format() {
    let (dir, server, c) = served("formats", "4", None).await;
    for (source, format, expected) in [("talk.mp4", "mp4", vec!["mpeg4", "aac"]), ("talk.m3u8", "mp3", vec!["mp3"]), ("talk.m3u8", "wav", vec!["pcm_s16le"])] {
        let t = finish(&c, request(&dir, &server, source, format)).await;
        assert_eq!((t.state, t.message.as_str()), (State::Completed, "Download complete."), "{t:?}");
        assert_eq!(t.destination, dir.join("in").join(format!("talk.{format}")));
        assert_eq!(codecs(&t.destination), expected);
        let bytes = fs::read(&t.destination).unwrap();
        assert_eq!(t.sha256.as_deref(), Some(hex::encode(Sha256::digest(&bytes)).as_str()));
        assert_eq!((t.committed, t.received, t.total), (bytes.len() as u64, bytes.len() as u64, Some(bytes.len() as u64)));
        assert!(!t.part_path.exists());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn progress_rises_and_a_pause_leaves_no_ffmpeg_behind() {
    let (dir, server, c) = served("pause", "30", Some(Duration::from_millis(100))).await;
    let id = c.accept(request(&dir, &server, "talk.mp4", "mp4")).unwrap().task_id;
    let mut seen = Vec::new();
    while seen.len() < 2 {
        let t = c.get(id).unwrap();
        assert!(!matches!(t.state, State::Completed | State::Failed), "{t:?}");
        if t.received > seen.last().copied().unwrap_or(0) {
            assert_eq!(t.message, "Downloading media…");
            seen.push(t.received);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let part = c.get(id).unwrap().part_path;
    let name = part.file_name().unwrap().to_str().unwrap().to_string();
    assert_eq!(processes_naming(&name), 1);
    c.pause(id, false).await;
    let t = c.get(id).unwrap();
    assert_eq!((t.state, t.committed, t.received, t.restart_required), (State::Paused, 0, 0, false), "{t:?}");
    assert_eq!(processes_naming(&name), 0);
    c.resume(id).unwrap();
    c.wait_idle(id).await;
    let t = c.get(id).unwrap();
    assert_eq!(t.state, State::Completed, "{t:?}");
    assert_eq!(codecs(&t.destination), ["mpeg4", "aac"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failures_are_explained_and_nothing_is_overwritten() {
    let (dir, server, c) = served("failures", "4", None).await;

    let gone = finish(&c, request(&dir, &server, "gone.mp4", "mp4")).await;
    assert_eq!((gone.state, gone.failure_code.as_deref()), (State::Failed, Some("http-404")), "{gone:?}");
    assert_eq!(gone.message, "The media server returned HTTP 404. Get a fresh link or try again later.");

    // FFmpeg's own failure keeps its classification and diagnostic.
    fs::write(dir.join("noise.mp4"), b"not media").unwrap();
    let noise = finish(&c, request(&dir, &server, "noise.mp4", "mp3")).await;
    assert_eq!(noise.state, State::Failed);
    assert!(noise.diagnostic.as_deref().is_some_and(|d| d.starts_with("Tool: ffmpeg · Exit code: ")), "{noise:?}");

    let refreshed = BrowserDownload { quality_height: Some(1080), inspection_id: Some(Uuid::new_v4()), ..request(&dir, &server, "talk.mp4", "mp4") };
    let t = finish(&c, refreshed).await;
    assert_eq!(t.message, "The selected stream is no longer available. Open the media menu and choose again.");

    let taken = dir.join("in").join("kept.mp4");
    let t = c.accept(BrowserDownload { filename: Some("kept.mp4".into()), ..request(&dir, &server, "talk.mp4", "mp4") }).unwrap();
    fs::create_dir_all(taken.parent().unwrap()).unwrap();
    fs::write(&taken, b"mine").unwrap();
    c.wait_idle(t.task_id).await;
    let kept = c.get(t.task_id).unwrap();
    assert_eq!(kept.state, State::Failed);
    assert!(kept.message.contains("already exists"), "{kept:?}");
    assert_eq!(fs::read(&taken).unwrap(), b"mine");

    c.use_media_tools(Lookup { directory: None, base: temp("empty"), fixed: Vec::new(), path: Vec::new() });
    let t = finish(&c, request(&dir, &server, "talk.mp4", "mp3")).await;
    assert_eq!(t.message, "ffmpeg is required for media processing. Install FFmpeg and FFprobe, or set SYPHON_MEDIA_DIRECTORY to their folder.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fresh_inspection_chooses_the_streams() {
    let (dir, server, c) = served("prepared", "4", None).await;
    let inspection = Uuid::new_v4();
    let url = reqwest::Url::parse(&format!("http://{}/talk.mp4", server.addr)).unwrap();
    // A stream number the file does not have shows that the remembered choice was used.
    let info: MediaInfo = serde_json::from_value(serde_json::json!({
        "qualities": [{ "videoStream": 7, "audioStream": 1, "width": 320, "height": 240, "codec": "mpeg4", "bitrate": null,
            "youtubeFormat": null, "qualityHeight": null, "estimatedBytes": 9_000_000, "resolveAtDownload": false }],
        "hasAudio": true, "duration": 4.0, "message": "", "title": null, "captions": null, "tags": null
    }))
    .unwrap();
    c.remember_inspection(inspection, &url, info);
    let t = finish(&c, BrowserDownload { quality_height: Some(240), inspection_id: Some(inspection), ..request(&dir, &server, "talk.mp4", "mp4") }).await;
    assert_eq!(t.state, State::Failed, "{t:?}");
    assert!(t.diagnostic.unwrap().starts_with("Tool: ffmpeg"));
    assert_eq!(t.media_duration_seconds, Some(4.0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_interrupted_media_download_reopens_as_paused_with_nothing_saved() {
    let dir = temp("reopen");
    let id = Uuid::new_v4();
    {
        let store = Store::open(&dir.join("store")).unwrap();
        let task: Task = serde_json::from_value(serde_json::json!({
            "Id": id, "Url": "http://127.0.0.1:9/talk.mp4", "Destination": dir.join("talk.mp3"), "PartPath": dir.join(".talk.part"),
            "State": 2, "Received": 500, "Committed": 500, "MediaFormat": "mp3"
        }))
        .unwrap();
        store.save(&task).unwrap();
    }
    let t = open(&dir).await.get(id).unwrap();
    assert_eq!((t.state, t.received, t.committed, t.total, t.restart_required), (State::Paused, 0, 0, None, false), "{t:?}");
}

/// A stand-in yt-dlp and node beside the real FFmpeg and FFprobe.
struct Fake {
    dir: PathBuf,
    title: String,
}

impl Fake {
    fn new(title: &str, download: serde_json::Value) -> Self {
        let dir = temp("fake");
        for name in ["yt-dlp.exe", "node.exe"] {
            fs::copy(env!("CARGO_BIN_EXE_fake-media-tool"), dir.join(name)).unwrap();
        }
        let fake = Self { dir, title: title.into() };
        fake.script(download);
        fake
    }

    fn script(&self, download: serde_json::Value) {
        let info = serde_json::json!({ "title": self.title, "duration": 10, "formats": [
            { "format_id": "137", "vcodec": "avc1", "acodec": "none", "ext": "mp4", "height": 1080, "width": 1920, "filesize": 5000 }] });
        fs::write(self.dir.join("fake.json"), serde_json::json!({ "stdout": info.to_string(), "download": download }).to_string()).unwrap();
    }

    fn lookup(&self) -> Lookup {
        Lookup { directory: Some(self.dir.clone()), ..Lookup::from_environment() }
    }

    fn downloads(&self) -> Vec<Vec<String>> {
        let calls = fs::read_to_string(self.dir.join("calls.jsonl")).unwrap_or_default();
        calls.lines().map(|l| serde_json::from_str::<Vec<String>>(l).unwrap()).filter(|a| a.iter().any(|a| a == "--output")).collect()
    }

    async fn open(&self, name: &str, options: TransferOptions) -> (PathBuf, Coordinator) {
        let dir = temp(name);
        let c = Coordinator::open(&dir.join("store"), options).await.unwrap();
        c.use_media_tools(self.lookup());
        (dir, c)
    }
}

fn mp4() -> serde_json::Value {
    serde_json::json!({ "write": { "ext": "mp4", "bytes": 3000 } })
}

const VIDEO: &str = "https://youtu.be/dQw4w9WgXcQ";

async fn run_link(c: &Coordinator, folder: &Path, name: Option<&str>) -> Task {
    let id = c.add_link(VIDEO, folder, name).unwrap().id;
    c.resume(id).unwrap();
    c.wait_idle(id).await;
    c.get(id).unwrap()
}

/// Waits until the fake has written its part file and is sleeping.
async fn downloading(c: &Coordinator, id: Uuid, format: &str) -> PathBuf {
    let part = c.get(id).unwrap().part_path;
    let scratch = syphon_coordinator::media::download_output(&part, format);
    for _ in 0..500 {
        if scratch.metadata().is_ok_and(|m| m.len() > 0) {
            return scratch;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{:?}", c.get(id));
}

fn running(pid_file: &Path) -> bool {
    let pid = fs::read_to_string(pid_file).unwrap().trim().to_string();
    let out = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).contains(&pid)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_video_page_is_saved_under_its_title() {
    let fake = Fake::new("Lecture: 1/2", mp4());
    let (dir, c) = fake.open("title", TransferOptions::default()).await;
    let folder = dir.join("in");
    let t = run_link(&c, &folder, None).await;
    assert_eq!((t.state, &t.destination), (State::Completed, &folder.join("Lecture_ 1_2.mp4")), "{t:?}");
    assert_eq!(fs::read(&t.destination).unwrap(), vec![1_u8; 3000]);
    assert_eq!(t.media_duration_seconds, Some(10.0));
    let second = run_link(&c, &folder, None).await;
    assert_eq!(second.destination, folder.join("Lecture_ 1_2 (2).mp4"), "{second:?}");
    let chosen = run_link(&c, &folder, Some("mine.mp4")).await;
    assert_eq!((chosen.state, chosen.destination), (State::Completed, folder.join("mine.mp4")));
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 3, "scratch files were left");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hostile_title_stays_a_short_name_in_the_folder() {
    let fake = Fake::new(&format!("a\t..\\{}", "x".repeat(600)), mp4());
    let (dir, c) = fake.open("hostile", TransferOptions::default()).await;
    let t = run_link(&c, &dir.join("in"), None).await;
    let name = t.destination.file_name().unwrap().to_str().unwrap();
    assert_eq!((t.state, t.destination.parent()), (State::Completed, Some(dir.join("in").as_path())), "{t:?}");
    assert!(name.len() < 120 && name.ends_with(".mp4") && !name.contains(['\t', '\\']), "{name}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn audio_is_extracted_and_restarting_byte_counts_keep_adding() {
    let lines = serde_json::json!(["track=none|mp4a", "total_size=100", "total_size=200", "total_size=50", "total_size=NA"]);
    let fake = Fake::new("Song", serde_json::json!({ "lines": lines, "write": { "ext": "mp3", "bytes": 10 }, "sleep_ms": 2000 }));
    let (dir, c) = fake.open("audio", TransferOptions::default()).await;
    let id = c.accept(BrowserDownload { request_id: Uuid::new_v4(), url: VIDEO.into(), folder: dir.join("in"), format: Some("mp3".into()), ..Default::default() }).unwrap().task_id;
    downloading(&c, id, "mp3").await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let t = c.get(id).unwrap();
    assert_eq!((t.received, t.message.as_str()), (250, "Downloading audio…"), "{t:?}");
    c.wait_idle(id).await;
    let t = c.get(id).unwrap();
    assert_eq!((t.state, t.destination, t.received), (State::Completed, dir.join("in").join("Song.mp3"), 10));
    assert!(fake.downloads()[0].join(" ").contains("--extract-audio --audio-format mp3 --audio-quality 192K"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_keeps_the_partial_and_remove_deletes_it() {
    let sleeping = serde_json::json!({ "write": { "ext": "mp4", "bytes": 3000 }, "sleep_ms": 60000, "lines": ["total_size=9"] });
    let fake = Fake::new("A talk", sleeping.clone());
    let (dir, c) = fake.open("partial", TransferOptions::default()).await;
    let id = c.add_link(VIDEO, &dir.join("in"), None).unwrap().id;
    c.resume(id).unwrap();
    let scratch = downloading(&c, id, "mp4").await;
    c.pause(id, false).await;
    let t = c.get(id).unwrap();
    assert_eq!((t.state, t.message.as_str(), t.restart_required), (State::Paused, "Paused. Progress saved.", false), "{t:?}");
    assert!(!running(&fake.dir.join("pid.txt")) && scratch.exists());

    fake.script(mp4());
    c.resume(id).unwrap();
    c.wait_idle(id).await;
    assert_eq!(c.get(id).unwrap().state, State::Completed, "{:?}", c.get(id));
    assert!(fake.downloads().last().unwrap().contains(&"--continue".to_string()));
    assert!(!scratch.exists());

    fake.script(sleeping);
    let id = c.add_link(VIDEO, &dir.join("in"), None).unwrap().id;
    c.resume(id).unwrap();
    let scratch = downloading(&c, id, "mp4").await;
    c.pause(id, false).await;
    let destination = c.get(id).unwrap().destination;
    fs::write(&destination, b"mine").unwrap();
    c.remove(id, true).await.unwrap();
    assert!(!scratch.exists());
    assert_eq!(fs::read(&destination).unwrap(), b"mine");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_browser_sign_in_reaches_yt_dlp_in_a_file_that_is_always_removed() {
    let page = "https://example.com/watch";
    let cookie = Cookie { name: "session".into(), value: "topsecretvalue".into(), domain: "example.com".into(), path: "/".into(), secure: true, host_only: true, expires: None };
    let fake = Fake::new("Private", mp4());
    let (dir, c) = fake.open("signed", TransferOptions::default()).await;
    let signed = || BrowserDownload {
        request_id: Uuid::new_v4(),
        url: page.into(),
        folder: dir.join("in"),
        format: Some("mp4".into()),
        context: Some(RequestContext { url: page.into(), referrer: None, user_agent: None, cookies: vec![cookie.clone()] }),
        ..Default::default()
    };
    let jar = || {
        let args = fake.downloads().last().unwrap().clone();
        assert!(!args.join(" ").contains("topsecret"));
        PathBuf::from(&args[args.iter().position(|a| a == "--cookies").unwrap() + 1])
    };
    let t = finish(&c, signed()).await;
    assert_eq!(t.state, State::Completed, "{t:?}");
    assert!(!jar().exists() && !jar().parent().unwrap().exists());

    fake.script(serde_json::json!({ "stderr": "ERROR: Sign in to confirm you're not a bot", "exit": 1 }));
    let t = finish(&c, signed()).await;
    assert_eq!((t.state, t.failure_code.as_deref(), t.retry_count), (State::Failed, Some("bot-check"), 0), "{t:?}");
    assert!(t.message.starts_with("The source requires sign-in"), "{t:?}");
    assert!(!jar().exists());

    fake.script(serde_json::json!({ "write": { "ext": "mp4", "bytes": 3 }, "sleep_ms": 60000 }));
    let id = c.accept(signed()).unwrap().task_id;
    downloading(&c, id, "mp4").await;
    assert!(jar().exists());
    c.pause(id, false).await;
    assert!(!jar().exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_public_video_downloads_without_a_sign_in_that_fails() {
    let page = "https://x.com/u/status/1";
    let fake = Fake::new("Public", mp4());
    let mut script: serde_json::Value = serde_json::from_slice(&fs::read(fake.dir.join("fake.json")).unwrap()).unwrap();
    script["signed_in"] = serde_json::json!({ "stderr": "ERROR: [twitter] 1: Could not authenticate you", "exit": 1 });
    fs::write(fake.dir.join("fake.json"), script.to_string()).unwrap();
    let (dir, c) = fake.open("public", TransferOptions::default()).await;
    let context = RequestContext { url: page.into(), referrer: None, user_agent: None, cookies: Vec::new() };
    let t = finish(&c, BrowserDownload { request_id: Uuid::new_v4(), url: page.into(), folder: dir.join("in"), format: Some("mp4".into()), context: Some(context), ..Default::default() }).await;
    assert_eq!(t.state, State::Completed, "{t:?}");
    let downloads = fake.downloads();
    assert!(downloads.len() == 1 && !downloads[0].contains(&"--cookies".to_string()), "{downloads:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failures_from_yt_dlp_are_retried_only_when_temporary() {
    let fake = Fake::new("Busy", serde_json::json!({ "stderr": "ERROR: HTTP Error 503", "exit": 1 }));
    let options = TransferOptions { maximum_retries: 1, retry_base_delay: Duration::from_millis(10), ..Default::default() };
    let (dir, c) = fake.open("retried", options).await;
    let t = run_link(&c, &dir.join("in"), None).await;
    assert_eq!((t.state, t.retry_count, fake.downloads().len()), (State::Failed, 1, 2), "{t:?}");

    fake.script(serde_json::json!({}));
    let t = run_link(&c, &dir.join("in"), None).await;
    assert_eq!(t.message, "Video processing did not produce the requested output.");

    let gone = BrowserDownload { request_id: Uuid::new_v4(), url: VIDEO.into(), folder: dir.join("in"), youtube_format: Some("999".into()), ..Default::default() };
    let t = finish(&c, gone).await;
    assert_eq!(t.message, "That video quality is no longer available. Refresh the video menu and choose again.");
}

/// A stream server that takes the connection and never answers must not hold up a pause.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_does_not_wait_for_a_silent_manifest_server() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = silent.local_addr().unwrap();
    std::thread::spawn(move || {
        let held: Vec<_> = silent.incoming().take(4).collect();
        std::thread::sleep(Duration::from_secs(60));
        drop(held);
    });
    let dir = temp("silent");
    let c = open(&dir).await;
    let request = BrowserDownload { request_id: Uuid::new_v4(), url: format!("http://{addr}/talk.m3u8"), folder: dir.join("in"), format: Some("mp3".into()), ..Default::default() };
    let id = c.accept(request).unwrap().task_id;
    while c.get(id).unwrap().state != State::Downloading {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let started = std::time::Instant::now();
    c.pause(id, false).await;
    assert!(started.elapsed() < Duration::from_secs(2), "pause took {:?}", started.elapsed());
    assert_eq!(c.get(id).unwrap().state, State::Paused);
}

/// The first estimate shown, and where it came from.
async fn first_estimate(c: &Coordinator, id: Uuid) -> (u64, String) {
    loop {
        let t = c.get(id).unwrap();
        assert!(!matches!(t.state, State::Completed | State::Failed), "no estimate: {t:?}");
        if let (Some(bytes), Some(source)) = (t.estimated_total, t.size_estimate_source) {
            assert_eq!(t.total, None);
            return (bytes, source);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chosen_stream_is_sized_from_its_bitrate() {
    let (dir, server, c) = served("sized", "30", Some(Duration::from_millis(100))).await;
    let request = BrowserDownload { video_stream: Some(0), audio_stream: Some(1), ..request(&dir, &server, "talk.mp4", "mp4") };
    let id = c.accept(request).unwrap().task_id;
    let (bytes, source) = first_estimate(&c, id).await;
    assert!(bytes > 0);
    assert_eq!(source, "Duration and selected stream bitrates; container overhead may differ.");
    c.pause(id, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_conversion_is_sized_from_what_it_has_written() {
    let (dir, server, c) = served("playback", "4", None).await;
    ffmpeg(&["-f", "lavfi", "-i", "sine=frequency=440", "-t", "180", "-c:a", "pcm_s16le", dir.join("long.wav").to_str().unwrap()]);
    let mut slow = Behavior::folder(dir.clone());
    slow.chunk_delay = Some(Duration::from_millis(20));
    let slow = start(slow, 0).await;
    drop(server);
    let id = c.accept(request(&dir, &slow, "long.wav", "mp3")).unwrap().task_id;
    let (bytes, source) = first_estimate(&c, id).await;
    assert_eq!(source, "Full video duration × observed output bytes per second of video playback. Variable bitrate and final container overhead may differ.");
    // Three minutes of compressed sound: megabytes, not the sixteen of the source.
    assert!((1_000_000..8_000_000).contains(&bytes), "{bytes}");
    c.wait_idle(id).await;
    assert_eq!((c.get(id).unwrap().estimated_total, c.get(id).unwrap().state), (None, State::Completed));
}

fn seconds(file: &Path) -> f64 {
    let out = std::process::Command::new(tool(Tool::Ffprobe)).args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(file).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clip_saves_only_its_part() {
    let (dir, server, c) = served("clip", "12", None).await;
    for name in ["talk.mp4", "talk.m3u8"] {
        let t = finish(&c, BrowserDownload { clip: Some(Clip { start: 3.5, end: 7.0 }), ..request(&dir, &server, name, "mp4") }).await;
        assert_eq!(t.state, State::Completed, "{name}: {t:?}");
        assert!((seconds(&t.destination) - 3.5).abs() < 0.15, "{name}: {}", seconds(&t.destination));
        assert_eq!(codecs(&t.destination), ["h264", "aac"], "{name}");
        assert_eq!(t.media_duration_seconds, Some(3.5), "{name}");
    }
    let whole = finish(&c, request(&dir, &server, "talk.mp4", "mp4")).await;
    assert!((seconds(&whole.destination) - 12.0).abs() < 0.2);
    let late = finish(&c, BrowserDownload { clip: Some(Clip { start: 8.0, end: 20.0 }), ..request(&dir, &server, "talk.mp4", "mp4") }).await;
    assert_eq!((late.state, late.message.contains("ends after the video")), (State::Failed, true), "{late:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_page_clip_keeps_its_times_in_its_name() {
    let fake = Fake::new("Lecture", mp4());
    let (dir, c) = fake.open("page-clip", TransferOptions::default()).await;
    let request = |start, end| BrowserDownload { request_id: Uuid::new_v4(), url: VIDEO.into(), folder: dir.join("in"), youtube_format: Some("137".into()), clip: Some(Clip { start, end }), ..Default::default() };
    let t = finish(&c, request(2.0, 6.0)).await;
    assert_eq!((t.state, &t.destination), (State::Completed, &dir.join("in").join("Lecture (clip 0.02-0.06).mp4")), "{t:?}");
    assert_eq!(t.media_duration_seconds, Some(4.0));
    assert!(fake.downloads()[0].join(" ").contains("--download-sections *2-6 "));
    let late = finish(&c, request(5.0, 60.0)).await;
    assert_eq!((late.state, fake.downloads().len()), (State::Failed, 1), "{late:?}");
}

/// A silent test picture, as X serves a GIF.
fn silent(dir: &Path, name: &str, size: &str, rate: u32, seconds: u32) {
    let source = format!("testsrc=size={size}:rate={rate}");
    ffmpeg(&["-f", "lavfi", "-i", &source, "-t", &seconds.to_string(), "-c:v", "mpeg4", "-movflags", "+faststart", dir.join(name).to_str().unwrap()]);
}

/// Width, height and number of frames.
fn frames(file: &Path) -> (u32, u32, u32) {
    let out = std::process::Command::new(tool(Tool::Ffprobe)).args(["-v", "error", "-count_frames", "-show_entries", "stream=width,height,nb_read_frames", "-of", "csv=p=0"]).arg(file).output().unwrap();
    let all: Vec<u32> = String::from_utf8_lossy(&out.stdout).trim().split(',').map(|n| n.parse().unwrap()).collect();
    (all[0], all[1], all[2])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_short_video_becomes_a_looping_gif() {
    let (dir, server, c) = served("gif", "1", None).await;
    // Large and fast, already small and slow, and one with sound.
    silent(&dir, "large.mp4", "640x360", 30, 2);
    silent(&dir, "small.mp4", "320x180", 10, 2);
    for (name, width, height, count) in [("large", 480, 270, 24), ("small", 320, 180, 20), ("talk", 320, 240, 12)] {
        let t = finish(&c, request(&dir, &server, &format!("{name}.mp4"), "gif")).await;
        assert_eq!((t.state, &t.destination), (State::Completed, &dir.join("in").join(format!("{name}.gif"))), "{t:?}");
        assert_eq!(codecs(&t.destination), ["gif"], "{name}");
        let made = frames(&t.destination);
        assert!((made.0, made.1) == (width, height) && made.2.abs_diff(count) <= 1, "{name}: {made:?}");
        let bytes = fs::read(&t.destination).unwrap();
        let at = bytes.windows(11).position(|w| w == b"NETSCAPE2.0").expect("loops");
        assert_eq!(bytes[at + 13..at + 15], [0, 0], "{name} loops forever");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_video_is_not_made_a_gif() {
    let (dir, server, c) = served("gif-long", "20", None).await;
    let t = finish(&c, request(&dir, &server, "talk.mp4", "gif")).await;
    assert_eq!((t.state, t.message.contains("GIFs can be up to 15 seconds.")), (State::Failed, true), "{t:?}");
    assert!(!t.destination.exists() && !t.part_path.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_gif_never_uses_the_page_tool() {
    let (dir, server, c) = served("gif-signed", "2", None).await;
    let plain = request(&dir, &server, "talk.mp4", "gif");
    let context = RequestContext { url: plain.url.clone(), referrer: None, user_agent: None, cookies: Vec::new() };
    let t = finish(&c, BrowserDownload { context: Some(context), ..plain }).await;
    assert_eq!((t.state, codecs(&t.destination)), (State::Completed, vec!["gif".to_string()]), "{t:?}");
}

fn loops(file: &Path) -> bool {
    fs::read(file).unwrap().windows(11).any(|w| w == b"NETSCAPE2.0")
}

fn page_gif(dir: &Path) -> BrowserDownload {
    BrowserDownload { request_id: Uuid::new_v4(), url: VIDEO.into(), folder: dir.join("in"), format: Some("gif".into()), categorize: true, ..Default::default() }
}

/// Everything under a folder that is Syphon's own scratch.
fn scratch(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        match entry.path().is_dir() {
            true => found.extend(scratch(&entry.path())),
            false if entry.file_name().to_string_lossy().contains(".syphon-part") => found.push(entry.path()),
            false => {}
        }
    }
    found
}

/// A page whose video is a silent picture `seconds` long; `said` is the length the page gives.
fn fake_page(seconds: u32, said: serde_json::Value) -> Fake {
    let fake = Fake::new("Cat jumps", serde_json::json!({}));
    silent(&fake.dir, "source.mp4", "640x360", 30, seconds);
    let info = serde_json::json!({ "title": "Cat jumps", "duration": said, "formats": [{ "format_id": "137", "vcodec": "avc1", "acodec": "none", "ext": "mp4", "height": 360, "width": 640 }] });
    let download = serde_json::json!({ "write": { "ext": "mp4", "from": fake.dir.join("source.mp4") } });
    fs::write(fake.dir.join("fake.json"), serde_json::json!({ "stdout": info.to_string(), "download": download }).to_string()).unwrap();
    fake
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_short_page_video_becomes_a_gif() {
    let fake = fake_page(2, serde_json::json!(2));
    let (dir, c) = fake.open("page-gif", TransferOptions::default()).await;
    let t = finish(&c, page_gif(&dir)).await;
    assert_eq!((t.state, &t.destination), (State::Completed, &dir.join("in").join("Images").join("Cat jumps.gif")), "{t:?}");
    assert_eq!((codecs(&t.destination), loops(&t.destination)), (vec!["gif".to_string()], true));
    assert_eq!((frames(&t.destination).0, scratch(&dir)), (480, Vec::new()));
    let context = RequestContext { url: VIDEO.into(), referrer: None, user_agent: None, cookies: Vec::new() };
    let t = finish(&c, BrowserDownload { context: Some(context), ..page_gif(&dir) }).await;
    assert_eq!(t.state, State::Completed, "{t:?}");
    assert!(fake.downloads().last().unwrap().contains(&"--cookies".to_string()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_page_video_is_not_made_a_gif() {
    // Told beforehand, nothing is fetched; otherwise the file itself decides.
    for (said, fetched) in [(serde_json::json!(40), 0), (serde_json::Value::Null, 1)] {
        let fake = fake_page(20, said);
        let (dir, c) = fake.open("page-gif-long", TransferOptions::default()).await;
        let t = finish(&c, page_gif(&dir)).await;
        assert_eq!((t.state, t.message.as_str()), (State::Failed, "GIFs can be up to 15 seconds."), "{t:?}");
        assert_eq!((fake.downloads().len(), scratch(&dir), t.destination.exists()), (fetched, Vec::new(), false));
    }
}

fn picture(dir: &Path, server: &Server, name: &str) -> BrowserDownload {
    BrowserDownload { picture: true, ..request(dir, server, name, "gif") }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_see_through_picture_stays_see_through() {
    let (dir, server, c) = served("picture-clear", "1", None).await;
    // A moving disc with nothing around it.
    ffmpeg(&["-f", "lavfi", "-i", "color=black@0:size=100x100:rate=10,format=rgba,geq=r=220:g=90:b=40:a='if(lt(hypot(X-50-10*sin(T*3),Y-50),20),255,0)'",
        "-t", "2", "-c:v", "libwebp_anim", "-lossless", "1", "-loop", "0", dir.join("sticker.webp").to_str().unwrap()]);
    let t = finish(&c, picture(&dir, &server, "sticker.webp")).await;
    assert_eq!(t.state, State::Completed, "{t:?}");
    let out = std::process::Command::new(tool(Tool::Ffmpeg)).args(["-v", "error", "-i"]).arg(&t.destination)
        .args(["-vf", "format=rgba", "-f", "rawvideo", "-"]).output().unwrap();
    let pictures: Vec<&[u8]> = out.stdout.chunks_exact(100 * 100 * 4).collect();
    assert!(pictures.len() > 10, "{}", pictures.len());
    for (at, seen) in pictures.iter().enumerate() {
        let alpha = |x: usize, y: usize| seen[(y * 100 + x) * 4 + 3];
        assert_eq!((alpha(3, 3), alpha(50, 50)), (0, 255), "picture {at}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_is_kept_converted_or_refused_by_what_it_holds() {
    let (dir, server, c) = served("picture", "1", None).await;
    let at = |name: &str| dir.join(name).to_str().unwrap().to_string();
    ffmpeg(&["-f", "lavfi", "-i", "testsrc=size=640x360:rate=5", "-t", "20", &at("long.gif")]);
    ffmpeg(&["-f", "lavfi", "-i", "testsrc=size=640x360:rate=10", "-t", "2", "-c:v", "libwebp_anim", "-loop", "0", &at("moving.webp")]);
    ffmpeg(&["-f", "lavfi", "-i", "testsrc=size=64x36:rate=10", "-t", "20", "-c:v", "libwebp_anim", &at("long.webp")]);
    fs::copy(at("moving.webp"), at("odd.jpg")).unwrap();
    silent(&dir, "short.mp4", "320x180", 10, 2);
    fs::copy(at("short.mp4"), at("video.webp")).unwrap();
    for name in ["still.png", "still.jpg", "still.webp", "still.gif"] {
        ffmpeg(&["-i", &at("short.mp4"), "-frames:v", "1", &at(name)]);
    }
    // A phone's photo with its preview, or a second exposure, in the same file.
    ffmpeg(&["-i", &at("short.mp4"), "-frames:v", "1", "-s", "64x36", &at("small.jpg")]);
    for (name, second) in [("preview.jpg", "small.jpg"), ("twice.jpg", "still.jpg")] {
        fs::write(at(name), [fs::read(at("still.jpg")).unwrap(), fs::read(at(second)).unwrap()].concat()).unwrap();
    }
    // Moving, but its picture data is damaged.
    let mut broken = fs::read(at("short.mp4")).unwrap();
    let from = broken.windows(4).position(|w| w == b"mdat").unwrap() + 4;
    broken[from..].fill(0);
    fs::write(at("broken.webp"), broken).unwrap();
    fs::write(at("page.webp"), "<!doctype html><title>Sign in</title>").unwrap();

    let kept = finish(&c, picture(&dir, &server, "long.gif")).await;
    assert_eq!((kept.state, &kept.destination), (State::Completed, &dir.join("in").join("long.gif")), "{kept:?}");
    assert_eq!(fs::read(&kept.destination).unwrap(), fs::read(at("long.gif")).unwrap());

    for (name, width) in [("moving.webp", 480), ("odd.jpg", 480), ("video.webp", 320)] {
        let t = finish(&c, picture(&dir, &server, name)).await;
        assert_eq!(t.state, State::Completed, "{name}: {t:?}");
        assert_eq!((codecs(&t.destination), loops(&t.destination)), (vec!["gif".to_string()], true), "{name}");
        let made = frames(&t.destination);
        assert!(made.0 == width && made.2.abs_diff(20) <= 1, "{name}: {made:?}");
    }
    let (still, other) = ("This picture doesn't move.", "This link isn't a picture Syphon can save as a GIF.");
    for (name, message) in [("still.png", still), ("still.jpg", still), ("still.webp", still), ("still.gif", still), ("preview.jpg", still), ("twice.jpg", still), ("long.webp", "GIFs can be up to 15 seconds."), ("page.webp", other)] {
        let t = finish(&c, picture(&dir, &server, name)).await;
        assert_eq!((t.state, t.message.as_str(), t.destination.exists()), (State::Failed, message, false), "{name}: {t:?}");
    }
    let broken = finish(&c, picture(&dir, &server, "broken.webp")).await;
    assert_eq!((broken.state, broken.destination.exists()), (State::Failed, false), "{broken:?}");
    let gone = finish(&c, picture(&dir, &server, "gone.webp")).await;
    assert_eq!((gone.state, gone.diagnostic.as_deref()), (State::Failed, Some("HTTP 404")), "{gone:?}");
    assert_eq!(scratch(&dir), Vec::<PathBuf>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_can_be_stopped_resumed_and_removed() {
    let (dir, server, c) = served("picture-stop", "1", Some(Duration::from_millis(100))).await;
    ffmpeg(&["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=10", "-t", "5", dir.join("big.gif").to_str().unwrap()]);
    let id = c.accept(picture(&dir, &server, "big.gif")).unwrap().task_id;
    let begun = |id| {
        let c = c.clone();
        async move {
            while c.get(id).unwrap().received == 0 {
                assert_ne!(c.get(id).unwrap().state, State::Failed, "{:?}", c.get(id));
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    };
    begun(id).await;
    c.pause(id, false).await;
    let t = c.get(id).unwrap();
    assert_eq!((t.state, t.restart_required), (State::Paused, false), "{t:?}");
    c.resume(id).unwrap();
    c.wait_idle(id).await;
    let t = c.get(id).unwrap();
    assert_eq!(t.state, State::Completed, "{t:?}");
    assert_eq!(fs::read(&t.destination).unwrap(), fs::read(dir.join("big.gif")).unwrap());

    let id = c.accept(picture(&dir, &server, "big.gif")).unwrap().task_id;
    begun(id).await;
    c.pause(id, false).await;
    c.remove(id, true).await.unwrap();
    assert_eq!(scratch(&dir), Vec::<PathBuf>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_sends_its_sign_in() {
    let (dir, server, c) = served("picture-signed", "1", None).await;
    ffmpeg(&["-f", "lavfi", "-i", "testsrc=size=64x36:rate=5", "-t", "1", dir.join("mine.gif").to_str().unwrap()]);
    let plain = picture(&dir, &server, "mine.gif");
    let cookie = Cookie { name: "session".into(), value: "topsecretvalue".into(), domain: "127.0.0.1".into(), path: "/".into(), secure: false, host_only: true, expires: None };
    let context = RequestContext { url: plain.url.clone(), referrer: None, user_agent: None, cookies: vec![cookie] };
    let t = finish(&c, BrowserDownload { context: Some(context), ..plain }).await;
    assert_eq!(t.state, State::Completed, "{t:?}");
    let heads = server.heads.lock().unwrap();
    assert!(!heads.is_empty() && heads.iter().all(|h| h.contains("cookie: session=topsecretvalue")), "{heads:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_direct_video_that_needs_its_sign_in_still_becomes_a_gif() {
    let fake = fake_page(2, serde_json::Value::Null);
    let (dir, c) = fake.open("gif-private", TransferOptions::default()).await;
    // Refuses everyone who comes without the sign-in, as FFmpeg does.
    let server = start(Behavior { status: Some(403), ..Behavior::new(1) }, 0).await;
    let plain = request(&dir, &server, "private.mp4", "gif");
    let context = RequestContext { url: plain.url.clone(), referrer: None, user_agent: None, cookies: Vec::new() };
    let t = finish(&c, BrowserDownload { context: Some(context), ..plain }).await;
    assert_eq!((t.state, codecs(&t.destination)), (State::Completed, vec!["gif".to_string()]), "{t:?}");
    assert!(fake.downloads()[0].contains(&"--cookies".to_string()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_page_gif_can_be_stopped_resumed_and_removed() {
    let fake = fake_page(2, serde_json::json!(2));
    let script = fs::read(fake.dir.join("fake.json")).unwrap();
    let mut slow: serde_json::Value = serde_json::from_slice(&script).unwrap();
    slow["download"]["sleep_ms"] = 60000.into();
    let slow = slow.to_string();
    fs::write(fake.dir.join("fake.json"), &slow).unwrap();
    let (dir, c) = fake.open("page-gif-stop", TransferOptions::default()).await;
    let id = c.accept(page_gif(&dir)).unwrap().task_id;
    downloading(&c, id, "gif").await;
    c.pause(id, false).await;
    fs::write(fake.dir.join("fake.json"), &script).unwrap();
    c.resume(id).unwrap();
    c.wait_idle(id).await;
    assert_eq!((c.get(id).unwrap().state, scratch(&dir)), (State::Completed, Vec::new()), "{:?}", c.get(id));
    fs::write(fake.dir.join("fake.json"), &slow).unwrap();
    let id = c.accept(page_gif(&dir)).unwrap().task_id;
    downloading(&c, id, "gif").await;
    c.pause(id, false).await;
    c.remove(id, true).await.unwrap();
    assert_eq!(scratch(&dir), Vec::<PathBuf>::new());
}
