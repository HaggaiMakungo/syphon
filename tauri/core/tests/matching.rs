use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;
use syphon_coordinator::media::Lookup;
use syphon_coordinator::*;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const A: &str = "aaaaaaaaaaa";
const B: &str = "bbbbbbbbbbb";
const ART: &str = "https://i.scdn.co/image/abcdef0123456789abcdef01";

fn track() -> SpotifyTrack {
    serde_json::from_value(json!({ "Title": "Song A", "Artist": "The Band, Guest", "DurationMs": 201000, "Artwork": ART, "PrimaryArtist": "The Band" })).unwrap()
}

fn entry(id: &str, title: &str, seconds: f64) -> Value {
    json!({ "id": id, "title": title, "channel": "Uploads", "duration": seconds })
}

fn found(entries: &[Value]) -> Value {
    json!({ "stdout": json!({ "entries": entries }).to_string() })
}

fn video(seconds: f64, audio: bool) -> Value {
    json!({ "stdout": json!({ "title": "Inspected", "duration": seconds, "formats": [
        { "format_id": "137", "vcodec": "avc1", "acodec": if audio { "aac" } else { "none" }, "ext": "mp4", "height": 1080, "width": 1920 }] }).to_string() })
}

/// A fake yt-dlp: the first `answers` entry whose text is part of the last argument is used.
struct Fake {
    dir: PathBuf,
}

impl Fake {
    fn new(answers: &[(&str, Value)]) -> Self {
        let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("matching-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        for name in ["yt-dlp.exe", "node.exe"] {
            fs::copy(env!("CARGO_BIN_EXE_fake-media-tool"), dir.join(name)).unwrap();
        }
        let responses: Vec<Value> = answers.iter().map(|(when, answer)| {
            let mut answer = answer.clone();
            answer["when"] = json!(when);
            answer
        }).collect();
        fs::write(dir.join("fake.json"), json!({ "stdout": "{\"entries\":[]}", "responses": responses }).to_string()).unwrap();
        Self { dir }
    }

    fn lookup(&self) -> Lookup {
        Lookup { directory: Some(self.dir.clone()), ..Lookup::from_environment() }
    }

    /// The last argument of every call.
    fn asked(&self) -> Vec<String> {
        let calls = fs::read_to_string(self.dir.join("calls.jsonl")).unwrap_or_default();
        calls.lines().map(|l| serde_json::from_str::<Vec<String>>(l).unwrap().pop().unwrap()).collect()
    }
}

async fn matched(fake: &Fake) -> Option<MusicMatch> {
    match_music(&fake.lookup(), &track(), &CancellationToken::new()).await.unwrap()
}

#[test]
fn names_are_compared_as_plain_words() {
    assert_eq!(normalize("Ｓｉｘ  Feet—Under!"), "six feet under");
    assert_eq!(song_words("Six Feet"), song_words("6 Feet"));
    assert_eq!(song_words("Sixteen"), ["sixteen"]);
}

#[test]
fn recovery_queries_are_the_csharp_ones() {
    let mut track = track();
    track.title = "Six Feet".into();
    track.album = Some("The Record".into());
    assert_eq!(recovery_queries(&track), ["The Band 6 Feet official audio", "The Band Six Feet lyrics", "The Band Six Feet The Record"]);
    (track.title, track.album, track.primary_artist) = ("Take 6".into(), None, None);
    assert_eq!(recovery_queries(&track), ["The Band, Guest Take Six official audio", "The Band, Guest Take 6 lyrics"]);
}

