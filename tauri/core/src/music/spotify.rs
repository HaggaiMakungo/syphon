//! Spotify's public pages, read as `MusicMatching.cs` reads them. Nothing is signed in: no cookies,
//! no redirects, and at most 2 MiB from any answer.

use super::{is_spotify_collection, is_spotify_track, Album, AlbumTrack, SpotifyTrack};
use crate::media::clean_tag;
use reqwest::Url;
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const MAXIMUM: usize = 2 * 1024 * 1024;
const ARTWORK_HOSTS: [&str; 3] = ["i.scdn.co", "image-cdn-ak.spotifycdn.com", "image-cdn-fa.spotifycdn.com"];
const NOT_RETURNED: &str = "Spotify did not return the requested information.";

enum Fail {
    /// A message of its own, shown as it is.
    Told(&'static str),
    /// A page that could not be fetched or understood.
    Unreadable,
}

/// Where Spotify is asked. The built app always uses the real hosts.
pub struct Spotify {
    client: reqwest::Client,
    local: Option<(Url, Url)>,
    track_limit: Duration,
    collection_limit: Duration,
}

impl Default for Spotify {
    fn default() -> Self {
        Self::new()
    }
}

impl Spotify {
    pub fn new() -> Self {
        Self::build(None)
    }

    /// For tests: pages come from `open` and artwork from `artwork`, with the same paths. Which
    /// links and artwork addresses are accepted does not change.
    pub fn local(open: Url, artwork: Url) -> Self {
        Self::build(Some((open, artwork)))
    }

    pub fn limits(mut self, track: Duration, collection: Duration) -> Self {
        (self.track_limit, self.collection_limit) = (track, collection);
        self
    }

    fn build(local: Option<(Url, Url)>) -> Self {
        let mut client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
        if local.is_some() {
            client = client.no_proxy();
        }
        Self { client: client.build().unwrap_or_default(), local, track_limit: Duration::from_secs(55), collection_limit: Duration::from_secs(20) }
    }

    /// `ReadTrackAsync`.
    pub async fn read_track(&self, link: &str, cancel: &CancellationToken) -> Result<SpotifyTrack, String> {
        let url = Url::parse(link).ok().filter(is_spotify_track).ok_or("Paste a Spotify track link.")?;
        let id = url.path().trim_matches('/').rsplit('/').next().unwrap_or_default();
        bounded(self.track(id), self.track_limit, cancel, "Track matching timed out. Try again.", "Track details or search results could not be read.").await
    }

    /// `ReadAlbumAsync`: an album or a playlist.
    pub async fn read_album(&self, link: &str, cancel: &CancellationToken) -> Result<Album, String> {
        let url = Url::parse(link).ok().filter(is_spotify_collection).ok_or("Paste a Spotify album or playlist link.")?;
        let (kind, id) = url.path().trim_matches('/').split_once('/').unwrap_or_default();
        bounded(self.album(kind, id), self.collection_limit, cancel, "Loading Spotify details timed out.", "Spotify collection details could not be read.").await
    }

    /// `ReadArtworkAsync`: the JPEG at an accepted artwork address.
    pub async fn read_artwork(&self, url: &str, cancel: &CancellationToken) -> Result<Vec<u8>, String> {
        let url = Url::parse(url).ok().filter(is_artwork).ok_or("Invalid Spotify artwork URL.")?;
        let read = async {
            let bytes = match self.get(&normalized(&url)).await {
                Ok(bytes) => bytes,
                Err(_) => self.get(&format!("https://image-cdn-ak.spotifycdn.com{}", url.path())).await?,
            };
            match bytes.starts_with(&[0xff, 0xd8, 0xff]) {
                true => Ok(bytes),
                false => Err(Fail::Told("Spotify artwork is not a JPEG.")),
            }
        };
        bounded(read, self.track_limit, cancel, NOT_RETURNED, NOT_RETURNED).await
    }

    async fn track(&self, id: &str) -> Result<SpotifyTrack, Fail> {
        let page = self.embed("track", id).await?;
        let entity = entity(&page)?;
        if string(entity, "id")? != id || string(entity, "type")? != "track" {
            return Err(Fail::Told("Spotify returned a different track."));
        }
        let title = clean_tag(&string(entity, "name")?);
        let mut artists = Vec::new();
        for artist in list(entity, "artists")? {
            let name = clean_tag(&string(artist, "name")?);
            if !name.is_empty() {
                artists.push(name);
            }
        }
        let duration = number(entity, "duration")?;
        let artwork = match find_artwork(entity)? {
            Some(artwork) => Some(artwork),
            None => public_artwork(&self.optional_metadata("track", id).await),
        };
        let (Some(artwork), false, Some(primary), true) = (artwork, title.is_empty(), artists.first().cloned(), duration > 0) else {
            return Err(Fail::Told("Spotify did not provide the title, artist, duration and artwork needed to match this track."));
        };
        let track = SpotifyTrack {
            title,
            artist: artists.join(", "),
            duration_ms: duration,
            artwork,
            album: None,
            album_artist: None,
            release_date: release_date(entity),
            track_number: None,
            disc_number: None,
            spotify_url: Some(format!("https://open.spotify.com/track/{id}")),
            primary_artist: Some(primary),
            explicit: entity["isExplicit"].as_bool(),
        };
        Ok(self.enrich(track).await)
    }

