//! Playlists and Spotify collections: the group rules of `DownloadCoordinator.cs`.

use super::{BrowserDownload, Coordinator, CLOSING, GONE};
use crate::media::{Playlist, PlaylistVideo, PLAYLIST_1080};
use crate::model::Task;
use crate::music::{SpotifyCollection, YoutubePlaylistDownload};
use crate::names::leaf_filename;
use reqwest::Url;
use std::path::{Path, PathBuf};
use uuid::Uuid;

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
