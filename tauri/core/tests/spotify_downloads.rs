use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use syphon_coordinator::media::{Lookup, Tool};
use syphon_coordinator::*;
use syphon_engine::testserver::{start, Behavior, Server};
use uuid::Uuid;

const ART: &str = "https://i.scdn.co/image/abcdef0123456789abcdef01";
const PICTURE: &str = "image/abcdef0123456789abcdef01";
const NO_ART: &str = "Spotify artwork could not be downloaded. Resume to try again.";

fn ffmpeg(args: &[&str]) {
    let program = Lookup::from_environment().find(Tool::Ffmpeg).unwrap();
    let done = std::process::Command::new(program).args(["-v", "error", "-y"]).args(args).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
}

fn probe(file: &Path) -> Value {
    let program = Lookup::from_environment().find(Tool::Ffprobe).unwrap();
    let out = std::process::Command::new(program).args(["-v", "error", "-show_entries", "stream=codec_type:format_tags", "-of", "json"]).arg(file).output().unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

fn has_cover(file: &Path) -> bool {
    probe(file)["streams"].as_array().unwrap().iter().any(|s| s["codec_type"] == "video")
}

/// A stand-in yt-dlp that "downloads" a real one-second tone, and a local Spotify artwork host.
struct Rig {
    dir: PathBuf,
    c: Coordinator,
    _server: Server,
}

impl Rig {
    /// `seconds` is what the video page claims; the track is 10 seconds long.
    async fn new(seconds: f64) -> Self {
        let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("spotify-dl-{}", Uuid::new_v4().simple()));
        let tools = dir.join("tools");
        let site = dir.join("site");
        fs::create_dir_all(&tools).unwrap();
        fs::create_dir_all(site.join("image")).unwrap();
        for name in ["yt-dlp.exe", "node.exe"] {
            fs::copy(env!("CARGO_BIN_EXE_fake-media-tool"), tools.join(name)).unwrap();
        }
        ffmpeg(&["-f", "lavfi", "-i", "color=red:s=64x64", "-frames:v", "1", "-f", "image2", site.join(PICTURE).to_str().unwrap()]);
        let server = start(Behavior::folder(site), 0).await;
        let base = reqwest::Url::parse(&format!("http://{}/", server.addr)).unwrap();
        let c = Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap();
        c.use_media_tools(Lookup { directory: Some(tools), ..Lookup::from_environment() });
        c.use_spotify(Spotify::local(base.clone(), base));
        let rig = Self { dir, c, _server: server };
        rig.video(seconds, "mp3");
        rig
    }

    fn video(&self, seconds: f64, format: &str) {
        let tone = self.dir.join(format!("tone.{format}"));
        if !tone.exists() {
            ffmpeg(&["-f", "lavfi", "-i", "sine=frequency=440", "-t", "1", tone.to_str().unwrap()]);
        }
        let info = json!({ "title": "Upload", "duration": seconds, "formats": [{ "format_id": "137", "vcodec": "avc1", "acodec": "none", "ext": "mp4", "height": 1080, "width": 1920 }] });
        let script = json!({ "stdout": info.to_string(), "download": { "write": { "ext": format, "from": tone } } });
        fs::write(self.dir.join("tools").join("fake.json"), script.to_string()).unwrap();
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.dir.join("tools").join("calls.jsonl")).unwrap()
    }

    async fn finish(&self, id: Uuid) -> Task {
        self.c.wait_idle(id).await;
        self.c.get(id).unwrap()
    }

    async fn download(&self, matched: &MusicMatch, format: &str) -> Task {
        let task = self.c.queue_spotify_track(matched, &self.dir.join("music"), format, true).unwrap();
        self.finish(task.id).await
    }
}