    /// `EnrichTrackAsync`: the track's number and album, if Spotify says within 8 seconds.
    async fn enrich(&self, track: SpotifyTrack) -> SpotifyTrack {
        let enriched = async {
            let meta = self.metadata(track.spotify_url.as_deref().unwrap_or_default()).await?;
            let find = |key: &str| meta.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
            let mut enriched = SpotifyTrack { track_number: find("music:album:track"), disc_number: find("music:album:disc"), ..track.clone() };
            let album = find("music:album");
            let Some(id) = album.as_deref().and_then(|a| a.strip_prefix("https://open.spotify.com/album/")).filter(|id| id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric())) else {
                return Ok(enriched);
            };
            let page = self.embed("album", id).await?;
            let album = entity(&page)?;
            (enriched.album, enriched.album_artist) = (text(album, "name"), text(album, "subtitle"));
            enriched.release_date = enriched.release_date.or_else(|| release_date(album));
            Ok::<_, Fail>(enriched)
        };
        match timeout(Duration::from_secs(8), enriched).await {
            Ok(Ok(enriched)) => enriched,
            _ => track,
        }
    }

    async fn album(&self, kind: &str, id: &str) -> Result<Album, Fail> {
        let page = self.embed(kind, id).await?;
        let entity = entity(&page)?;
        if string(entity, "id")? != id || string(entity, "type")? != kind {
            return Err(Fail::Told("Spotify returned a different collection."));
        }
        let mut tracks = Vec::new();
        for item in list(entity, "trackList")? {
            let uri = string(item, "uri")?;
            let Some(track) = uri.strip_prefix("spotify:track:").filter(|t| t.len() == 22 && t.bytes().all(|b| b.is_ascii_alphanumeric())) else { continue };
            let (title, artist, duration_ms) = (clean_tag(&string(item, "title")?), clean_tag(&string(item, "subtitle")?), number(item, "duration")?);
            if !title.is_empty() && !artist.is_empty() && duration_ms > 0 {
                let url = format!("https://open.spotify.com/track/{track}");
                tracks.push(AlbumTrack { title, url, artist, duration_ms, track_number: None, disc_number: None, explicit: item["isExplicit"].as_bool() });
            }
        }
        if tracks.is_empty() {
            return Err(Fail::Told("Spotify did not list any tracks for this collection."));
        }
        let meta = self.optional_metadata(kind, id).await;
        if kind == "album" {
            let positions = album_positions(&meta);
            for track in &mut tracks {
                if let Some((number, disc)) = positions.get(track.url.as_str()) {
                    (track.track_number, track.disc_number) = (number.clone(), disc.clone());
                }
            }
        }
        let artwork = find_artwork(entity)?.or_else(|| public_artwork(&meta));
        let release = release_date(entity).or_else(|| meta.iter().find(|(k, _)| k == "music:release_date").map(|(_, v)| v.clone()));
        Ok(Album { title: clean_tag(&string(entity, "name")?), tracks, artwork, kind: kind.into(), artist: text(entity, "subtitle"), release_date: release })
    }

