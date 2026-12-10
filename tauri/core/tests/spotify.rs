use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;
use syphon_coordinator::*;
use syphon_engine::testserver::{start, Behavior, Server};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const TRACK: &str = "1111111111111111111111";
const ALBUM: &str = "2222222222222222222222";
const LIST: &str = "3333333333333333333333";
const ART: &str = "https://i.scdn.co/image/abcdef0123456789abcdef01";
const TRACK_PAGE: &str = include_str!("fixtures/spotify/track.html");
const ALBUM_PAGE: &str = include_str!("fixtures/spotify/album.html");
const PLAYLIST_PAGE: &str = include_str!("fixtures/spotify/playlist.html");
const JPEG: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 1, 2, 3];
const UNREADABLE: &str = "Track details or search results could not be read.";

fn temp() -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("spotify-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A stand-in for open.spotify.com and its artwork CDN, serving the given paths.
async fn site(files: &[(String, &[u8])], change: impl FnOnce(&mut Behavior)) -> (Server, Spotify) {
    let dir = temp();
    for (path, body) in files {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    let mut behavior = Behavior::folder(dir);
    change(&mut behavior);
    let server = start(behavior, 0).await;
    let base = reqwest::Url::parse(&format!("http://{}/", server.addr)).unwrap();
    (server, Spotify::local(base.clone(), base))
}

fn link(kind: &str, id: &str) -> String {
    format!("https://open.spotify.com/{kind}/{id}")
}

async fn track(spotify: &Spotify, link: &str) -> Result<SpotifyTrack, String> {
    spotify.read_track(link, &CancellationToken::new()).await
}

async fn collection(spotify: &Spotify, link: &str) -> Result<Album, String> {
    spotify.read_album(link, &CancellationToken::new()).await
}

#[tokio::test]
async fn a_track_page_gives_its_details_and_the_album_it_is_on() {
    let meta = format!(
        "<meta property=\"og:image\" content=\"{ART}\"/><meta name=\"music:album\" content=\"{}\"/><meta name=\"music:album:track\" content=\"3\"/><meta name=\"music:album:disc\" content=\"1\"/>",
        link("album", ALBUM)
    );
    let (_server, spotify) = site(&[(format!("embed/track/{TRACK}"), TRACK_PAGE.as_bytes()), (format!("track/{TRACK}"), meta.as_bytes()), (format!("embed/album/{ALBUM}"), ALBUM_PAGE.as_bytes())], |_| {}).await;
    let read = track(&spotify, &format!("{}?si=x", link("track", TRACK))).await.unwrap();
    assert_eq!((read.title.as_str(), read.artist.as_str(), read.duration_ms), ("Song A", "The Band, Guest", 201_000));
    assert_eq!(read.primary_artist.as_deref(), Some("The Band"));
    assert_eq!(read.artwork, ART);
    assert_eq!(read.spotify_url.as_deref(), Some(link("track", TRACK).as_str()));
    assert_eq!((read.release_date.as_deref(), read.explicit), (Some("2020-05-01"), Some(true)));
    assert_eq!((read.track_number.as_deref(), read.disc_number.as_deref()), (Some("3"), Some("1")));
    assert_eq!((read.album.as_deref(), read.album_artist.as_deref()), (Some("The Record"), Some("The Band")));
}

#[tokio::test]
async fn a_track_without_public_details_is_still_read() {
    let (_server, spotify) = site(&[(format!("embed/track/{TRACK}"), TRACK_PAGE.as_bytes())], |_| {}).await;
    let read = track(&spotify, &link("track", TRACK)).await.unwrap();
    assert_eq!((read.title.as_str(), read.album, read.track_number), ("Song A", None, None));
}

#[tokio::test]
async fn an_album_lists_its_tracks_in_order_with_their_positions() {
    let one = link("track", TRACK);
    let two = link("track", "4444444444444444444444");
    let meta = format!("<meta name=\"music:song\" content=\"{one}\"/><meta name=\"music:song:disc\" content=\"1\"/><meta name=\"music:song:track\" content=\"1\"/><meta name=\"music:song\" content=\"{two}\"/><meta name=\"music:song:track\" content=\"2\"/>");
    let (_server, spotify) = site(&[(format!("embed/album/{ALBUM}"), ALBUM_PAGE.as_bytes()), (format!("album/{ALBUM}"), meta.as_bytes())], |_| {}).await;
    let album = collection(&spotify, &link("album", ALBUM)).await.unwrap();
    assert_eq!((album.title.as_str(), album.kind.as_str(), album.artist.as_deref()), ("The Record", "album", Some("The Band")));
    assert_eq!((album.artwork.as_deref(), album.release_date.as_deref()), (Some(ART), Some("2020-05-01")));
    let seen: Vec<_> = album.tracks.iter().map(|t| (t.title.as_str(), t.url.as_str(), t.duration_ms, t.track_number.as_deref(), t.disc_number.as_deref(), t.explicit)).collect();
    assert_eq!(seen, [("Song A", one.as_str(), 201_000, Some("1"), Some("1"), Some(true)), ("Song B", two.as_str(), 180_000, Some("2"), None, None)]);
}

#[tokio::test]
async fn a_playlist_keeps_each_tracks_own_artist() {
    let (_server, spotify) = site(&[(format!("embed/playlist/{LIST}"), PLAYLIST_PAGE.as_bytes())], |_| {}).await;
    let list = collection(&spotify, &link("playlist", LIST)).await.unwrap();
    assert_eq!((list.title.as_str(), list.kind.as_str()), ("Road mix", "playlist"));
    let artists: Vec<&str> = list.tracks.iter().map(|t| t.artist.as_str()).collect();
    assert_eq!(artists, ["The Band", "Another Act"]);
}

#[tokio::test]
async fn wrong_answers_are_explained() {
    for (page, expected) in [
        (TRACK_PAGE.replace(TRACK, ALBUM), "Spotify returned a different track."),
        (TRACK_PAGE.replace("\"duration\":201000", "\"duration\":0"), "Spotify did not provide the title, artist, duration and artwork needed to match this track."),
        (TRACK_PAGE.replace("\"duration\":201000,", ""), UNREADABLE),
        (TRACK_PAGE.replace("__NEXT_DATA__", "OTHER"), "Spotify did not provide the requested details."),
        (TRACK_PAGE.replace("{\"props\"", "{props"), UNREADABLE),
        (" ".repeat(3 * 1024 * 1024), "Spotify response was too large."),
    ] {
        let (_server, spotify) = site(&[(format!("embed/track/{TRACK}"), page.as_bytes())], |_| {}).await;
        assert_eq!(track(&spotify, &link("track", TRACK)).await.unwrap_err(), expected);
    }
    let (_server, spotify) = site(&[], |_| {}).await;
    assert_eq!(track(&spotify, &link("track", TRACK)).await.unwrap_err(), "Spotify did not return the requested information.");

    let empty = ALBUM_PAGE.replace("spotify:track:", "spotify:other:");
    for (page, expected) in [(empty, "Spotify did not list any tracks for this collection."), (ALBUM_PAGE.replace(ALBUM, TRACK), "Spotify returned a different collection.")] {
        let (_server, spotify) = site(&[(format!("embed/album/{ALBUM}"), page.as_bytes())], |_| {}).await;
        assert_eq!(collection(&spotify, &link("album", ALBUM)).await.unwrap_err(), expected);
    }
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let (target, _) = site(&[], |_| {}).await;
    let elsewhere = format!("http://{}/embed/track/{TRACK}", target.addr);
    let (_server, spotify) = site(&[], |b| (b.folder, b.redirect) = (None, Some(elsewhere))).await;
    assert_eq!(track(&spotify, &link("track", TRACK)).await.unwrap_err(), "Spotify did not return the requested information.");
    assert_eq!(target.requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_slow_answer_times_out() {
    let page = format!("{TRACK_PAGE}{}", " ".repeat(300 * 1024));
    let (_server, spotify) = site(&[(format!("embed/track/{TRACK}"), page.as_bytes()), (format!("embed/album/{TRACK}"), page.as_bytes())], |b| b.chunk_delay = Some(Duration::from_millis(600))).await;
    let spotify = spotify.limits(Duration::from_secs(1), Duration::from_secs(1));
    assert_eq!(track(&spotify, &link("track", TRACK)).await.unwrap_err(), "Track matching timed out. Try again.");
    assert_eq!(collection(&spotify, &link("album", TRACK)).await.unwrap_err(), "Loading Spotify details timed out.");
}

#[tokio::test]
async fn only_spotify_links_are_read() {
    let (server, spotify) = site(&[], |_| {}).await;
    for bad in [format!("http://open.spotify.com/track/{TRACK}"), format!("https://open.spotify.com:8443/track/{TRACK}"), format!("https://u@open.spotify.com/track/{TRACK}"), link("artist", TRACK), "nonsense".into()] {
        assert_eq!(track(&spotify, &bad).await.unwrap_err(), "Paste a Spotify track link.", "{bad}");
        assert_eq!(collection(&spotify, &bad).await.unwrap_err(), "Paste a Spotify album or playlist link.", "{bad}");
    }
    assert_eq!(server.requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn only_jpeg_artwork_from_spotify_is_taken() {
    let path = "image/abcdef0123456789abcdef01".to_string();
    let (server, spotify) = site(&[(path.clone(), JPEG)], |_| {}).await;
    let cancel = CancellationToken::new();
    for bad in ["https://example.com/image/abcdef0123456789abcdef01", "http://i.scdn.co/image/abcdef0123456789abcdef01", "https://i.scdn.co/image/xyz", "https://i.scdn.co:444/image/abcdef0123456789abcdef01"] {
        assert_eq!(spotify.read_artwork(bad, &cancel).await.unwrap_err(), "Invalid Spotify artwork URL.", "{bad}");
    }
    assert_eq!(server.requests.load(Ordering::SeqCst), 0);
    assert_eq!(spotify.read_artwork(ART, &cancel).await.unwrap(), JPEG);

    let (_server, spotify) = site(&[(path, b"\x89PNG....")], |_| {}).await;
    assert_eq!(spotify.read_artwork(ART, &cancel).await.unwrap_err(), "Spotify artwork is not a JPEG.");
}
