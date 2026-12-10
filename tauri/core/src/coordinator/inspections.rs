//! What a media menu just looked up, so the download need not ask again:
//! `RememberMediaInspection` and `PreparedMedia` in `MediaTransfer.cs`. Held in memory only.

use crate::media::{canonical_url, MediaInfo};
use reqwest::Url;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use uuid::Uuid;

const KEPT: usize = 32;
const FRESH: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(crate) struct Inspections(HashMap<Uuid, (Url, Instant, MediaInfo)>);

impl Inspections {
    pub(crate) fn remember(&mut self, id: Uuid, url: &Url, info: MediaInfo, now: Instant) {
        let Ok(url) = canonical_url(url) else { return };
        if !self.0.contains_key(&id) && self.0.len() >= KEPT {
            if let Some(oldest) = self.0.iter().min_by_key(|(_, entry)| entry.1).map(|(id, _)| *id) {
                self.0.remove(&oldest);
            }
        }
        self.0.insert(id, (url, now, info));
    }

    /// The answer for `id`, while it is fresh and still about the same link.
    #[cfg_attr(not(test), allow(dead_code))] // The media transfer reads it.
    pub(crate) fn get(&self, id: Uuid, url: &Url, now: Instant) -> Option<MediaInfo> {
        let (kept, at, info) = self.0.get(&id)?;
        let same = canonical_url(url).is_ok_and(|url| url == *kept);
        (same && now.saturating_duration_since(*at) < FRESH).then(|| info.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn an_answer_is_good_for_two_minutes_and_for_the_same_link() {
        let (mut kept, id, start) = (Inspections::default(), Uuid::new_v4(), Instant::now());
        kept.remember(id, &url("https://youtu.be/dQw4w9WgXcQ"), MediaInfo::default(), start);
        let same = url("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert!(kept.get(id, &same, start + Duration::from_secs(119)).is_some());
        assert!(kept.get(id, &same, start + Duration::from_secs(120)).is_none());
        assert!(kept.get(id, &url("https://youtu.be/aaaaaaaaaaa"), start).is_none());
        assert!(kept.get(Uuid::new_v4(), &same, start).is_none());
    }

    #[test]
    fn the_thirty_third_answer_drops_the_oldest() {
        let (mut kept, link, start) = (Inspections::default(), url("https://example.com/a"), Instant::now());
        let ids: Vec<Uuid> = (0..33).map(|_| Uuid::new_v4()).collect();
        for (i, id) in ids.iter().enumerate() {
            kept.remember(*id, &link, MediaInfo::default(), start + Duration::from_millis(i as u64));
        }
        let held: Vec<bool> = ids.iter().map(|id| kept.get(*id, &link, start + Duration::from_secs(1)).is_some()).collect();
        assert_eq!(held.iter().filter(|h| **h).count(), 32);
        assert!(!held[0] && held[1]);
    }
}
