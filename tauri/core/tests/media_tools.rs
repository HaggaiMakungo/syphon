use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use syphon_coordinator::media::{run, Classifier, Lookup, MediaError, Tool};
use syphon_engine::Failure;
use tokio_util::sync::CancellationToken;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("media-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn touch(dir: &Path, name: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let file = dir.join(name);
    std::fs::write(&file, b"x").unwrap();
    file
}

/// A copy of the stand-in tool that behaves as `script` says.
fn fake(name: &str, script: serde_json::Value) -> (PathBuf, PathBuf) {
    let dir = temp(name);
    let exe = dir.join("fake-media-tool.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_fake-media-tool"), &exe).unwrap();
    std::fs::write(dir.join("fake.json"), script.to_string()).unwrap();
    (dir, exe)
}

async fn plain(exe: &Path, args: &[&str]) -> Result<String, MediaError> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    run(exe, Tool::YtDlp, &args, None, &CancellationToken::new(), Duration::from_secs(30)).await
}

fn running(pid: &str) -> bool {
    let list = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]).output().unwrap();
    String::from_utf8_lossy(&list.stdout).contains(&format!("\"{pid}\""))
}

async fn written(file: &Path) -> String {
    let started = Instant::now();
    loop {
        match std::fs::read_to_string(file) {
            Ok(text) if text.ends_with('\n') => return text.trim().to_string(),
            _ => {}
        }
        assert!(started.elapsed() < Duration::from_secs(20), "{} never written", file.display());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[test]
fn tools_are_found_in_the_order_a_development_build_uses() {
    let root = temp("lookup");
    let (directory, base, fixed, path) = (root.join("directory"), root.join("app/bin"), root.join("fixed"), root.join("path"));
    let mut lookup = Lookup { directory: Some(directory.clone()), base: base.clone(), fixed: vec![fixed.clone()], path: vec![path.clone()] };
    let ancestor = root.join("app/.tools/media");
    let places = [path, ancestor, fixed, base.clone(), directory];
    for place in places {
        let expected = touch(&place, "ffmpeg.exe");
        assert_eq!(lookup.find(Tool::Ffmpeg).unwrap(), expected);
    }
    lookup.directory = None;
    assert_eq!(lookup.find(Tool::Ffmpeg).unwrap(), base.join("ffmpeg.exe"));
}

#[test]
fn bundled_tools_folder_takes_priority_over_base_fixed_and_path() {
    let root = temp("bundled");
    let base = root.join("install");
    let bundled = base.join("tools");
    let fixed = root.join("fixed");
    let path = root.join("path");
    touch(&fixed, "yt-dlp.exe");
    touch(&path, "yt-dlp.exe");
    touch(&base, "yt-dlp.exe");
    let expected = touch(&bundled, "yt-dlp.exe");
    let lookup = Lookup { directory: None, base, fixed: vec![fixed], path: vec![path] };
    assert_eq!(lookup.find(Tool::YtDlp).unwrap(), expected);
}

#[test]
fn a_missing_tool_says_what_to_install() {
    let lookup = Lookup { directory: None, base: temp("empty"), fixed: vec![], path: vec![] };
    assert_eq!(lookup.find(Tool::YtDlp).unwrap_err(), "Video page support needs yt-dlp. Run install-youtube.ps1 in the Syphon folder.");
    assert_eq!(lookup.find(Tool::Node).unwrap_err(), "YouTube support needs Node.js 22 or later. Install it or place node.exe on PATH.");
    assert_eq!(lookup.find(Tool::Ffprobe).unwrap_err(), "ffprobe is required for media processing. Install FFmpeg and FFprobe, or set SYPHON_MEDIA_DIRECTORY to their folder.");
}

fn classified(chunks: &[&str]) -> MediaError {
    let mut classifier = Classifier::default();
    for chunk in chunks {
        classifier.observe(chunk);
    }
    classifier.failure(Tool::YtDlp, 1)
}

#[test]
fn tool_output_becomes_a_fixed_explanation() {
    let forbidden = classified(&["ERROR: unable to download: HTTP Error 403: Forbidden https://secret.example/token"]);
    assert_eq!((forbidden.category.as_str(), forbidden.message.as_str()), ("http-403", "The media server returned HTTP 403 and refused access. Refresh the source link; if it persists, check access on the original site."));
    assert!(!forbidden.transient());
    assert_eq!(forbidden.diagnostic().unwrap(), "Tool: yt-dlp · Exit code: 1 · Category: http-403");
    let bot = classified(&["Sign in to confirm you're not a bot", "connection timed out"]);
    let account = classified(&["Please sign in to view this video"]);
    assert_eq!(bot.category, "bot-check");
    assert_eq!(account.category, "account-required");
    assert_eq!(bot.message, account.message);
    assert_eq!(classified(&["This video is DRM pro", "tected"]).category, "protected-media");
    assert!(classified(&["HTTP Error 503"]).transient());
    assert!(classified(&["Connection reset by peer"]).transient());
    let unknown = classified(&["something odd"]);
    assert_eq!(unknown.category, "unclassified");
    assert_eq!(unknown.message, "yt-dlp stopped with exit code 1. No recognized error was reported. Check the source on its website and update the media tools before retrying.");
}

#[test]
fn a_tool_failure_keeps_its_category_for_the_task() {
    let error = classified(&["HTTP Error 502"]).into_download_error();
    assert_eq!((error.failure, error.transient, error.code.as_deref()), (Failure::MediaTool, true, Some("server")));
    assert_eq!(error.diagnostic.as_deref(), Some("Tool: yt-dlp · Exit code: 1 · Category: server"));
}

#[tokio::test]
async fn output_is_returned_and_arguments_arrive_unchanged() {
    let (dir, exe) = fake("echo", serde_json::json!({ "stdout": "{\"ok\":true}" }));
    assert_eq!(plain(&exe, &["--", "a b", "x&y\"z"]).await.unwrap(), "{\"ok\":true}");
    let call: Vec<String> = serde_json::from_str(std::fs::read_to_string(dir.join("calls.jsonl")).unwrap().trim()).unwrap();
    assert_eq!(call, ["--", "a b", "x&y\"z"]);
}

#[tokio::test]
async fn progress_arrives_line_by_line() {
    let (_, exe) = fake("lines", serde_json::json!({ "lines": ["total_size=100", "phase=finishing"] }));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let lines: Box<dyn FnMut(&str) + Send> = Box::new(move |line: &str| log.lock().unwrap().push(line.to_string()));
    run(&exe, Tool::Ffmpeg, &[], Some(lines), &CancellationToken::new(), Duration::from_secs(30)).await.unwrap();
    assert_eq!(*seen.lock().unwrap(), ["total_size=100", "phase=finishing"]);
}

#[tokio::test]
async fn a_failing_tool_never_shows_its_own_words() {
    let (_, exe) = fake("fail", serde_json::json!({ "stderr": "HTTP Error 404 https://example.com/?key=hunter2", "exit": 1 }));
    let error = plain(&exe, &[]).await.unwrap_err();
    assert_eq!((error.category.as_str(), error.exit_code), ("http-404", Some(1)));
    assert!(!format!("{error:?}").contains("hunter2"));
}

#[tokio::test]
async fn oversized_output_is_refused() {
    let (_, exe) = fake("huge", serde_json::json!({ "stdout_bytes": 3 * 1024 * 1024, "sleep_ms": 60000 }));
    let started = Instant::now();
    assert_eq!(plain(&exe, &[]).await.unwrap_err().message, "Media inspection exceeded its response limit.");
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_ends_the_whole_process_tree() {
    let (dir, exe) = fake("tree", serde_json::json!({ "child_sleep_ms": 60000, "sleep_ms": 60000 }));
    let cancel = CancellationToken::new();
    let job = {
        let (exe, cancel) = (exe.clone(), cancel.clone());
        tokio::spawn(async move { run(&exe, Tool::YtDlp, &[], None, &cancel, Duration::from_secs(120)).await })
    };
    let (parent, child) = (written(&dir.join("pid.txt")).await, written(&dir.join("child.txt")).await);
    assert!(running(&parent) && running(&child));
    let started = Instant::now();
    cancel.cancel();
    let error = job.await.unwrap().unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(error.into_download_error().failure, Failure::Cancelled);
    while running(&parent) || running(&child) {
        assert!(started.elapsed() < Duration::from_secs(10), "a tool process outlived its job");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_job_that_takes_too_long_is_stopped() {
    let (_, exe) = fake("slow", serde_json::json!({ "sleep_ms": 60000 }));
    let started = Instant::now();
    let error = run(&exe, Tool::Ffmpeg, &[], None, &CancellationToken::new(), Duration::from_secs(1)).await.unwrap_err();
    assert_eq!(error.category, "timeout");
    assert!(!error.transient());
    assert!(started.elapsed() < Duration::from_secs(10));
}