#[test]
fn audio_uploads_are_preferred_within_five_seconds() {
    assert_eq!(upload_preference("The Band - Song A (Official Video)"), 2);
    assert_eq!(upload_preference("Song A [Music Video]"), 2);
    assert_eq!(upload_preference("Song A (Official Audio)"), 0);
    assert_eq!(upload_preference("Song A Lyrics"), 0);
    assert_eq!(upload_preference("Song A"), 1);

    let entries = [entry(A, "The Band - Song A (Official Video)", 201.0), entry(B, "The Band - Song A (Official Audio)", 204.0)];
    let best = pick(&track(), &entries).unwrap();
    assert_eq!((best.video.as_str(), best.video_seconds), (format!("https://www.youtube.com/watch?v={B}").as_str(), 204.0));

    for refused in [entry(A, "The Band - Song A", 207.0), entry(A, "Song A", 201.0), entry(A, "The Band - Song A (Live)", 201.0), entry("short", "The Band - Song A", 201.0), json!({ "id": A, "title": "The Band - Song A" })] {
        assert_eq!(pick(&track(), &[refused.clone()]), None, "{refused}");
    }
    // The artist may be named by the channel instead of the title.
    let by_channel = json!({ "id": A, "title": "Song A HD 4K", "uploader": "The Band", "duration": 201 });
    assert!(pick(&track(), &[by_channel]).is_some());
    let near = near_matches(&track(), &[entry(A, "The Band - Song A", 209.0), entry(B, "The Band - Song A", 208.0)]);
    assert_eq!(near.iter().map(|m| m.video_seconds).collect::<Vec<_>>(), [208.0, 209.0]);
}

#[tokio::test]
async fn an_audio_upload_in_the_first_search_ends_the_matching() {
    let fake = Fake::new(&[("ytsearch12:The Band Song A", found(&[entry(A, "The Band - Song A (Audio)", 201.0)]))]);
    assert_eq!(matched(&fake).await.unwrap().video_title, "The Band - Song A (Audio)");
    assert_eq!(fake.asked(), ["ytsearch12:The Band Song A"]);
}

#[tokio::test]
async fn a_music_video_alone_is_searched_further() {
    let fake = Fake::new(&[
        ("ytsearch15:The Band Song A lyrics", found(&[entry(B, "The Band - Song A Lyrics", 203.0)])),
        ("ytsearch12:", found(&[entry(A, "The Band - Song A (Official Video)", 201.0)])),
    ]);
    assert_eq!(matched(&fake).await.unwrap().video_title, "The Band - Song A Lyrics");
    assert_eq!(fake.asked(), ["ytsearch12:The Band Song A", "ytsearch15:The Band Song A official audio", "ytsearch15:The Band Song A lyrics"]);
}

#[tokio::test]
async fn a_near_upload_is_taken_when_its_real_length_fits() {
    let fake = Fake::new(&[("watch?v=", video(204.0, true)), ("ytsearch12:", found(&[entry(A, "The Band - Song A", 208.0)]))]);
    let best = matched(&fake).await.unwrap();
    assert_eq!((best.video_seconds, best.video_title.as_str()), (204.0, "The Band - Song A"));
    assert_eq!(fake.asked().iter().filter(|a| a.contains("watch?v=")).count(), 1);
}

