use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use syphon_coordinator::media::{Lookup, Tool};
use syphon_coordinator::*;
use syphon_engine::testserver::{start, Behavior, Server};
use tokio_util::sync::CancellationToken;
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

    /// Makes the video page offer sound, as a page chosen during review must.
    fn audible(&self) {
        let path = self.dir.join("tools").join("fake.json");
        let script = fs::read_to_string(&path).unwrap().replace("\\\"acodec\\\":\\\"none\\\"", "\\\"acodec\\\":\\\"aac\\\"");
        fs::write(path, script).unwrap();
    }

    /// Two tracks queued but not started, and one title nothing was found for.
    fn collection(&self) -> (Uuid, Vec<Task>) {
        let album = Album { title: "The Record".into(), tracks: Vec::new(), artwork: Some(ART.into()), kind: "album".into(), artist: None, release_date: None };
        let tasks = self.c.queue_spotify_collection(&album, &[matched("Song A", "The Band")], &["Song C".into()], "https://open.spotify.com/album/2222222222222222222222", &self.dir.join("music"), "mp3", false).unwrap();
        (tasks[0].spotify_collection.as_ref().unwrap().id, tasks)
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

/// An album with nothing to match by title, so nothing is asked of Spotify.
fn bare() -> Album {
    Album { title: "The Record".into(), tracks: Vec::new(), artwork: None, kind: "album".into(), artist: Some("The Band".into()), release_date: None }
}

fn video() -> reqwest::Url {
    reqwest::Url::parse("https://youtu.be/ccccccccccc").unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn review_lists_failed_tracks_first_and_approving_both_completes_them() {
    // The page claims 19 seconds for a 10 second track, so the first attempt fails.
    let rig = Rig::new(19.0).await;
    let (collection, tasks) = rig.collection();
    rig.c.resume(tasks[0].id).unwrap();
    rig.finish(tasks[0].id).await;
    rig.audible();

    let review = rig.c.review(collection).unwrap();
    assert_eq!((review.name.as_str(), review.source_url.as_deref()), ("The Record", Some("https://open.spotify.com/album/2222222222222222222222")));
    let seen: Vec<_> = review.items.iter().map(|i| (i.failed_task, i.title.as_str(), i.artist.as_str(), i.duration_ms, i.unmatched)).collect();
    assert_eq!(seen, [(Some(tasks[0].id), "Song A", "The Band", Some(10_000), false), (None, "Song C", "The Band", None, true)]);
    assert_eq!(review.items[0].reason.as_deref(), Some("The matched video's duration changed. Find the Spotify track match again."));
    assert_eq!(review.items[1].reason.as_deref(), Some("No automatic YouTube match within \u{b1}5s"));
    assert!(rig.c.review(Uuid::new_v4()).is_none());

    let cancel = CancellationToken::new();
    rig.c.approve(collection, &review.items[0], &video(), None, &cancel).await.unwrap();
    let done = rig.finish(tasks[0].id).await;
    assert_eq!((done.state, done.url.as_str(), done.approved_spotify_version), (State::Completed, "https://www.youtube.com/watch?v=ccccccccccc", true), "{done:?}");

    rig.c.approve(collection, &review.items[1], &video(), Some(&bare()), &cancel).await.unwrap();
    let added = rig.c.tasks().into_iter().find(|t| t.id != tasks[0].id).unwrap();
    let added = rig.finish(added.id).await;
    assert_eq!(added.state, State::Completed, "{added:?}");
    let track = added.spotify_track.clone().unwrap();
    assert_eq!((track.title.as_str(), track.duration_ms, track.artwork.as_str(), track.album.as_deref(), track.primary_artist.as_deref()), ("Song C", 19_000, ART, Some("The Record"), Some("The Band")));
    assert!(added.approved_spotify_version);
    assert_eq!(added.destination.parent(), done.destination.parent());
    for task in rig.c.tasks() {
        let group = task.spotify_collection.unwrap();
        assert_eq!((group.unmatched.len(), group.track_count), (0, 2));
    }
    assert!(rig.c.review(collection).unwrap().items.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn skipping_removes_the_track_and_expects_one_fewer() {
    let rig = Rig::new(10.0).await;
    let (collection, tasks) = rig.collection();
    let other = rig.c.queue_spotify_track(&matched("Alone", "The Band"), &rig.dir.join("music"), "mp3", false).unwrap();
    rig.c.pause(tasks[0].id, true).await;
    fs::create_dir_all(tasks[0].part_path.parent().unwrap()).unwrap();
    fs::write(&tasks[0].part_path, b"partial").unwrap();

    let review = rig.c.review(collection).unwrap();
    assert_eq!(review.items.len(), 2, "a cancelled track is reviewed too");
    rig.c.skip(collection, &review.items[1]).await.unwrap();
    let group = rig.c.get(tasks[0].id).unwrap().spotify_collection.unwrap();
    assert_eq!((group.unmatched.len(), group.track_count), (0, 1));

    rig.c.skip(collection, &review.items[0]).await.unwrap();
    assert!(rig.c.get(tasks[0].id).is_none() && !tasks[0].part_path.exists());
    assert!(rig.c.get(other.id).is_some());
    assert!(rig.c.review(collection).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_that_is_not_one_video_with_sound_is_refused() {
    let rig = Rig::new(10.0).await;
    let (collection, _tasks) = rig.collection();
    let item = rig.c.review(collection).unwrap().items.remove(0);
    let cancel = CancellationToken::new();
    for bad in ["https://www.youtube.com/playlist?list=PL1234567890", "https://example.com/watch?v=ccccccccccc", "http://youtu.be/ccccccccccc"] {
        let link = reqwest::Url::parse(bad).unwrap();
        assert_eq!(rig.c.approve(collection, &item, &link, Some(&bare()), &cancel).await.unwrap_err(), "Paste an individual YouTube watch link first.", "{bad}");
    }
    assert_eq!(rig.c.approve(collection, &item, &video(), Some(&bare()), &cancel).await.unwrap_err(), "This video does not expose audio and a duration.");
    assert_eq!(rig.c.approve(Uuid::new_v4(), &item, &video(), Some(&bare()), &cancel).await.unwrap_err(), "Spotify collection could not be found.");
    assert_eq!(rig.c.tasks().len(), 1);
    assert_eq!(rig.c.tasks()[0].spotify_collection.as_ref().unwrap().unmatched, ["Song C"]);
}

fn playlist(names: &[&str]) -> (Album, Vec<MusicMatch>) {
    let link = |i: usize| format!("https://open.spotify.com/track/{}", (i + 1).to_string().repeat(22));
    let tracks = names.iter().enumerate()
        .map(|(i, name)| AlbumTrack { title: name.to_string(), url: link(i), artist: "The Band".into(), duration_ms: 10000, track_number: None, disc_number: None, explicit: None })
        .collect();
    let matches = names.iter().enumerate()
        .map(|(i, name)| {
            let mut found = matched(name, "The Band");
            found.track.spotify_url = Some(link(i));
            found
        })
        .collect();
    (Album { title: "Road Trip".into(), tracks, artwork: Some(ART.into()), kind: "playlist".into(), artist: None, release_date: None }, matches)
}

/// The filenames a playlist file lists, in its order.
fn listed(folder: &std::path::Path) -> Vec<String> {
    let text = fs::read_to_string(folder.join("Road Trip.m3u8")).unwrap();
    text.lines().filter(|l| !l.starts_with('#')).map(String::from).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_playlist_file_follows_the_playlist_not_the_order_of_downloading() {
    let rig = Rig::new(10.0).await;
    // Alphabetical order is the reverse of the playlist's.
    let (album, matches) = playlist(&["Zulu", "Mike", "Alpha"]);
    let tasks = rig.c.queue_spotify_collection(&album, &matches, &[], "https://open.spotify.com/playlist/x", &rig.dir.join("music"), "mp3", false).unwrap();
    let folder = tasks[0].destination.parent().unwrap().to_path_buf();
    assert!(!folder.join("Road Trip.m3u8").exists());

    for task in [&tasks[2], &tasks[0]] {
        rig.c.resume(task.id).unwrap();
        assert_eq!(rig.finish(task.id).await.state, State::Completed);
    }
    assert_eq!(listed(&folder), ["The Band - Zulu.mp3", "The Band - Alpha.mp3"]);

    // Clearing a finished track from the list leaves it in the playlist while its file is there.
    rig.c.remove(tasks[2].id, false).await.unwrap();
    rig.c.resume(tasks[1].id).unwrap();
    assert_eq!(rig.finish(tasks[1].id).await.state, State::Completed);
    assert_eq!(listed(&folder), ["The Band - Zulu.mp3", "The Band - Mike.mp3", "The Band - Alpha.mp3"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn playlist_tracks_are_numbered_by_place_only_when_asked() {
    let rig = Rig::new(10.0).await;
    rig.c.number_playlist_files(true);
    let (album, matches) = playlist(&["Zulu", "Mike", "Alpha"]);
    // The middle track is left out; the others keep their places.
    let chosen = [matches[0].clone(), matches[2].clone()];
    let tasks = rig.c.queue_spotify_collection(&album, &chosen, &[], "https://open.spotify.com/playlist/x", &rig.dir.join("music"), "mp3", false).unwrap();
    let names: Vec<_> = tasks.iter().map(|t| t.destination.file_name().unwrap().to_str().unwrap().to_string()).collect();
    assert_eq!(names, ["01 - The Band - Zulu.mp3", "03 - The Band - Alpha.mp3"]);

    // An album is not renamed, and gets no playlist file.
    let (mut album, matches) = playlist(&["Zulu"]);
    (album.kind, album.title) = ("album".into(), "The Record".into());
    let tasks = rig.c.queue_spotify_collection(&album, &matches, &[], "https://open.spotify.com/album/x", &rig.dir.join("music"), "mp3", true).unwrap();
    let done = rig.finish(tasks[0].id).await;
    assert_eq!(done.destination.file_name().unwrap().to_str().unwrap(), "The Band - Zulu.mp3");
    assert!(!done.destination.parent().unwrap().join("The Record.m3u8").exists());
}
