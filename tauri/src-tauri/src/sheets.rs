//! What the page shows for playlists and Spotify: the sheet that lists a link's tracks, one row
//! per group in the list, and the review of tracks that need the person.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use syphon_coordinator::media::{inspect_playlist, Lookup, Playlist};
use syphon_coordinator::*;
use tokio_util::sync::CancellationToken;
use url::Url;
use uuid::Uuid;

use crate::bridge::row;

/// What the last `collection-load` read.
#[derive(Clone)]
enum Loaded {
    Playlist(Playlist),
    Track(Box<SpotifyTrack>),
    Collection(Album),
}

pub struct Sheets {
    pub spotify: Spotify,
    pub tools: Lookup,
    loaded: Mutex<Option<(String, Loaded)>>,
    /// The load or match under way; only one at a time.
    work: Mutex<CancellationToken>,
    /// Albums already read for a review; `None` for one that could not be.
    albums: Mutex<HashMap<Uuid, Option<Album>>>,
}

impl Default for Sheets {
    fn default() -> Self {
        Self { spotify: Spotify::new(), tools: Lookup::from_environment(), loaded: Mutex::default(), work: Mutex::default(), albums: Mutex::default() }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether adding this link lists its items first.
pub fn opens_sheet(url: &Url) -> bool {
    syphon_coordinator::media::is_youtube_playlist(url) || is_spotify_track(url) || is_spotify_collection(url)
}

/// `m:ss`, or `h:mm:ss` from an hour.
fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    match s >= 3600 {
        true => format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60),
        false => format!("{}:{:02}", s / 60, s % 60),
    }
}

fn formats(pairs: &[(&str, &str)]) -> Value {
    pairs.iter().map(|(id, label)| json!({ "id": id, "label": label })).collect()
}

const PLAYLIST_FORMATS: [(&str, &str); 3] = [("best", "Best MP4 Video"), ("1080", "Up to 1080p MP4"), ("mp3", "MP3 Audio")];
const SPOTIFY_FORMATS: [(&str, &str); 5] = [("mp3", "MP3 Audio"), ("m4a", "M4A Audio"), ("opus", "OPUS Audio"), ("flac", "FLAC Audio"), ("wav", "WAV Audio")];

fn view(loaded: &Loaded) -> Value {
    let item = |key: String, label: String, available: bool, number: usize, title: &str, artist: &str, duration: String| {
        json!({ "key": key, "label": label, "available": available, "number": number, "title": title, "artist": artist, "duration": duration })
    };
    match loaded {
        Loaded::Playlist(playlist) => {
            let items: Vec<Value> = playlist
                .videos
                .iter()
                .map(|v| {
                    let length = v.duration.map(|d| format!(" ({})", clock(d))).unwrap_or_default();
                    let missing = if v.video_id.is_some() { "" } else { " (unavailable)" };
                    let (note, time) = (if v.video_id.is_some() { "" } else { "Unavailable" }, v.duration.map(clock).unwrap_or_default());
                    item(v.position.to_string(), format!("{}. {}{length}{missing}", v.position, v.title), v.video_id.is_some(), v.position, &v.title, note, time)
                })
                .collect();
            let available = playlist.videos.iter().filter(|v| v.video_id.is_some()).count();
            json!({ "kind": "playlist", "source": "YouTube playlist", "title": playlist.title, "subtitle": format!("{available} available videos"), "heading": "YouTube playlist detected", "status": format!("{} \u{b7} {available} available videos", playlist.title),
                "formats": formats(&PLAYLIST_FORMATS), "items": items })
        }
        Loaded::Track(track) => json!({ "kind": "spotify-track", "heading": "Spotify track detected", "source": "Spotify track", "title": track.title,
            "subtitle": format!("{} \u{b7} {}", track.artist, clock(f64::from(track.duration_ms) / 1000.0)),
            "status": format!("{} - {} ({})", track.artist, track.title, clock(f64::from(track.duration_ms) / 1000.0)),
            "formats": formats(&SPOTIFY_FORMATS), "items": [] }),
        Loaded::Collection(album) => {
            let items: Vec<Value> = album
                .tracks
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let time = clock(f64::from(t.duration_ms) / 1000.0);
                    item(t.url.clone(), format!("{}. {} - {} ({time})", i + 1, t.artist, t.title), true, i + 1, &t.title, &t.artist, time)
                })
                .collect();
            let minutes = (album.tracks.iter().map(|t| t.duration_ms.max(0) as u64).sum::<u64>() + 30_000) / 60_000;
            let mut facts: Vec<String> = album.artist.iter().filter(|a| !a.trim().is_empty()).cloned().collect();
            facts.extend([format!("{} songs", album.tracks.len()), format!("{minutes} min")]);
            json!({ "kind": "spotify-collection", "source": format!("Spotify {}", album.kind), "title": album.title, "subtitle": facts.join(" \u{b7} "), "heading": "Spotify collection detected", "status": format!("{} \u{b7} {} tracks", album.title, album.tracks.len()),
                "formats": formats(&SPOTIFY_FORMATS), "items": items })
        }
    }
}

