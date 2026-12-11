//! Which downloads still want their "Download complete" window, as the C# app decides it.

use serde::Serialize;
use std::collections::{HashSet, VecDeque};
use syphon_coordinator::{State, Task};
use uuid::Uuid;

/// The C# app's `FormatBytes`: up to two decimals, none that are zero.
fn size(bytes: u64) -> String {
    let trimmed = |value: f64, places: usize| format!("{value:.places$}").trim_end_matches('0').trim_end_matches('.').to_string();
    let b = bytes as f64;
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{} KB", trimmed(b / 1024.0, 1)),
        1_048_576..=1_073_741_823 => format!("{} MB", trimmed(b / 1_048_576.0, 2)),
        _ => format!("{} GB", trimmed(b / 1_073_741_824.0, 2)),
    }
}

/// What the window shows.
#[derive(Serialize)]
pub struct Info {
    pub id: Uuid,
    pub name: String,
    pub subtitle: String,
    pub path: String,
}

#[derive(Default)]
pub struct Queue {
    /// Completed downloads already dealt with; `None` until the first look.
    seen: Option<HashSet<Uuid>>,
    waiting: VecDeque<Uuid>,
}

impl Queue {
    /// Notes what has finished since the last look. True while a window is wanted.
    pub fn update(&mut self, tasks: &[Task], wanted: bool) -> bool {
        let first = self.seen.is_none();
        let seen = self.seen.get_or_insert_with(HashSet::new);
        // A replacement counts only once the new file is where the old one was.
        let done: HashSet<Uuid> = tasks.iter().filter(|t| t.state == State::Completed && t.replacement_target.is_none()).map(|t| t.id).collect();
        // One that is run again is announced again.
        seen.retain(|id| done.contains(id));
        self.waiting.retain(|id| done.contains(id));
        for task in tasks.iter().filter(|t| done.contains(&t.id)) {
            // A playlist or album speaks through its one row, not each of its files.
            let alone = task.youtube_playlist.is_none() && task.spotify_collection.is_none();
            if seen.insert(task.id) && !first && wanted && alone {
                self.waiting.push_back(task.id);
            }
        }
        !self.waiting.is_empty()
    }

    /// The one to show now.
    pub fn current(&mut self, tasks: &[Task]) -> Option<Info> {
        let task = self.waiting.iter().find_map(|id| tasks.iter().find(|t| t.id == *id))?;
        let size = size(task.total.unwrap_or(task.received));
        let verified = if task.sha256.is_some() { " · SHA-256 verified" } else { "" };
        Some(Info {
            id: task.id,
            name: task.destination.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            subtitle: format!("{size}{verified} · Download complete"),
            path: task.destination.to_string_lossy().into_owned(),
        })
    }

    pub fn dismiss(&mut self, id: Uuid) {
        self.waiting.retain(|waiting| *waiting != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn task(name: &str, state: u8, more: Value) -> Task {
        let mut value = json!({ "Id": Uuid::new_v4(), "Url": "http://127.0.0.1:9/f", "Destination": name, "PartPath": "p", "State": state, "Received": 2048, "Total": 2048 });
        value.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    }

    fn done(task: &Task) -> Task {
        Task { state: State::Completed, ..task.clone() }
    }

    #[test]
    fn only_what_finishes_while_the_app_runs_is_announced_once_in_turn() {
        let old = done(&task("old.zip", 2, json!({})));
        let (a, b) = (task("a.zip", 2, json!({})), task("b.zip", 2, json!({})));
        let mut queue = Queue::default();
        assert!(!queue.update(&[old.clone(), a.clone(), b.clone()], true));

        let tasks = [old, done(&a), done(&b)];
        assert!(queue.update(&tasks, true));
        let shown = queue.current(&tasks).unwrap();
        assert_eq!((shown.id, shown.name.as_str(), shown.path.as_str(), shown.subtitle.as_str()), (a.id, "a.zip", "a.zip", "2 KB · Download complete"));
        queue.dismiss(a.id);
        assert_eq!(queue.current(&tasks).unwrap().id, b.id);
        queue.dismiss(b.id);
        // Still in the list and still completed: not shown again.
        assert!(!queue.update(&tasks, true));
    }

    #[test]
    fn sizes_read_as_they_did_in_the_old_app() {
        for (bytes, text) in [(900, "900 B"), (1536, "1.5 KB"), (10 * 1024 * 1024 + 262_144, "10.25 MB"), (7_312_218_193, "6.81 GB"), (2 * 1024 * 1024, "2 MB")] {
            assert_eq!(size(bytes), text);
        }
    }

    #[test]
    fn a_verified_file_says_so() {
        let a = task("a.iso", 2, json!({ "Sha256": "ab" }));
        let mut queue = Queue::default();
        queue.update(&[a.clone()], true);
        let tasks = [done(&a)];
        queue.update(&tasks, true);
        assert_eq!(queue.current(&tasks).unwrap().subtitle, "2 KB · SHA-256 verified · Download complete");
    }

    #[test]
    fn group_members_switched_off_and_removed_downloads_raise_nothing() {
        let track = task("t.mp3", 2, json!({ "YoutubePlaylist": { "Id": Uuid::new_v4(), "Title": "L", "VideoCount": 2 } }));
        let off = task("off.zip", 2, json!({}));
        let gone = task("gone.zip", 2, json!({}));
        let mut queue = Queue::default();
        queue.update(&[track.clone(), off.clone(), gone.clone()], true);
        assert!(!queue.update(&[done(&track), done(&off), gone.clone()], false));
        // Turning the switch back on does not bring up what finished while it was off.
        assert!(!queue.update(&[done(&track), done(&off), gone.clone()], true));
        assert!(queue.update(&[done(&gone)], true));
        assert!(queue.current(&[]).is_none());
        assert!(!queue.update(&[], true));
    }

    #[test]
    fn a_replacement_is_announced_once_it_is_in_place_and_a_rerun_again() {
        let a = task("a (1).zip", 2, json!({}));
        let mut queue = Queue::default();
        queue.update(&[a.clone()], true);
        let swapping = Task { replacement_target: Some("a.zip".into()), ..done(&a) };
        assert!(!queue.update(&[swapping], true));
        assert!(queue.update(&[done(&a)], true));
        queue.dismiss(a.id);
        queue.update(&[a.clone()], true);
        assert!(queue.update(&[done(&a)], true));
    }
}