fn matched(title: &str, artist: &str) -> MusicMatch {
    let track = serde_json::from_value(json!({ "Title": title, "Artist": artist, "DurationMs": 10000, "Artwork": ART, "Album": "The Record", "AlbumArtist": "The Band",
        "ReleaseDate": "2020-05-01", "TrackNumber": "3", "DiscNumber": "1", "SpotifyUrl": "https://open.spotify.com/track/1111111111111111111111", "Explicit": true })).unwrap();
    MusicMatch { track, video: reqwest::Url::parse("https://www.youtube.com/watch?v=abcdefghijk").unwrap(), video_title: "Upload".into(), video_seconds: 10.0 }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_track_is_saved_with_its_cover_and_tags() {
    let rig = Rig::new(10.0).await;
    let task = rig.download(&matched("Song A", "The\nBand"), "mp3").await;
    assert_eq!(task.state, State::Completed, "{task:?}");
    assert_eq!(task.destination, rig.dir.join("music").join("The_Band - Song A.mp3"));
    assert!(has_cover(&task.destination));
    let tags = probe(&task.destination)["format"]["tags"].clone();
    for (key, value) in [("title", "Song A"), ("artist", "TheBand"), ("album", "The Record"), ("album_artist", "The Band"), ("date", "2020-05-01"), ("spotify_release_date", "2020-05-01"),
        ("track", "3"), ("disc", "1"), ("spotify_url", "https://open.spotify.com/track/1111111111111111111111"), ("spotify_duration_ms", "10000"), ("explicit", "1")] {
        assert_eq!(tags[key], value, "{key} in {tags}");
    }
    assert!(!rig.calls().contains("--embed-thumbnail"), "{}", rig.calls());
    let leftovers: Vec<_> = fs::read_dir(rig.dir.join("music")).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(leftovers.len(), 1, "{leftovers:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_format_completes_and_three_carry_the_cover() {
    let rig = Rig::new(10.0).await;
    for (format, cover) in [("mp3", true), ("m4a", true), ("flac", true), ("wav", false), ("opus", false)] {
        rig.video(10.0, format);
        let task = rig.download(&matched("CON", "The Band"), format).await;
        assert_eq!(task.state, State::Completed, "{format}: {task:?}");
        assert_eq!(task.destination.file_name().unwrap().to_str().unwrap(), format!("The Band - CON.{format}"));
        assert_eq!(has_cover(&task.destination), cover, "{format}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_changed_length_is_refused_until_the_video_is_approved() {
    let rig = Rig::new(19.0).await;
    let album = Album { title: "The Record".into(), tracks: Vec::new(), artwork: Some(ART.into()), kind: "album".into(), artist: None, release_date: None };
    let tasks = rig.c.queue_spotify_collection(&album, &[matched("Song A", "The Band")], &[], "https://open.spotify.com/album/x", &rig.dir.join("music"), "mp3", true).unwrap();
    let failed = rig.finish(tasks[0].id).await;
    assert_eq!((failed.state, failed.message.as_str()), (State::Failed, "The matched video's duration changed. Find the Spotify track match again."), "{failed:?}");

    rig.c.replace_failed_spotify_source(failed.id, &reqwest::Url::parse("https://youtu.be/abcdefghijk").unwrap()).unwrap();
    let done = rig.finish(failed.id).await;
    assert_eq!(done.state, State::Completed, "{done:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cover_that_is_not_a_jpeg_fails_the_track_until_resumed() {
    let rig = Rig::new(10.0).await;
    let picture = rig.dir.join("site").join(PICTURE);
    let jpeg = fs::read(&picture).unwrap();
    fs::write(&picture, b"\x89PNG....").unwrap();
    let failed = rig.download(&matched("Song A", "The Band"), "mp3").await;
    assert_eq!((failed.state, failed.message.as_str()), (State::Failed, NO_ART), "{failed:?}");

    fs::write(&picture, jpeg).unwrap();
    rig.c.resume(failed.id).unwrap();
    let done = rig.finish(failed.id).await;
    assert_eq!(done.state, State::Completed, "{done:?}");
    assert!(has_cover(&done.destination));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_collection_is_one_group_in_its_own_folder() {
    let rig = Rig::new(10.0).await;
    let album = Album { title: "The Record".into(), tracks: Vec::new(), artwork: Some(ART.into()), kind: "album".into(), artist: None, release_date: None };
    let root = rig.dir.join("music");
    let source = "https://open.spotify.com/album/2222222222222222222222";
    let none = rig.c.queue_spotify_collection(&album, &[], &["Song C".into()], source, &root, "mp3", false);
    assert_eq!(none.unwrap_err(), "No matching audio streams could be found for the selected tracks.");
    assert!(!root.exists());

    let matches = [matched("Song A", "The Band"), matched("Song B", "The Band")];
    let tasks = rig.c.queue_spotify_collection(&album, &matches, &["Song C".into()], source, &root, "mp3", false).unwrap();
    assert_eq!(tasks.len(), 2);
    let group = tasks[0].spotify_collection.clone().unwrap();
    assert_eq!((group.name.as_str(), group.track_count, group.unmatched.clone(), group.source_url.as_deref()), ("The Record", 3, vec!["Song C".to_string()], Some(source)));
    assert_eq!(tasks[1].spotify_collection.as_ref().unwrap().id, group.id);
    assert!(tasks.iter().all(|t| t.state == State::Paused && t.destination.parent().unwrap() == root.join("The Record") && t.spotify_track.is_some()));
}
