//! Playlists and Spotify collections: the group rules of `DownloadCoordinator.cs`.

use super::{playlist_order, BrowserDownload, Coordinator, CLOSING, GONE};
use crate::media::{inspect_page, youtube_video_id, Playlist, PlaylistVideo, PLAYLIST_1080};
use crate::model::{State, Task};
use crate::music::{resolve_reviewed_track, Album, MusicMatch, SpotifyCollection, SpotifyTrack, YoutubePlaylistDownload};
use crate::names::leaf_filename;
use reqwest::Url;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// A collection track that still needs the person: one that failed, or one never matched.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewItem {
    pub failed_task: Option<Uuid>,
    pub title: String,
    pub artist: String,
    pub duration_ms: Option<i32>,
    pub spotify_url: Option<String>,
    pub reason: Option<String>,
    pub unmatched: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Review {
    pub collection: Uuid,
    pub name: String,
    pub source_url: Option<String>,
    pub items: Vec<ReviewItem>,
}

const UNMATCHED: &str = "No automatic YouTube match within \u{b1}5s";

/// A new folder under `root` named after a playlist or collection (`CreateUniqueSubfolder`).
pub fn unique_subfolder(root: &Path, title: Option<&str>, fallback: &str) -> std::io::Result<PathBuf> {
    let root = std::path::absolute(root)?;
    std::fs::create_dir_all(&root)?;
    let named = title.and_then(|t| leaf_filename(t.trim())).unwrap_or_else(|| fallback.into());
    // Like C#, the cap counts UTF-16 units.
    let mut units = 0;
    let cut: String = named.chars().take_while(|c| {
        units += c.len_utf16();
        units <= 80
    }).collect();
    let cleaned = Some(cut.trim_matches([' ', '.'])).filter(|n| !n.is_empty()).unwrap_or(fallback);
    let mut target = root.join(cleaned);
    let mut number = 2;
    while target.exists() {
        target = root.join(format!("{cleaned} ({number})"));
        number += 1;
    }
    std::fs::create_dir_all(&target)?;
    Ok(target)
}

impl Coordinator {
    /// Queues the chosen videos in their own folder as one group (`QueueYoutubePlaylist`).
    /// `format` is `best`, `1080` or `mp3`.
    pub fn queue_playlist(&self, playlist: &Playlist, videos: &[PlaylistVideo], root: &Path, format: &str, start: bool) -> Result<Vec<Task>, String> {
        let available: Vec<(&PlaylistVideo, &str)> = videos.iter().filter_map(|v| Some((v, v.video_id.as_deref()?))).collect();
        if available.is_empty() {
            return Err("Select at least one available video from the playlist.".into());
        }
        let folder = unique_subfolder(root, Some(&playlist.title), "YouTube playlist").map_err(|e| e.to_string())?;
        let group = YoutubePlaylistDownload { id: Uuid::new_v4(), title: playlist.title.clone(), video_count: available.len() as i32 };
        let mut queued = Vec::with_capacity(available.len());
        for (video, id) in available {
            let request = BrowserDownload {
                request_id: Uuid::new_v4(),
                url: format!("https://www.youtube.com/watch?v={id}"),
                folder: folder.clone(),
                title: Some(video.title.clone()),
                format: Some(if format == "mp3" { "mp3" } else { "mp4" }.into()),
                youtube_format: (format == "1080").then(|| PLAYLIST_1080.into()),
                ..Default::default()
            };
            queued.push(self.queue_member(request, |t| t.youtube_playlist = Some(group.clone()))?);
        }
        self.start_members(&queued, start)
    }

    /// Queues one matched Spotify track (`QueueSpotifyTrack`).
    pub fn queue_spotify_track(&self, matched: &MusicMatch, folder: &Path, format: &str, start: bool) -> Result<Task, String> {
        let id = self.queue_match(matched, folder, format, None)?;
        self.start_members(&[id], start)?.pop().ok_or_else(|| GONE.into())
    }

