//! A Spotify playlist's order, kept as a number at the start of each filename.

use crate::music::SpotifyCollection;
use std::collections::BTreeMap;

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
