//! Choosing a YouTube upload for a Spotify track: the matching half of `MusicMatching.cs` and the
//! search half of `YoutubeTools.cs`.

use super::{Album, MusicMatch, Spotify, SpotifyTrack, DURATION_TOLERANCE_SECONDS};
use crate::media::{common_arguments, inspect_page, run, youtube_video_id, Lookup, MediaInfo, Tool};
use reqwest::Url;
use serde_json::Value;
use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use unicode_normalization::UnicodeNormalization;

const LATE: &str = "Track matching timed out. Try again.";

/// A search result offered while reviewing a track.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub title: String,
    pub channel: String,
    pub url: Url,
    pub duration_seconds: Option<f64>,
}

/// Lower-case words of letters and digits, after compatibility normalisation.
pub fn normalize(value: &str) -> String {
    let folded = value.nfkc().collect::<String>().to_lowercase();
    folded.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
}

/// A title's words, with "six" and "6" alike.
pub fn song_words(title: &str) -> Vec<String> {
    normalize(title).split_whitespace().map(|word| if word == "six" { "6".into() } else { word.into() }).collect()
}

/// `text` with every whole word `from` (ignoring ASCII case if asked) written as `to`.
fn replace_word(text: &str, from: &str, to: &str, any_case: bool) -> String {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let (mut out, mut at) = (String::new(), 0);
    while let Some(c) = text[at..].chars().next() {
        let end = at + from.len();
        let same = text.get(at..end).is_some_and(|found| if any_case { found.eq_ignore_ascii_case(from) } else { found == from });
        if same && !word(text[..at].chars().next_back()) && !word(text[end..].chars().next()) {
            out.push_str(to);
            at = end;
        } else {
            out.push(c);
            at += c.len_utf8();
        }
    }
    out
}

pub fn recovery_queries(track: &SpotifyTrack) -> Vec<String> {
    let artist = track.primary_artist.as_ref().unwrap_or(&track.artist);
    let mut title = replace_word(&track.title, "6", "Six", false);
    if title == track.title {
        title = replace_word(&title, "Six", "6", true);
    }
    let mut queries = vec![format!("{artist} {title} official audio"), format!("{artist} {} lyrics", track.title)];
    if let Some(album) = track.album.as_ref().filter(|a| !a.trim().is_empty()) {
        queries.push(format!("{artist} {} {album}", track.title));
    }
    queries
}

/// 0 for an audio or lyrics upload, 2 for a music video, 1 otherwise.
pub fn upload_preference(title: &str) -> i32 {
    let words = format!(" {} ", normalize(title));
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| words.contains(&format!(" {phrase} ")));
    if says(&["official video", "music video"]) {
        2
    } else if says(&["audio", "lyrics", "lyric video"]) {
        0
    } else {
        1
    }
}