impl Sheets {
    /// A fresh token for a new load or match; whatever was running stops.
    fn begin(&self) -> CancellationToken {
        let mut work = lock(&self.work);
        work.cancel();
        *work = CancellationToken::new();
        work.clone()
    }

    #[cfg(test)]
    pub fn remember(&self, link: &str, album: Album) {
        *lock(&self.loaded) = Some((link.into(), Loaded::Collection(album)));
    }

    pub fn cancel(&self) {
        lock(&self.work).cancel();
    }

    async fn read(&self, link: &str, cancel: &CancellationToken) -> Result<Loaded, String> {
        let url = Url::parse(link).map_err(|_| "Enter a valid link first.")?;
        let loaded = if syphon_coordinator::media::is_youtube_playlist(&url) {
            Loaded::Playlist(inspect_playlist(&self.tools, &url, cancel).await?)
        } else if is_spotify_collection(&url) {
            Loaded::Collection(self.spotify.read_album(link, cancel).await?)
        } else {
            Loaded::Track(Box::new(self.spotify.read_track(link, cancel).await?))
        };
        *lock(&self.loaded) = Some((link.into(), loaded.clone()));
        Ok(loaded)
    }

    pub async fn load(&self, link: &str) -> Result<Value, String> {
        let cancel = self.begin();
        Ok(view(&self.read(link, &cancel).await?))
    }

    /// The loaded link's cover as a `data:` address, or null. The page never goes online for it,
    /// and a cover that will not load leaves the icon in place.
    pub async fn art(&self, link: &str) -> Value {
        let address = match lock(&self.loaded).as_ref().filter(|(url, _)| url == link) {
            Some((_, Loaded::Collection(album))) => album.artwork.clone(),
            Some((_, Loaded::Track(track))) => Some(track.artwork.clone()),
            _ => None,
        };
        let Some(address) = address else { return Value::Null };
        match self.spotify.read_artwork(&address, &CancellationToken::new()).await {
            Ok(picture) => format!("data:image/jpeg;base64,{}", BASE64.encode(picture)).into(),
            Err(_) => Value::Null,
        }
    }

