//! Playlists and Spotify collections: the group rules of `DownloadCoordinator.cs`.

use super::{Coordinator, CLOSING};
use crate::music::SpotifyCollection;
use reqwest::Url;
use uuid::Uuid;

impl Coordinator {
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