fn is_remaster_tag(tag: &str) -> bool {
    let words: Vec<String> = normalize(tag).split_whitespace().map(String::from).collect();
    let has_master = words.iter().any(|w| matches!(w.as_str(), "remaster" | "remastered" | "master"));
    has_master
        && words.iter().all(|w| {
            matches!(w.as_str(), "remaster" | "remastered" | "master" | "mix" | "version" | "digital")
                || (w.len() == 4 && w.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// `raw` without one remaster ending. Only one: in "Band - Master (2011 Remaster)", "Master" is the song.
fn strip_remaster_ending(raw: &str) -> &str {
    let raw = raw.trim_end();
    let bracketed = |open: char, close: char| raw.strip_suffix(close)?.rsplit_once(open);
    [bracketed('(', ')'), bracketed('[', ']'), raw.rsplit_once(" - ")]
        .into_iter()
        .flatten()
        .find(|(before, ending)| !before.trim().is_empty() && is_remaster_tag(ending))
        .map_or(raw, |(before, _)| before.trim_end())
}

fn strip_featured(words: &[String], track_artists: &[Vec<String>]) -> Vec<String> {
    let mut out = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        if matches!(words[i].as_str(), "feat" | "ft" | "featuring") {
            let mut j = i + 1;
            let mut matched = false;
            loop {
                let start = if matched && words.get(j).is_some_and(|w| matches!(w.as_str(), "and" | "x")) {
                    j + 1
                } else {
                    j
                };
                if let Some(artist) = track_artists.iter().find(|a| words.get(start..start + a.len()).is_some_and(|slice| slice == a.as_slice())) {
                    j = start + artist.len();
                    matched = true;
                } else {
                    break;
                }
            }
            if matched {
                i = j;
                continue;
            }
        }
        out.push(words[i].clone());
        i += 1;
    }
    out
}

/// Entries of about the right length that are this song by this artist.
fn candidates(track: &SpotifyTrack, entries: &[Value], window: f64) -> Vec<MusicMatch> {
    // Longest first, so that one ending never hides a longer one.
    const ENDINGS: [&str; 9] = [" official music video", " official video", " official audio", " music video", " lyric video", " lyrics", " audio", " hd", " 4k"];
    let mut track_artists: Vec<Vec<String>> = track.artist.split(',').map(song_words).filter(|w| !w.is_empty()).collect();
    track_artists.sort_by(|a, b| b.len().cmp(&a.len()));
    let title = strip_featured(&song_words(strip_remaster_ending(&track.title)), &track_artists).join(" ");
    let artist = normalize(track.primary_artist.as_ref().unwrap_or(&track.artist));
    let expected = f64::from(track.duration_ms) / 1000.0;
    let eq = |a: &str, b: &str| a == b || a.replace(' ', "") == b.replace(' ', "");
    entries
        .iter()
        .filter_map(|entry| {
            let text = |key: &str| entry[key].as_str().unwrap_or_default();
            let id = text("id");
            let seconds = entry["duration"].as_f64().filter(|s| s.is_finite() && (s - expected).abs() <= window)?;
            if !is_video_id(id) {
                return None;
            }
            let raw_title = text("title");
            let words = song_words(raw_title).join(" ");
            let channel = normalize(&format!("{} {}", text("channel"), text("uploader")));
            let stripped = strip_featured(&song_words(strip_remaster_ending(raw_title)), &track_artists).join(" ");
            // As written too: "Band - Master" is a song, not a song's remaster.
            let same_song = [stripped.as_str(), words.as_str()].into_iter().any(|mut clean| {
                while let Some(shorter) = ENDINGS.iter().find_map(|ending| clean.strip_suffix(ending)) {
                    clean = shorter;
                }
                eq(clean, &title) || eq(clean, &format!("{artist} {title}")) || eq(clean, &format!("{title} {artist}"))
            });
            if !same_song || !format!(" {words} {channel} ").contains(&format!(" {artist} ")) {
                return None;
            }
            Some(MusicMatch { track: track.clone(), video: watch(id)?, video_title: raw_title.into(), video_seconds: seconds })
        })
        .collect()
}

fn is_video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn watch(id: &str) -> Option<Url> {
    Url::parse(&format!("https://www.youtube.com/watch?v={id}")).ok()
}

/// Best first: the preferred kind of upload, then the closest length.
fn rank(track: &SpotifyTrack, a: &MusicMatch, b: &MusicMatch) -> std::cmp::Ordering {
    let expected = f64::from(track.duration_ms) / 1000.0;
    let off = |m: &MusicMatch| (m.video_seconds - expected).abs();
    upload_preference(&a.video_title).cmp(&upload_preference(&b.video_title)).then_with(|| off(a).total_cmp(&off(b)))
}

/// The best entry within 5 seconds.
pub fn pick(track: &SpotifyTrack, entries: &[Value]) -> Option<MusicMatch> {
    candidates(track, entries, DURATION_TOLERANCE_SECONDS).into_iter().min_by(|a, b| rank(track, a, b))
}

/// Entries within 8 seconds, best first: their search lengths are worth checking.
pub fn near_matches(track: &SpotifyTrack, entries: &[Value]) -> Vec<MusicMatch> {
    let mut near = candidates(track, entries, 8.0);
    near.sort_by(|a, b| rank(track, a, b));
    near
}

enum SearchError {
    Unreadable,
    Told(String),
}

async fn entries(lookup: &Lookup, query: &str, count: usize, cancel: &CancellationToken) -> Result<Vec<Value>, SearchError> {
    let ytdlp = lookup.find(Tool::YtDlp).map_err(SearchError::Told)?;
    let node = lookup.find(Tool::Node).map_err(SearchError::Told)?;
    let youtube = Url::parse("https://www.youtube.com/").map_err(|_| SearchError::Unreadable)?;
    let mut args = common_arguments(&youtube, &node);
    if let Some(at) = args.iter().position(|arg| arg == "--use-extractors") {
        args[at + 1] = "youtube:search,youtube".into();
    }
    args.extend(["--flat-playlist", "--dump-single-json", "--"].map(String::from));
    args.push(format!("ytsearch{count}:{query}"));
    let json = run(&ytdlp, Tool::YtDlp, &args, None, cancel, Duration::from_secs(60)).await.map_err(|error| SearchError::Told(error.message))?;
    let root: Value = serde_json::from_str(json.trim()).map_err(|_| SearchError::Unreadable)?;
    Ok(root["entries"].as_array().cloned().unwrap_or_default())
}

/// `SearchAsync`: what yt-dlp finds for `query`.
pub async fn search(lookup: &Lookup, query: &str, count: usize, cancel: &CancellationToken) -> Result<Vec<Value>, String> {
    entries(lookup, query, count, cancel).await.map_err(|error| match error {
        SearchError::Unreadable => "Search results could not be read.".into(),
        SearchError::Told(message) => message,
    })
}

/// Runs `work` for at most `limit`; on time-out its tools are stopped before this returns.
async fn within<T>(limit: Duration, cancel: &CancellationToken, late: &str, work: impl FnOnce(CancellationToken) -> T) -> Result<T::Output, String>
where
    T: Future,
{
    let stop = cancel.child_token();
    let running = work(stop.clone());
    tokio::pin!(running);
    tokio::select! {
        done = &mut running => Ok(done),
        _ = tokio::time::sleep(limit) => {
            stop.cancel();
            running.await;
            Err(late.into())
        }
    }
}

/// `MatchMusicAsync`: one search, then more specific ones, then a closer look at near misses.
pub async fn match_music(lookup: &Lookup, track: &SpotifyTrack, cancel: &CancellationToken) -> Result<Option<MusicMatch>, String> {
    let artist = track.primary_artist.as_ref().unwrap_or(&track.artist);
    let audio = |found: &Option<MusicMatch>| found.as_ref().is_some_and(|m| upload_preference(&m.video_title) == 0);
    let mut all = search(lookup, &format!("{artist} {}", track.title), 12, cancel).await?;
    let mut best = pick(track, &all);
    if audio(&best) {
        return Ok(best);
    }
    for query in recovery_queries(track) {
        all.extend(search(lookup, &query, 15, cancel).await?);
        best = pick(track, &all);
        if audio(&best) {
            return Ok(best);
        }
    }

    let preference = best.as_ref().map(|m| upload_preference(&m.video_title));
    let mut seen = HashSet::new();
    let near = near_matches(track, &all)
        .into_iter()
        .filter(|m| preference.is_none_or(|p| upload_preference(&m.video_title) < p))
        .filter(|m| seen.insert(m.video.to_string()))
        .take(3);
    for candidate in near {
        // An unavailable candidate does not rule out the others.
        let inspected = inspect_page(lookup, &candidate.video, None, cancel).await;
        if cancel.is_cancelled() {
            return Err("Cancelled.".into());
        }
        if inspected.as_ref().is_err_and(|error| error.category == "bot-check") {
            break;
        }
        let expected = f64::from(track.duration_ms) / 1000.0;
        if let Some(seconds) = inspected.ok().and_then(|info| info.duration).filter(|s| (s - expected).abs() <= DURATION_TOLERANCE_SECONDS) {
            return Ok(Some(MusicMatch { video_seconds: seconds, ..candidate }));
        }
    }
    Ok(best)
}

async fn match_within(lookup: &Lookup, track: &SpotifyTrack, cancel: &CancellationToken) -> Result<Option<MusicMatch>, String> {
    within(Duration::from_secs(55), cancel, LATE, |stop| async move { match_music(lookup, track, &stop).await }).await?
}

/// `FindAsync`: the upload for a Spotify track link.
pub async fn find(spotify: &Spotify, lookup: &Lookup, link: &str, cancel: &CancellationToken) -> Result<Option<MusicMatch>, String> {
    let track = spotify.read_track(link, cancel).await?;
    match_within(lookup, &track, cancel).await
}

/// `FindAlbumTrackAsync`. A playlist's tracks are read one by one for their own details.
pub async fn find_album_track(spotify: &Spotify, lookup: &Lookup, album: &Album, track_url: &str, cancel: &CancellationToken) -> Result<Option<MusicMatch>, String> {
    let row = album.tracks.iter().find(|t| t.url == track_url).ok_or("Select a track from the loaded album.")?;
    if album.kind == "playlist" {
        return find(spotify, lookup, &row.url, cancel).await;
    }
    let artwork = match &album.artwork {
        Some(artwork) => artwork.clone(),
        None => spotify.read_track(&row.url, cancel).await?.artwork,
    };
    let track = SpotifyTrack {
        title: row.title.clone(),
        artist: row.artist.clone(),
        duration_ms: row.duration_ms,
        artwork,
        album: Some(album.title.clone()),
        album_artist: album.artist.clone(),
        release_date: album.release_date.clone(),
        track_number: row.track_number.clone(),
        disc_number: row.disc_number.clone(),
        spotify_url: Some(row.url.clone()),
        primary_artist: Some(row.artist.split(',').next().unwrap_or_default().trim().into()),
        explicit: row.explicit,
    };
    match_within(lookup, &track, cancel).await
}

pub(crate) async fn resolve_reviewed_track(spotify: &Spotify, album: &Album, title: &str, cancel: &CancellationToken) -> Result<SpotifyTrack, String> {
    let mut seen = HashSet::new();
    let rows: Vec<_> = album.tracks.iter().filter(|t| t.title == title && seen.insert(t.url.as_str())).collect();
    let [row] = rows.as_slice() else { return Err("The collection must contain one track with that title.".into()) };
    match (album.kind.as_str(), &album.artwork) {
        ("album", Some(artwork)) => Ok(SpotifyTrack {
            title: row.title.clone(),
            artist: row.artist.clone(),
            duration_ms: row.duration_ms,
            artwork: artwork.clone(),
            album: Some(album.title.clone()),
            album_artist: album.artist.clone(),
            release_date: album.release_date.clone(),
            track_number: row.track_number.clone(),
            disc_number: row.disc_number.clone(),
            spotify_url: Some(row.url.clone()),
            primary_artist: None,
            explicit: row.explicit,
        }),
        _ => spotify.read_track(&row.url, cancel).await,
    }
}

/// `InspectReviewedVersionAsync` for a title of an album or playlist.
pub async fn inspect_reviewed(spotify: &Spotify, lookup: &Lookup, album: &Album, title: &str, video: &str, cancel: &CancellationToken) -> Result<MusicMatch, String> {
    let track = resolve_reviewed_track(spotify, album, title, cancel).await?;
    inspect_reviewed_track(lookup, &track, video, cancel).await
}

/// A video the person chose for a track: any length, as long as it has sound.
pub async fn inspect_reviewed_track(lookup: &Lookup, track: &SpotifyTrack, video: &str, cancel: &CancellationToken) -> Result<MusicMatch, String> {
    let url = Url::parse(video)
        .ok()
        .filter(|u| u.scheme() == "https" && u.username().is_empty() && u.password().is_none())
        .ok_or("Paste an individual YouTube video link.")?;
    let canonical = watch(&youtube_video_id(&url)?).ok_or("Paste an individual YouTube video link.")?;
    let info: MediaInfo = inspect_page(lookup, &canonical, None, cancel).await.map_err(|error| error.message)?;
    let seconds = info.duration.filter(|s| info.has_audio && s.is_finite() && *s > 0.0).ok_or("This video does not expose audio and a duration.")?;
    Ok(MusicMatch { track: track.clone(), video: canonical, video_title: info.title.unwrap_or_else(|| "YouTube video".into()), video_seconds: seconds })
}

/// `SearchMusicCandidatesAsync`: what the review sheet offers.
pub async fn search_candidates(lookup: &Lookup, query: &str, count: usize, cancel: &CancellationToken) -> Result<Vec<Candidate>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let found = within(Duration::from_secs(25), cancel, "YouTube search timed out. Try again.", |stop| async move { entries(lookup, query, count.clamp(1, 15), &stop).await }).await?;
    let found = found.map_err(|error| match error {
        SearchError::Unreadable => "YouTube search results could not be read.".to_string(),
        SearchError::Told(message) => message,
    })?;
    Ok(found
        .iter()
        .filter_map(|entry| {
            let text = |key: &str| entry[key].as_str().unwrap_or_default();
            let or = |value: &str, otherwise: &str, cap: usize| if value.is_empty() { otherwise.to_string() } else { value.chars().take(cap).collect() };
            let id = Some(text("id")).filter(|id| is_video_id(id))?;
            let channel = Some(text("channel")).filter(|c| !c.is_empty()).unwrap_or(text("uploader"));
            Some(Candidate {
                title: or(text("title"), "YouTube video", 300),
                channel: or(channel, "YouTube", 160),
                url: watch(id)?,
                duration_seconds: entry["duration"].as_f64().filter(|d| d.is_finite() && *d > 0.0),
            })
        })
        .collect())
}