    /// Queues the ticked items, matching Spotify tracks first (`SubmitAsync`).
    pub async fn queue(&self, coordinator: &Coordinator, folder: &PathBuf, link: &str, format: &str, keys: &[String], say: impl Fn(String)) -> Result<(), String> {
        let cancel = self.begin();
        let known = lock(&self.loaded).as_ref().filter(|(url, _)| url == link).map(|(_, loaded)| loaded.clone());
        let loaded = match known {
            Some(loaded) => loaded,
            None => self.read(link, &cancel).await?,
        };
        let stopped = || if cancel.is_cancelled() { Err("Cancelled.".to_string()) } else { Ok(()) };
        match loaded {
            Loaded::Playlist(playlist) => {
                let chosen: Vec<_> = playlist.videos.iter().filter(|v| keys.contains(&v.position.to_string())).cloned().collect();
                coordinator.queue_playlist(&playlist, &chosen, folder, format, true)?;
            }
            Loaded::Track(_) => {
                say("Matching Spotify track\u{2026}".into());
                let matched = find(&self.spotify, &self.tools, link, &cancel).await;
                stopped()?;
                let matched = matched?.ok_or("No reliable audio match found within 5 seconds.")?;
                coordinator.queue_spotify_track(&matched, folder, format, true)?;
            }
            Loaded::Collection(album) => {
                let chosen: Vec<&AlbumTrack> = album.tracks.iter().filter(|t| keys.contains(&t.url)).collect();
                if chosen.is_empty() {
                    return Err("Select at least one track to download.".into());
                }
                let (mut matches, mut unmatched, mut failure) = (Vec::new(), Vec::new(), None);
                for (i, track) in chosen.iter().enumerate() {
                    say(format!("Matching {} of {}: {}\u{2026}", i + 1, chosen.len(), track.title));
                    let found = find_album_track(&self.spotify, &self.tools, &album, &track.url, &cancel).await;
                    stopped()?;
                    match found {
                        Ok(Some(matched)) => matches.push(matched),
                        other => {
                            unmatched.push(track.title.clone());
                            failure = failure.or(other.err());
                        }
                    }
                }
                // With nothing matched, why is worth more than "nothing matched".
                if let Some(reason) = failure.filter(|_| matches.is_empty()) {
                    return Err(reason);
                }
                coordinator.queue_spotify_collection(&album, &matches, &unmatched, link, folder, format, true)?;
            }
        }
        Ok(())
    }

    /// What is left to review, with the album's artists and lengths filled in when it can be read.
    pub async fn review(&self, coordinator: &Coordinator, collection: Uuid) -> Value {
        let Some(review) = coordinator.review(collection) else { return Value::Null };
        let album = match &review.source_url {
            Some(source) => self.album(collection, source).await,
            None => None,
        };
        let items: Vec<Value> = review
            .items
            .iter()
            .map(|item| {
                let track = album.as_ref().and_then(|a| a.tracks.iter().find(|t| t.title.to_uppercase() == item.title.to_uppercase()));
                let artist = track.map(|t| t.artist.clone()).filter(|a| !a.trim().is_empty()).unwrap_or_else(|| item.artist.clone());
                let duration = item.duration_ms.or_else(|| track.map(|t| t.duration_ms)).filter(|ms| *ms > 0);
                let length = duration.map(|ms| clock(f64::from(ms) / 1000.0));
                let mut meta = vec![artist.clone()];
                meta.extend(length.as_ref().map(|l| format!("Target {l}")));
                meta.extend(item.reason.clone());
                meta.retain(|part| !part.trim().is_empty());
                json!({ "key": key(item), "title": item.title, "durationMs": duration,
                    "subtitle": length.map_or_else(|| artist.clone(), |l| format!("{artist} \u{b7} {l}")),
                    "meta": meta.join(" \u{b7} "), "query": format!("{artist} {} audio", item.title).trim() })
            })
            .collect();
        json!({ "name": review.name, "items": items })
    }

    /// Read once: a failure is remembered too, or every answer would wait for it again.
    async fn album(&self, collection: Uuid, source: &str) -> Option<Album> {
        if let Some(known) = lock(&self.albums).get(&collection) {
            return known.clone();
        }
        let read = self.spotify.read_album(source, &CancellationToken::new()).await.ok();
        lock(&self.albums).insert(collection, read.clone());
        read
    }

    /// Opening the review again is worth another try.
    pub fn reopened(&self, collection: Uuid) {
        let mut albums = lock(&self.albums);
        if matches!(albums.get(&collection), Some(None)) {
            albums.remove(&collection);
        }
    }

