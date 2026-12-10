use std::fs;
use std::path::{Path, PathBuf};
use syphon_coordinator::media::Lookup;
use syphon_coordinator::*;
use uuid::Uuid;

const COLLECTION: Uuid = Uuid::from_u128(0x33333333_3333_3333_3333_333333333333);

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("collections-{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(dir.join("store")).unwrap();
    dir
}

/// Saves the C# collection record once per state, then opens the coordinator on them.
async fn open_with(dir: &Path, states: &[State]) -> (Coordinator, Vec<Uuid>) {
    let mut ids = Vec::new();
    {
        let store = Store::open(&dir.join("store")).unwrap();
        for (index, state) in states.iter().enumerate() {
            let mut task: Task = serde_json::from_str(include_str!("fixtures/csharp-collection-task.json")).unwrap();
            task.id = Uuid::new_v4();
            task.destination = dir.join(format!("{index}.mp3"));
            task.part_path = dir.join(format!(".{index}.mp3.syphon-part"));
            task.state = *state;
            task.approved_spotify_version = false;
            task.committed = 7;
            store.save(&task).unwrap();
            ids.push(task.id);
        }
    }
    let c = Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap();
    // A restarted track runs at once here; it must find no yt-dlp that could reach the internet.
    c.use_media_tools(Lookup { directory: None, base: dir.join("no-tools"), fixed: Vec::new(), path: Vec::new() });
    (c, ids)
}

fn group(c: &Coordinator, id: Uuid) -> SpotifyCollection {
    c.get(id).unwrap().spotify_collection.unwrap()
}

#[tokio::test]
async fn resolving_an_unmatched_title_updates_every_member() {
    let dir = temp("resolve");
    let (c, ids) = open_with(&dir, &[State::Failed, State::Failed, State::Failed]).await;
    c.resolve_unmatched(COLLECTION, "SONG b", true).unwrap();
    for id in &ids {
        assert_eq!(group(&c, *id).unmatched, ["Song C"]);
        assert_eq!(group(&c, *id).track_count, 3);
    }
    c.resolve_unmatched(COLLECTION, "Song C", true).unwrap();
    c.shrink_collection(COLLECTION).unwrap();
    assert_eq!(group(&c, ids[0]).track_count, 3);
}

#[tokio::test]
async fn keeping_a_reviewed_title_keeps_the_track_count() {
    let dir = temp("keep");
    let (c, ids) = open_with(&dir, &[State::Failed]).await;
    c.resolve_unmatched(COLLECTION, "Song B", false).unwrap();
    assert_eq!(group(&c, ids[0]).track_count, 4);
    c.shrink_collection(COLLECTION).unwrap();
    assert_eq!(group(&c, ids[0]).track_count, 3);
}

#[tokio::test]
async fn a_replacement_link_restarts_only_a_failed_member() {
    let dir = temp("replace");
    let (c, ids) = open_with(&dir, &[State::Failed, State::Completed]).await;
    let video = reqwest::Url::parse("https://youtu.be/abcdefghijk?si=x").unwrap();
    let part = c.get(ids[0]).unwrap().part_path;
    fs::write(&part, b"partial").unwrap();

    assert_eq!(c.replace_failed_spotify_source(ids[1], &video).unwrap_err(), "This download is already complete.");
    let other = reqwest::Url::parse("https://example.com/watch?v=abcdefghijk").unwrap();
    assert_eq!(c.replace_failed_spotify_source(ids[0], &other).unwrap_err(), "Choose a YouTube video link.");

    c.replace_failed_spotify_source(ids[0], &video).unwrap();
    // It starts again at once, and gets as far as looking for yt-dlp, which this test does not have.
    c.wait_idle(ids[0]).await;
    let task = c.get(ids[0]).unwrap();
    assert_eq!(task.url, "https://www.youtube.com/watch?v=abcdefghijk");
    assert!(task.approved_spotify_version);
    assert_eq!((task.committed, task.state), (0, State::Failed));
    assert!(task.message.contains("needs yt-dlp"), "{task:?}");
    assert!(!part.exists());
}

#[tokio::test]
async fn a_track_the_csharp_app_left_paused_resumes() {
    let dir = temp("resume");
    let (c, ids) = open_with(&dir, &[State::Paused]).await;
    c.resume(ids[0]).unwrap();
    c.wait_idle(ids[0]).await;
    // It got as far as looking for yt-dlp, which this test does not have.
    let task = c.get(ids[0]).unwrap();
    assert!(task.message.contains("needs yt-dlp"), "{task:?}");
}

#[tokio::test]
async fn only_a_failed_spotify_track_takes_a_replacement_link() {
    let dir = temp("paused");
    let (c, ids) = open_with(&dir, &[State::Paused]).await;
    let video = reqwest::Url::parse("https://youtu.be/abcdefghijk").unwrap();
    assert_eq!(c.replace_failed_spotify_source(ids[0], &video).unwrap_err(), "Only a failed Spotify collection track can use a replacement link.");
}