#[tokio::test]
async fn nothing_close_enough_is_no_match() {
    let fake = Fake::new(&[("ytsearch12:", found(&[entry(A, "The Band - Song A", 220.0)]))]);
    assert_eq!(matched(&fake).await, None);
    assert!(fake.asked().iter().all(|a| a.starts_with("ytsearch")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_stops_the_search_at_once() {
    let fake = Fake::new(&[("ytsearch12:", json!({ "sleep_ms": 60_000 }))]);
    let cancel = CancellationToken::new();
    let (lookup, token) = (fake.lookup(), cancel.clone());
    let work = tokio::spawn(async move { match_music(&lookup, &track(), &token).await });
    let pid = loop {
        if let Some(pid) = fs::read_to_string(fake.dir.join("pid.txt")).ok().and_then(|t| t.trim().parse::<u32>().ok()) {
            break pid;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    cancel.cancel();
    assert!(tokio::time::timeout(Duration::from_secs(5), work).await.unwrap().unwrap().is_err());
    let running = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().unwrap();
    assert!(!String::from_utf8_lossy(&running.stdout).contains("yt-dlp"), "still running");
}

#[tokio::test]
async fn candidates_for_review_are_listed_and_a_query_is_never_an_option() {
    let long = "t".repeat(400);
    let fake = Fake::new(&[("ytsearch6:", found(&[entry(A, &long, 201.0), entry("bad id", "x", 1.0), json!({ "id": B })]))]);
    let list = search_candidates(&fake.lookup(), "  --exec calc ", 6, &CancellationToken::new()).await.unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!((list[0].title.len(), list[0].channel.as_str(), list[0].duration_seconds), (300, "Uploads", Some(201.0)));
    assert_eq!((list[1].title.as_str(), list[1].channel.as_str(), list[1].duration_seconds), ("YouTube video", "YouTube", None));
    let calls = fs::read_to_string(fake.dir.join("calls.jsonl")).unwrap();
    let args: Vec<String> = serde_json::from_str(calls.lines().next().unwrap()).unwrap();
    assert_eq!(&args[args.len() - 2..], ["--", "ytsearch6:--exec calc"]);
    assert!(args.join(" ").contains("--use-extractors youtube:search,youtube "), "{args:?}");

    assert!(search_candidates(&fake.lookup(), "   ", 6, &CancellationToken::new()).await.unwrap().is_empty());
    let garbled = Fake::new(&[("ytsearch15:", json!({ "stdout": "<html>" }))]);
    assert_eq!(search_candidates(&garbled.lookup(), "x", 99, &CancellationToken::new()).await.unwrap_err(), "YouTube search results could not be read.");
}

#[tokio::test]
async fn an_album_track_is_matched_with_the_albums_details() {
    let album = Album {
        title: "The Record".into(),
        tracks: vec![AlbumTrack { title: "Song A".into(), url: "https://open.spotify.com/track/1111111111111111111111".into(), artist: "The Band, Guest".into(), duration_ms: 201_000, track_number: Some("3".into()), disc_number: Some("1".into()), explicit: Some(true) }],
        artwork: Some(ART.into()),
        kind: "album".into(),
        artist: Some("The Band".into()),
        release_date: Some("2020-05-01".into()),
    };
    let fake = Fake::new(&[("ytsearch12:", found(&[entry(A, "The Band - Song A (Audio)", 201.0)])), ("watch?v=bbbbbbbbbbb", video(195.0, false)), ("watch?v=", video(195.0, true))]);
    let (lookup, spotify, cancel) = (fake.lookup(), Spotify::new(), CancellationToken::new());

    let best = find_album_track(&spotify, &lookup, &album, &album.tracks[0].url, &cancel).await.unwrap().unwrap();
    assert_eq!((best.track.album.as_deref(), best.track.album_artist.as_deref(), best.track.primary_artist.as_deref(), best.track.track_number.as_deref()), (Some("The Record"), Some("The Band"), Some("The Band"), Some("3")));
    assert_eq!(find_album_track(&spotify, &lookup, &album, "elsewhere", &cancel).await.unwrap_err(), "Select a track from the loaded album.");

    // A video the person chose is taken whatever its length, as long as it has sound.
    let chosen = inspect_reviewed(&spotify, &lookup, &album, "Song A", "https://youtu.be/ccccccccccc", &cancel).await.unwrap();
    assert_eq!((chosen.video.as_str(), chosen.video_seconds, chosen.video_title.as_str()), ("https://www.youtube.com/watch?v=ccccccccccc", 195.0, "Inspected"));
    assert_eq!(inspect_reviewed(&spotify, &lookup, &album, "Song Z", "https://youtu.be/ccccccccccc", &cancel).await.unwrap_err(), "The collection must contain one track with that title.");
    assert_eq!(inspect_reviewed_track(&lookup, &chosen.track, "http://youtu.be/ccccccccccc", &cancel).await.unwrap_err(), "Paste an individual YouTube video link.");
    assert_eq!(inspect_reviewed_track(&lookup, &chosen.track, "https://youtu.be/bbbbbbbbbbb", &cancel).await.unwrap_err(), "This video does not expose audio and a duration.");
}