    pub async fn search(&self, query: &str, duration_ms: Option<i32>) -> Result<Value, String> {
        let found = search_candidates(&self.tools, query, 6, &CancellationToken::new()).await?;
        Ok(candidate_rows(duration_ms, &found))
    }

    fn item(coordinator: &Coordinator, collection: Uuid, wanted: &str) -> Result<ReviewItem, String> {
        coordinator.review(collection).and_then(|r| r.items.into_iter().find(|i| key(i) == wanted)).ok_or_else(|| "That track no longer needs review.".into())
    }

    pub async fn use_video(&self, coordinator: &Coordinator, collection: Uuid, wanted: &str, link: &str) -> Result<Value, String> {
        let item = Self::item(coordinator, collection, wanted)?;
        let video = Url::parse(link.trim()).map_err(|_| "Paste an individual YouTube watch link first.")?;
        let album = lock(&self.albums).get(&collection).cloned().flatten();
        coordinator.approve(collection, &item, &video, album.as_ref(), &CancellationToken::new()).await?;
        Ok(self.review(coordinator, collection).await)
    }

    pub async fn skip(&self, coordinator: &Coordinator, collection: Uuid, wanted: &str) -> Result<Value, String> {
        let item = Self::item(coordinator, collection, wanted)?;
        coordinator.skip(collection, &item).await?;
        Ok(self.review(coordinator, collection).await)
    }
}

fn key(item: &ReviewItem) -> String {
    item.failed_task.map_or_else(|| format!("unmatched:{}", item.title), |id| id.to_string())
}