    /// Queues the matched tracks of an album or playlist in their own folder as one group
    /// (`QueueSpotifyCollection`). `unmatched` titles still count towards its size.
    #[allow(clippy::too_many_arguments)]
    pub fn queue_spotify_collection(&self, album: &Album, matches: &[MusicMatch], unmatched: &[String], source: &str, root: &Path, format: &str, start: bool) -> Result<Vec<Task>, String> {
        if matches.is_empty() {
            return Err("No matching audio streams could be found for the selected tracks.".into());
        }
        let folder = unique_subfolder(root, Some(&album.title), "Spotify collection").map_err(|e| e.to_string())?;
        // Only a playlist's order is its own: an album's tracks already carry their numbers.
        let positions = (album.kind == "playlist").then(|| playlist_order::positions(album.tracks.iter().map(|t| t.url.as_str())));
        let group = SpotifyCollection {
            id: Uuid::new_v4(),
            name: album.title.clone(),
            track_count: (matches.len() + unmatched.len()) as i32,
            unmatched: unmatched.to_vec(),
            source_url: Some(source.into()),
            positions,
        };
        let queued = matches.iter().map(|m| self.queue_match(m, &folder, format, Some(&group))).collect::<Result<Vec<_>, _>>()?;
        self.start_members(&queued, start)
    }

    fn queue_match(&self, matched: &MusicMatch, folder: &Path, format: &str, group: Option<&SpotifyCollection>) -> Result<Uuid, String> {
        let request = BrowserDownload {
            request_id: Uuid::new_v4(),
            url: matched.video.to_string(),
            folder: folder.to_path_buf(),
            title: Some(track_name(&matched.track, group)),
            format: Some(format.into()),
            ..Default::default()
        };
        self.queue_member(request, |t| (t.spotify_track, t.spotify_collection) = (Some(matched.track.clone()), group.cloned()))
    }

    /// The tracks in list order.
    fn members(&self, collection: Uuid) -> Vec<Task> {
        let mut members = self.tasks();
        members.retain(|t| t.spotify_collection.as_ref().is_some_and(|g| g.id == collection));
        members
    }

    /// What is left to review (`GetSpotifyReviewSnapshot`): failed tracks, then unmatched titles.
    pub fn review(&self, collection: Uuid) -> Option<Review> {
        let members = self.members(collection);
        let group = members.first()?.spotify_collection.clone()?;
        let artist = |t: &Task| t.spotify_track.as_ref().map(|s| s.primary_artist.clone().unwrap_or_else(|| s.artist.clone()));
        let fallback = members.iter().filter_map(artist).find(|a| !a.trim().is_empty()).unwrap_or_else(|| group.name.clone());
        let mut items: Vec<ReviewItem> = members
            .iter()
            .filter(|t| matches!(t.state, State::Failed | State::Cancelled))
            .map(|member| {
                let track = member.spotify_track.as_ref();
                let filename = || member.destination.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                ReviewItem {
                    failed_task: Some(member.id),
                    title: track.map_or_else(filename, |t| t.title.clone()),
                    artist: track.map_or_else(|| fallback.clone(), |t| t.artist.clone()),
                    duration_ms: track.map(|t| t.duration_ms),
                    spotify_url: track.and_then(|t| t.spotify_url.clone()),
                    reason: Some(if member.message.trim().is_empty() { format!("{:?}", member.state) } else { member.message.clone() }),
                    unmatched: false,
                }
            })
            .collect();
        let mut seen = HashSet::new();
        for title in group.unmatched.iter().filter(|title| seen.insert(title.to_uppercase())) {
            items.push(ReviewItem { failed_task: None, title: title.clone(), artist: fallback.clone(), duration_ms: None, spotify_url: None, reason: Some(UNMATCHED.into()), unmatched: true });
        }
        Some(Review { collection, name: group.name, source_url: group.source_url, items })
    }

