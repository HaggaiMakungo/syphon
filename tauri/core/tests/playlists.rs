use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;
use syphon_coordinator::media::{inspect_playlist, inspect_playlist_within, Lookup, Playlist};
use syphon_coordinator::*;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("playlists-{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn url(text: &str) -> reqwest::Url {
    reqwest::Url::parse(text).unwrap()
}

const LINK: &str = "https://www.youtube.com/playlist?list=PL1";

/// A fake yt-dlp that answers the playlist call with `playlist`, and downloads like a video page.
struct Fake {
    dir: PathBuf,
}

impl Fake {
    fn new(playlist: Value) -> Self {
        let dir = temp("fake");
        for name in ["yt-dlp.exe", "node.exe"] {
            fs::copy(env!("CARGO_BIN_EXE_fake-media-tool"), dir.join(name)).unwrap();
        }
        let video = json!({ "title": "A video", "duration": 10, "formats": [
            { "format_id": "137", "vcodec": "avc1", "acodec": "none", "ext": "mp4", "height": 1080, "width": 1920, "filesize": 5000 }] });
        let mut answer = playlist;
        answer["when"] = json!("playlist?list=");
        fs::write(dir.join("fake.json"), json!({ "stdout": video.to_string(), "download": { "write": { "ext": "mp4", "bytes": 4096 } }, "responses": [answer] }).to_string()).unwrap();
        Self { dir }
    }

    fn lookup(&self) -> Lookup {
        Lookup { directory: Some(self.dir.clone()), ..Lookup::from_environment() }
    }

    fn calls(&self) -> Vec<Vec<String>> {
        let calls = fs::read_to_string(self.dir.join("calls.jsonl")).unwrap_or_default();
        calls.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }
}

fn entries() -> Value {
    json!({ "title": "Road trip", "entries": [
        { "id": "aaaaaaaaaaa", "title": "First", "duration": 61.5 },
        { "id": "bbbbbbbbbbb", "title": "[Private video]" },
        { "id": "ccccccccccc", "title": "Members", "availability": "needs_auth" },
        { "id": "ddddddddddd", "title": "Second" },
    ] })
}

async fn read(fake: &Fake, link: &str) -> Result<Playlist, String> {
    inspect_playlist(&fake.lookup(), &url(link), &CancellationToken::new()).await
}

#[tokio::test]
async fn a_playlist_lists_its_videos() {
    let fake = Fake::new(json!({ "stdout": entries().to_string() }));
    let list = read(&fake, LINK).await.unwrap();
    assert_eq!(list.title, "Road trip");
    let seen: Vec<(usize, &str, Option<&str>)> = list.videos.iter().map(|v| (v.position, v.title.as_str(), v.video_id.as_deref())).collect();
    assert_eq!(seen, [(1, "First", Some("aaaaaaaaaaa")), (2, "[Private video]", None), (3, "Members", None), (4, "Second", Some("ddddddddddd"))]);
    assert_eq!((list.videos[0].duration, list.videos[3].duration), (Some(61.5), None));

    let args = fake.calls()[0].join(" ");
    assert!(args.ends_with(&format!("--yes-playlist --flat-playlist --dump-single-json -- {LINK}")), "{args}");
    assert!(args.contains("--use-extractors youtube:tab,youtube ") && !args.contains("--no-playlist"), "{args}");
}

#[tokio::test]
async fn bad_links_and_answers_are_explained() {
    let fake = Fake::new(json!({ "stdout": "{}" }));
    assert_eq!(read(&fake, "https://www.youtube.com/watch?v=aaaaaaaaaaa").await.unwrap_err(), "Enter a YouTube playlist link.");
    for bad in ["https://www.youtube.com/playlist?list=PL1&list=PL2", "https://www.youtube.com/playlist?list=bad id", "https://www.youtube.com/playlist"] {
        assert_eq!(read(&fake, bad).await.unwrap_err(), "Enter a YouTube playlist link with a valid playlist ID.", "{bad}");
    }
    assert!(fake.calls().is_empty());
    assert_eq!(read(&fake, LINK).await.unwrap_err(), "YouTube did not return playlist entries.");
    let garbled = Fake::new(json!({ "stdout": "<html>" }));
    assert_eq!(read(&garbled, LINK).await.unwrap_err(), "YouTube did not return a readable playlist.");
    let slow = Fake::new(json!({ "sleep_ms": 20_000 }));
    let waited = inspect_playlist_within(&slow.lookup(), &url(LINK), Duration::from_secs(1), &CancellationToken::new()).await;
    assert_eq!(waited.unwrap_err(), "Playlist discovery timed out.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_chosen_videos_are_queued_as_one_group_and_downloaded() {
    let fake = Fake::new(json!({ "stdout": entries().to_string() }));
    let list = read(&fake, LINK).await.unwrap();
    let dir = temp("queue");
    let c = Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap();
    c.use_media_tools(fake.lookup());
    let root = dir.join("in");

    let none: Vec<_> = list.videos.iter().filter(|v| v.video_id.is_none()).cloned().collect();
    assert_eq!(c.queue_playlist(&list, &none, &root, "best", false).unwrap_err(), "Select at least one available video from the playlist.");

    let tasks = c.queue_playlist(&list, &list.videos, &root, "1080", false).unwrap();
    assert_eq!(tasks.len(), 2);
    let group = tasks[0].youtube_playlist.clone().unwrap();
    assert_eq!((group.title.as_str(), group.video_count), ("Road trip", 2));
    for (task, id) in tasks.iter().zip(["aaaaaaaaaaa", "ddddddddddd"]) {
        assert_eq!(task.youtube_playlist.as_ref(), Some(&group));
        assert_eq!(task.url, format!("https://www.youtube.com/watch?v={id}"));
        assert_eq!((task.state, task.youtube_format.as_deref(), task.media_format.as_deref()), (State::Paused, Some("syphon-max-1080"), Some("mp4")));
        assert_eq!(task.destination.parent().unwrap(), root.join("Road trip"));
    }
    assert_eq!(tasks[0].destination.file_name().unwrap(), "First.mp4");

    for task in &tasks {
        c.resume(task.id).unwrap();
        c.wait_idle(task.id).await;
        assert_eq!(c.get(task.id).unwrap().state, State::Completed, "{:?}", c.get(task.id));
    }

    let audio = c.queue_playlist(&list, &list.videos[..1], &root, "mp3", true).unwrap();
    assert_eq!((audio[0].media_format.as_deref(), audio[0].youtube_format.as_deref()), (Some("mp3"), None));
    assert_eq!(audio[0].destination.parent().unwrap(), root.join("Road trip (2)"));
    c.wait_idle(audio[0].id).await;
}

#[test]
fn a_hostile_title_stays_inside_the_folder() {
    let root = temp("hostile");
    let title = format!("..\\..\\{}\u{7}.", "x".repeat(600));
    let folder = unique_subfolder(&root, Some(&title), "YouTube playlist").unwrap();
    assert_eq!(folder.parent().unwrap(), root);
    let name = folder.file_name().unwrap().to_str().unwrap();
    assert!(name.len() <= 80 && !name.ends_with('.') && !name.contains('\u{7}'), "{name:?}");
    for empty in [None, Some("   "), Some("..")] {
        let folder = unique_subfolder(&temp("empty"), empty, "YouTube playlist").unwrap();
        assert_eq!(folder.file_name().unwrap(), "YouTube playlist", "{empty:?}");
    }
    assert_eq!(unique_subfolder(&root, Some("CON"), "x").unwrap().file_name().unwrap(), "_CON");
}
