//! The `.m3u8` kept beside a downloaded Spotify playlist, so players follow the playlist's order.

use super::Shared;
use crate::music::SpotifyCollection;
use crate::model::{State, Task};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use uuid::Uuid;

/// The first lines of a playlist Syphon wrote; any other file of that name is left alone.
const HEADER: &str = "#EXTM3U\n#SYPHON\n";
const PLACE: &str = "#SYPHON:";

/// A link's last part, which names the track however the link was written.
fn track_id(link: &str) -> &str {
    let path = link.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/');
    path.rsplit('/').next().unwrap_or_default()
}

/// Each track's place in a playlist, counted from 1. An album has its own track numbers.
pub(super) fn positions<'a>(links: impl Iterator<Item = &'a str>) -> BTreeMap<String, i32> {
    let mut places = BTreeMap::new();
    for (link, place) in links.zip(1..) {
        places.entry(track_id(link).to_string()).or_insert(place);
    }
    places
}

fn place(group: &SpotifyCollection, link: Option<&str>) -> Option<i32> {
    group.positions.as_ref()?.get(track_id(link?)).copied()
}

/// `07 - ` for the seventh track, wide enough for the whole playlist.
pub(super) fn number(group: &SpotifyCollection, link: Option<&str>) -> Option<String> {
    let at = place(group, link)?;
    let width = group.positions.as_ref()?.values().max()?.to_string().len().max(2);
    Some(format!("{at:0width$} - "))
}

/// Rewrites the playlist of the group that `id`, just completed, belongs to.
pub(super) fn update(shared: &Shared, id: Uuid) {
    static WRITING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let (task, members): (Task, Vec<Task>) = {
        let inner = shared.lock();
        let Some(task) = inner.tasks.get(&id).cloned() else { return };
        let Some(group) = task.spotify_collection.as_ref().filter(|g| g.positions.is_some()).map(|g| g.id) else { return };
        let done = |t: &&Task| t.state == State::Completed && t.spotify_collection.as_ref().is_some_and(|g| g.id == group);
        (task.clone(), inner.tasks.values().filter(done).cloned().collect())
    };
    if let Some(folder) = task.destination.parent() {
        // A playlist that cannot be written never fails the download.
        let _ = write(folder, &members);
    }
}

fn write(folder: &Path, members: &[Task]) -> std::io::Result<()> {
    let Some(name) = folder.file_name() else { return Ok(()) };
    let mut name = name.to_os_string();
    name.push(".m3u8");
    let path = folder.join(name);
    let old = match std::fs::read_to_string(&path) {
        Ok(text) if text.starts_with(HEADER) => text,
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };

    // What was listed before stays while its file does, even once it has left the download list.
    let mut entries: BTreeMap<String, (i32, String)> = BTreeMap::new();
    let (mut at, mut about) = (i32::MAX, String::new());
    for line in old.lines().skip(2) {
        if let Some(value) = line.strip_prefix(PLACE) {
            at = value.parse().unwrap_or(i32::MAX);
        } else if line.starts_with("#EXTINF:") {
            about = line.into();
        } else if !line.is_empty() {
            let file = line.strip_prefix("./").unwrap_or(line);
            if folder.join(file).is_file() {
                entries.insert(file.into(), (at, about.clone()));
            }
            (at, about) = (i32::MAX, String::new());
        }
    }
    for member in members {
        let (Some(file), Some(group)) = (member.destination.file_name().and_then(|f| f.to_str()), &member.spotify_collection) else { continue };
        if member.destination.parent() != Some(folder) || !member.destination.is_file() {
            continue;
        }
        let track = member.spotify_track.as_ref();
        let at = place(group, track.and_then(|t| t.spotify_url.as_deref())).unwrap_or(i32::MAX);
        let about = track.map_or_else(String::new, |t| {
            let text = format!("{} - {}", t.artist, t.title).replace(['\r', '\n'], " ");
            format!("#EXTINF:{},{text}", (t.duration_ms + 500) / 1000)
        });
        entries.insert(file.into(), (at, about));
    }

    let mut sorted: Vec<_> = entries.into_iter().collect();
    sorted.sort_by(|a, b| (a.1 .0, &a.0).cmp(&(b.1 .0, &b.0)));
    let mut text = HEADER.to_string();
    for (file, (at, about)) in sorted {
        text.push_str(&format!("{PLACE}{at}\n"));
        if !about.is_empty() {
            text.push_str(&about);
            text.push('\n');
        }
        // A name starting with # would read as a comment.
        let prefix = if file.starts_with('#') { "./" } else { "" };
        text.push_str(&format!("{prefix}{file}\n"));
    }
    let fresh = path.with_extension("m3u8.syphon-new");
    std::fs::write(&fresh, text)?;
    std::fs::rename(&fresh, &path)
}