/// Search results with their length against the track's (`DisplayCandidates`).
pub fn candidate_rows(duration_ms: Option<i32>, found: &[Candidate]) -> Value {
    let wanted = duration_ms.filter(|ms| *ms > 0).map(|ms| f64::from(ms) / 1000.0);
    let close = DURATION_TOLERANCE_SECONDS;
    let off = |c: &Candidate| Some((c.duration_seconds? - wanted?).abs());
    let best = found.iter().enumerate().filter_map(|(i, c)| Some((i, off(c).filter(|d| *d <= close)?))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i);
    found
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let mut detail = format!("{} \u{b7} {}", c.channel, c.duration_seconds.map_or_else(|| "unknown duration".into(), clock));
            let (mut delta, mut tone, mut closeness) = (String::new(), "", Value::Null);
            if let (Some(wanted), Some(actual)) = (wanted, c.duration_seconds) {
                let difference = (actual - wanted).round() as i64;
                let size = difference.abs();
                closeness = json!((100.0 - size as f64 * 0.8).max(8.0).round() as i64);
                let fits = size as f64 <= close;
                delta = match difference {
                    0 => "exact".into(),
                    d if d > 0 => format!("+{d}s"),
                    d => format!("{d}s"),
                };
                tone = if fits { "good" } else if size <= 20 { "mid" } else { "bad" };
                let verdict = match (fits, difference) {
                    (_, 0) => "same length".into(),
                    (true, d) => format!("{}{size}s", if d > 0 { "+" } else { "-" }),
                    (false, d) if d > 0 => format!("+{size}s longer"),
                    _ => format!("{size}s shorter"),
                };
                detail = format!("{detail} \u{b7} {verdict}");
            }
            json!({ "title": c.title, "url": c.url, "detail": detail, "delta": delta, "tone": tone, "closeness": closeness, "best": best == Some(i) })
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Kind<'a> {
    Playlist(&'a YoutubePlaylistDownload),
    Collection(&'a SpotifyCollection),
}

fn kind(task: &Task) -> Option<(Uuid, Kind<'_>)> {
    match (&task.youtube_playlist, &task.spotify_collection) {
        (Some(p), _) => Some((p.id, Kind::Playlist(p))),
        (_, Some(c)) => Some((c.id, Kind::Collection(c))),
        _ => None,
    }
}

/// The ids of a group's members, or the one id given.
pub fn members(tasks: &[Task], id: Uuid) -> Vec<Uuid> {
    let members: Vec<Uuid> = tasks.iter().filter(|t| kind(t).is_some_and(|(group, _)| group == id)).map(|t| t.id).collect();
    if members.is_empty() { vec![id] } else { members }
}

fn bytes(value: f64) -> String {
    let trimmed = |v: f64, places: usize| {
        let text = format!("{v:.places$}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    if value < 1024.0 {
        format!("{value:.0} B")
    } else if value < 1024.0 * 1024.0 {
        format!("{} KB", trimmed(value / 1024.0, 1))
    } else if value < 1024.0 * 1024.0 * 1024.0 {
        format!("{} MB", trimmed(value / (1024.0 * 1024.0), 2))
    } else {
        format!("{} GB", trimmed(value / (1024.0 * 1024.0 * 1024.0), 2))
    }
}

/// The list: one row for each download, and one for each group (`UpdateFromCollection`).
pub fn rows(tasks: &[Task]) -> Value {
    let mut seen = std::collections::HashSet::new();
    tasks
        .iter()
        .filter_map(|task| match kind(task) {
            None => Some(row(task)),
            Some((id, kind)) => seen.insert(id).then(|| {
                let all: Vec<&Task> = tasks.iter().filter(|t| self::kind(t).is_some_and(|(group, _)| group == id)).collect();
                group_row(id, kind, &all)
            }),
        })
        .collect()
}

fn group_row(id: Uuid, kind: Kind<'_>, members: &[&Task]) -> Value {
    use State::*;
    let (name, title, noun, expected, unmatched, source) = match kind {
        Kind::Playlist(p) => ("playlist", &p.title, "videos", p.video_count, 0, None),
        Kind::Collection(c) => ("collection", &c.name, "tracks", c.track_count, c.unmatched.len(), c.source_url.clone()),
    };
    let collection = matches!(kind, Kind::Collection(_));
    let count = |state: State| members.iter().filter(|t| t.state == state).count();
    let any = |states: &[State]| members.iter().any(|t| states.contains(&t.state));
    let (saved, failed, cancelled) = (count(Completed), count(Failed), count(Cancelled));
    let expected = usize::try_from(expected).unwrap_or(0).max(members.len());
    let pausable = any(&[Queued, Starting, Downloading, RetryWaiting, Assembling]);
    let active = pausable || any(&[Publishing, Pausing]);
    let blocked = collection && !active && members.iter().any(|t| t.state == Paused && t.failure_code.as_deref() == Some("bot-check"));
    let review = if collection { failed + cancelled + unmatched } else { 0 };
    let state = if any(&[Publishing]) {
        Publishing
    } else if pausable {
        Downloading
    } else if blocked {
        Paused
    } else if saved == expected && unmatched == 0 {
        Completed
    } else if cancelled > 0 && saved + cancelled == members.len() && unmatched == 0 {
        Cancelled
    } else if failed > 0 || (collection && unmatched > 0 && saved == members.len()) {
        Failed
    } else {
        Paused
    };
    let action = if pausable {
        "Pause".to_string()
    } else if state == Completed {
        "Open folder".into()
    } else if blocked {
        "Try again".into()
    } else if review > 0 {
        format!("Review ({review})")
    } else if state == Failed && members.iter().any(|t| t.restart_required) {
        "Restart".into()
    } else {
        "Resume".into()
    };
    let speed: f64 = members.iter().map(|t| t.bytes_per_second).sum();
    let mut parts = vec![format!("{saved} of {expected} {noun} saved")];
    if speed > 0.0 {
        parts.push(format!("{}/s", bytes(speed)));
    }
    if blocked {
        parts.push("YouTube is limiting downloads".into());
    }
    if review > 0 {
        parts.push(format!("{review} need review"));
    }
    if !collection && failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    if !collection && cancelled > 0 {
        parts.push(format!("{cancelled} cancelled"));
    }
    json!({
        "id": id,
        "name": title,
        "group": { "kind": name, "id": id, "title": title, "saved": saved, "expected": expected, "review": review },
        "state": format!("{state:?}"),
        "message": parts.join(" \u{b7} "),
        "action": action,
        "url": source,
        "received": members.iter().map(|t| t.received).sum::<u64>(),
        "total": Value::Null,
        "estimatedTotal": Value::Null,
        "bytesPerSecond": speed,
        "failure": Value::Null,
        "destination": members.first().and_then(|t| t.destination.parent()),
        "members": members.iter().map(|t| row(t)).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod view_tests {
    use super::*;
    use syphon_coordinator::media::PlaylistVideo;

    #[tokio::test]
    async fn the_cover_of_the_loaded_link_comes_as_a_picture_the_page_can_show() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0u8; 2048]);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n\xff\xd8\xff\xd9");
            }
        });
        let sheets = Sheets { spotify: Spotify::local(base.clone(), base), ..Sheets::default() };
        let link = "https://open.spotify.com/album/x";
        let mut album = Album { title: "Road".into(), tracks: Vec::new(), artwork: Some("https://i.scdn.co/image/0123456789abcdef".into()), kind: "album".into(), artist: None, release_date: None };
        sheets.remember(link, album.clone());
        assert_eq!(sheets.art(link).await, json!("data:image/jpeg;base64,/9j/2Q=="));
        assert_eq!(sheets.art("https://open.spotify.com/album/other").await, Value::Null);
        album.artwork = None;
        sheets.remember(link, album);
        assert_eq!(sheets.art(link).await, Value::Null);
    }

    #[tokio::test]
    async fn an_album_that_cannot_be_read_is_not_tried_again_until_the_review_is_reopened() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let asked = std::sync::Arc::new(AtomicUsize::new(0));
        let counted = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                counted.fetch_add(1, Ordering::SeqCst);
                drop(stream);
            }
        });
        let sheets = Sheets { spotify: Spotify::local(base.clone(), base), ..Sheets::default() };
        let (id, link) = (Uuid::new_v4(), "https://open.spotify.com/album/2222222222222222222222");
        assert!(sheets.album(id, link).await.is_none());
        let first = asked.load(Ordering::SeqCst);
        assert!(first > 0);
        assert!(sheets.album(id, link).await.is_none());
        assert_eq!(asked.load(Ordering::SeqCst), first);
        sheets.reopened(id);
        assert!(sheets.album(id, link).await.is_none());
        assert!(asked.load(Ordering::SeqCst) > first);
    }

    #[test]
    fn the_sheet_gets_each_tracks_title_artist_and_length_apart() {
        let track = |title: &str, ms| AlbumTrack { title: title.into(), url: format!("https://open.spotify.com/track/{title}"), artist: "Band".into(), duration_ms: ms, track_number: None, disc_number: None, explicit: None };
        let album = Album { title: "Road".into(), tracks: vec![track("One", 200_000), track("Two", 3_400_000)], artwork: None, kind: "album".into(), artist: Some("Band".into()), release_date: None };
        let v = view(&Loaded::Collection(album));
        assert_eq!((&v["source"], &v["title"], &v["subtitle"]), (&json!("Spotify album"), &json!("Road"), &json!("Band \u{b7} 2 songs \u{b7} 60 min")));
        assert_eq!(v["items"][0], json!({ "key": "https://open.spotify.com/track/One", "label": "1. Band - One (3:20)", "available": true, "number": 1, "title": "One", "artist": "Band", "duration": "3:20" }));

        let videos = vec![PlaylistVideo { position: 4, title: "Talk".into(), video_id: None, duration: None }];
        let v = view(&Loaded::Playlist(Playlist { title: "Talks".into(), videos }));
        assert_eq!((&v["source"], &v["title"], &v["subtitle"]), (&json!("YouTube playlist"), &json!("Talks"), &json!("0 available videos")));
        assert_eq!(v["items"][0], json!({ "key": "4", "label": "4. Talk (unavailable)", "available": false, "number": 4, "title": "Talk", "artist": "Unavailable", "duration": "" }));
    }
}