    async fn get(&self, url: &str) -> Result<Vec<u8>, Fail> {
        let mut url = Url::parse(url).map_err(|_| Fail::Unreadable)?;
        if let Some((open, artwork)) = &self.local {
            let base = match url.host_str() {
                Some("open.spotify.com") => open,
                Some(host) if ARTWORK_HOSTS.contains(&host) => artwork,
                _ => return Err(Fail::Unreadable),
            };
            url = base.join(url.path()).map_err(|_| Fail::Unreadable)?;
        }
        let mut response = self.client.get(url).send().await.map_err(|_| Fail::Unreadable)?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(Fail::Told(NOT_RETURNED));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Fail::Unreadable)? {
            if body.len() + chunk.len() > MAXIMUM {
                return Err(Fail::Told("Spotify response was too large."));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    /// The `__NEXT_DATA__` object of an embed page.
    async fn embed(&self, kind: &str, id: &str) -> Result<Value, Fail> {
        let body = self.get(&format!("https://open.spotify.com/embed/{kind}/{id}")).await?;
        let html = String::from_utf8_lossy(&body);
        let mut rest = html.as_ref();
        while let Some(at) = rest.find("<script") {
            rest = &rest[at + "<script".len()..];
            let Some((tag, body)) = rest.split_once('>') else { break };
            if tag.contains("id=\"__NEXT_DATA__\"") {
                if let Some((json, _)) = body.split_once("</script>") {
                    return serde_json::from_str(json).map_err(|_| Fail::Unreadable);
                }
            }
        }
        Err(Fail::Told("Spotify did not provide the requested details."))
    }

    /// The `music:` and `og:image` meta tags of a public page.
    async fn metadata(&self, url: &str) -> Result<Vec<(String, String)>, Fail> {
        let body = self.get(url).await?;
        let html = String::from_utf8_lossy(&body);
        let mut found = Vec::new();
        for tag in html.split("<meta ").skip(1) {
            let Some(rest) = tag.strip_prefix("name=\"").or_else(|| tag.strip_prefix("property=\"")) else { continue };
            let Some((key, rest)) = rest.split_once('"') else { continue };
            let Some((value, _)) = rest.strip_prefix(" content=\"").and_then(|v| v.split_once('"')) else { continue };
            if key == "og:image" || key.starts_with("music:") && key.len() > "music:".len() {
                found.push((key.to_string(), decode(value)));
            }
        }
        Ok(found)
    }

    /// The meta tags if they arrive within 5 seconds; nothing needs them.
    async fn optional_metadata(&self, kind: &str, id: &str) -> Vec<(String, String)> {
        match timeout(Duration::from_secs(5), self.metadata(&format!("https://open.spotify.com/{kind}/{id}"))).await {
            Ok(Ok(found)) => found,
            _ => Vec::new(),
        }
    }
}

async fn bounded<T>(work: impl Future<Output = Result<T, Fail>>, limit: Duration, cancel: &CancellationToken, late: &str, unreadable: &str) -> Result<T, String> {
    tokio::select! {
        _ = cancel.cancelled() => Err("Cancelled.".into()),
        done = timeout(limit, work) => match done {
            Err(_) => Err(late.into()),
            Ok(Err(Fail::Told(message))) => Err(message.into()),
            Ok(Err(Fail::Unreadable)) => Err(unreadable.into()),
            Ok(Ok(value)) => Ok(value),
        },
    }
}

fn entity(page: &Value) -> Result<&Value, Fail> {
    page.pointer("/props/pageProps/state/data/entity").filter(|e| e.is_object()).ok_or(Fail::Unreadable)
}

/// A member that must be there: a string, or `null` for none.
fn string(value: &Value, key: &str) -> Result<String, Fail> {
    match value.get(key) {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(Value::Null) => Ok(String::new()),
        _ => Err(Fail::Unreadable),
    }
}

fn number(value: &Value, key: &str) -> Result<i32, Fail> {
    value.get(key).and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).ok_or(Fail::Unreadable)
}

fn list<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, Fail> {
    value.get(key).and_then(Value::as_array).ok_or(Fail::Unreadable)
}

fn text(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().map(String::from)
}

fn release_date(entity: &Value) -> Option<String> {
    entity["releaseDate"]["isoString"].as_str().map(|date| date.split('T').next().unwrap_or_default().to_string())
}

fn is_artwork(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| ARTWORK_HOSTS.contains(&host))
        && url.path().strip_prefix("/image/").is_some_and(|hash| (16..=128).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn normalized(url: &Url) -> String {
    format!("https://i.scdn.co{}", url.path())
}

/// The largest picture up to 640 pixels wide that is on an accepted host.
fn find_artwork(entity: &Value) -> Result<Option<String>, Fail> {
    let Some(images) = entity["visualIdentity"]["image"].as_array() else { return Ok(None) };
    let mut sized: Vec<(i64, &Value)> = images.iter().filter_map(|i| Some((i["maxWidth"].as_i64().filter(|w| *w <= 640)?, i))).collect();
    sized.sort_by_key(|(width, _)| std::cmp::Reverse(*width));
    for (_, image) in sized {
        if let Some(url) = Url::parse(&string(image, "url")?).ok().filter(is_artwork) {
            return Ok(Some(normalized(&url)));
        }
    }
    Ok(None)
}

fn public_artwork(meta: &[(String, String)]) -> Option<String> {
    let (_, value) = meta.iter().find(|(key, _)| key == "og:image")?;
    Url::parse(value).ok().filter(is_artwork).map(|url| normalized(&url))
}

/// Track and disc numbers of an album's tracks, by track link (`AlbumPositions`).
fn album_positions(meta: &[(String, String)]) -> HashMap<&str, (Option<String>, Option<String>)> {
    let mut positions: HashMap<&str, (Option<String>, Option<String>)> = HashMap::new();
    let mut track = None;
    for (key, value) in meta {
        if key == "music:song" {
            track = Some(value.as_str());
            positions.entry(value).or_default();
        } else if let (Some(track), "music:song:disc" | "music:song:track") = (track, key.as_str()) {
            if value.parse::<i32>().is_ok_and(|n| n > 0) {
                let position = positions.entry(track).or_default();
                match key.ends_with(":disc") {
                    true => position.1 = Some(value.clone()),
                    false => position.0 = Some(value.clone()),
                }
            }
        }
    }
    positions
}

/// The HTML character references a meta value can hold.
fn decode(value: &str) -> String {
    let mut parts = value.split('&');
    let mut text = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let decoded = part.split_once(';').and_then(|(name, rest)| {
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let digits = name.strip_prefix('#')?;
                    let code = match digits.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => digits.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, rest))
        });
        match decoded {
            Some((c, rest)) => {
                text.push(c);
                text.push_str(rest);
            }
            None => {
                text.push('&');
                text.push_str(part);
            }
        }
    }
    text
}