    /// Downloads the video the person chose for a reviewed track
    /// (`ApproveSpotifyReviewCandidateAsync`). Its length is not held against it.
    pub async fn approve(&self, collection: Uuid, item: &ReviewItem, video: &Url, album: Option<&Album>, cancel: &CancellationToken) -> Result<(), String> {
        let chosen = Some(video)
            .filter(|v| v.scheme() == "https")
            .and_then(|v| youtube_video_id(v).ok())
            .and_then(|id| Url::parse(&format!("https://www.youtube.com/watch?v={id}")).ok())
            .ok_or("Paste an individual YouTube watch link first.")?;
        if let Some(failed) = item.failed_task {
            return self.replace_failed_spotify_source(failed, &chosen);
        }
        let members = self.members(collection);
        let (Some(first), Some(group)) = (members.first(), members.first().and_then(|t| t.spotify_collection.clone())) else {
            return Err("Spotify collection could not be found.".into());
        };
        let folder = first.destination.parent().ok_or("Choose a destination filename.")?.to_path_buf();
        let format = first.media_format.clone().filter(|f| !f.is_empty()).unwrap_or_else(|| "mp3".into());
        let (lookup, spotify) = {
            let inner = self.shared.lock();
            (inner.tools.clone(), inner.spotify.clone())
        };

        let mut album = album.cloned();
        if let (None, Some(source)) = (&album, group.source_url.as_deref().filter(|s| !s.trim().is_empty())) {
            album = Some(spotify.read_album(source, cancel).await?);
        }
        let wanted = item.title.to_uppercase();
        let row = album.as_ref().and_then(|a| Some((a, a.tracks.iter().find(|t| t.title.to_uppercase() == wanted)?)));
        let (matched, blocked_diag) = match row {
            Some((album, row)) => {
                let track = resolve_reviewed_track(&spotify, album, &row.title, cancel).await?;
                match inspect_page(&lookup, &chosen, None, cancel).await {
                    Ok(info) => {
                        let seconds = info.duration.filter(|s| info.has_audio && s.is_finite() && *s > 0.0).ok_or("This video does not expose audio and a duration.")?;
                        (MusicMatch { track, video: chosen.clone(), video_title: info.title.unwrap_or_else(|| "YouTube video".into()), video_seconds: seconds }, None)
                    }
                    Err(error) if error.category == "bot-check" => {
                        let seconds = track.duration_ms as f64 / 1000.0;
                        let title = track.title.clone();
                        (MusicMatch { track, video: chosen.clone(), video_title: title, video_seconds: seconds }, Some(error.diagnostic()))
                    }
                    Err(error) => return Err(error.message),
                }
            }
            None => {
                let info = inspect_page(&lookup, &chosen, None, cancel).await.map_err(|e| e.message)?;
                let seconds = info.duration.filter(|s| info.has_audio && s.is_finite() && *s > 0.0).ok_or("This video does not expose audio and a duration.")?;
                let sample = members.iter().find_map(|m| m.spotify_track.as_ref());
                let artwork = album.as_ref().and_then(|a| a.artwork.clone()).or_else(|| sample.map(|t| t.artwork.clone())).ok_or("Spotify collection metadata could not be loaded for this track.")?;
                let track = SpotifyTrack {
                    title: item.title.clone(),
                    artist: item.artist.clone(),
                    duration_ms: (seconds * 1000.0).round() as i32,
                    artwork,
                    album: album.as_ref().map(|a| a.title.clone()).or_else(|| sample.and_then(|t| t.album.clone())).or_else(|| Some(group.name.clone())),
                    album_artist: album.as_ref().and_then(|a| a.artist.clone()).or_else(|| sample.and_then(|t| t.album_artist.clone())),
                    release_date: album.as_ref().and_then(|a| a.release_date.clone()).or_else(|| sample.and_then(|t| t.release_date.clone())),
                    track_number: None,
                    disc_number: None,
                    spotify_url: None,
                    primary_artist: Some(item.artist.split(',').next().unwrap_or_default().trim().into()),
                    explicit: None,
                };
                (MusicMatch { track, video: chosen.clone(), video_title: info.title.unwrap_or_else(|| item.title.clone()), video_seconds: seconds }, None)
            }
        };

        let mut updated = group.clone();
        updated.unmatched.retain(|t| t.to_uppercase() != wanted);
        updated.track_count = updated.track_count.max(members.len() as i32 + 1);
        let request = BrowserDownload {
            request_id: Uuid::new_v4(),
            url: matched.video.to_string(),
            folder,
            title: Some(track_name(&matched.track, Some(&updated))),
            format: Some(format),
            ..Default::default()
        };
        let blocked = blocked_diag.is_some();
        let id = self.queue_member(request, |t| {
            (t.spotify_track, t.spotify_collection, t.approved_spotify_version) = (Some(matched.track.clone()), Some(updated), true);
            if let Some(diag) = blocked_diag {
                t.failure_code = Some("bot-check".into());
                t.diagnostic = diag;
                t.message = super::BOT_CHECK_COLLECTION_MESSAGE.into();
            }
        })?;
        if !blocked {
            self.start_members(&[id], true)?;
        }
        self.resolve_unmatched(collection, &item.title, false)
    }

