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