    /// Gives up on a reviewed track (`SkipSpotifyReviewItemAsync`): the group expects one fewer.
    pub async fn skip(&self, collection: Uuid, item: &ReviewItem) -> Result<(), String> {
        match item.failed_task {
            Some(failed) => {
                self.remove(failed, true).await?;
                self.shrink_collection(collection)
            }
            None => self.resolve_unmatched(collection, &item.title, true),
        }
    }

    /// Records one member of a group, paused until the whole group is in the list.
    fn queue_member(&self, request: BrowserDownload, mark: impl FnOnce(&mut Task)) -> Result<Uuid, String> {
        match self.accept_with(request, false, mark) {
            Ok(accepted) => Ok(accepted.task_id),
            Err(crate::AcceptError::Rejected(message) | crate::AcceptError::Unavailable(message)) => Err(message),
        }
    }

    fn start_members(&self, ids: &[Uuid], start: bool) -> Result<Vec<Task>, String> {
        if start {
            for id in ids {
                self.resume(*id)?;
            }
        }
        ids.iter().map(|id| self.get(*id).ok_or_else(|| GONE.into())).collect()
    }

    /// A reviewed or skipped title leaves the group's unmatched list; skipping also expects one track fewer.
    pub fn resolve_unmatched(&self, collection: Uuid, title: &str, skipped: bool) -> Result<(), String> {
        let wanted = title.to_uppercase();
        self.change_group(collection, |group, members| {
            if let Some(index) = group.unmatched.iter().position(|t| t.to_uppercase() == wanted) {
                group.unmatched.remove(index);
            }
            group.track_count = members.max(group.track_count - i32::from(skipped));
        })
    }

    /// One track fewer is expected, but never fewer than are in the list.
    pub fn shrink_collection(&self, collection: Uuid) -> Result<(), String> {
        self.change_group(collection, |group, members| group.track_count = members.max(group.track_count - 1))
    }

    /// Restarts a failed collection track from a video the person chose.
    pub fn replace_failed_spotify_source(&self, id: Uuid, video: &Url) -> Result<(), String> {
        let video = format!("https://www.youtube.com/watch?v={}", crate::media::youtube_video_id(video)?);
        self.restart_from(id, None, Some(video))
    }

    fn change_group(&self, collection: Uuid, edit: impl Fn(&mut SpotifyCollection, i32)) -> Result<(), String> {
        {
            let mut inner = self.shared.lock();
            if inner.closing {
                return Err(CLOSING.into());
            }
            let members: Vec<Uuid> = inner.tasks.values().filter(|t| t.spotify_collection.as_ref().is_some_and(|g| g.id == collection)).map(|t| t.id).collect();
            for id in &members {
                inner.change(*id, |t| {
                    if let Some(group) = t.spotify_collection.as_mut() {
                        edit(group, members.len() as i32);
                    }
                })?;
            }
        }
        self.shared.notify();
        Ok(())
    }
}

/// `Artist - Title`, after the track's place when it comes from a playlist.
fn track_name(track: &SpotifyTrack, group: Option<&SpotifyCollection>) -> String {
    let number = group.and_then(|g| playlist_order::number(g, track.spotify_url.as_deref()));
    format!("{}{} - {}", number.unwrap_or_default(), track.artist, track.title)
}
