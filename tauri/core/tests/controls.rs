use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;
use syphon_coordinator::*;
use syphon_engine::testserver::{start, Behavior, Server};
use uuid::Uuid;

const MB: u64 = 1024 * 1024;
const BUSY: &str = "A selected record changed or is busy. Reopen Clear downloads and try again.";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

async fn open(dir: &Path, options: TransferOptions) -> Coordinator {
    Coordinator::open(&dir.join("store"), options).await.unwrap()
}

async fn serve(total: u64, delay_ms: u64) -> Server {
    let mut behavior = Behavior::new(total);
    behavior.chunk_delay = (delay_ms > 0).then(|| Duration::from_millis(delay_ms));
    start(behavior, 0).await
}

fn queued(c: &Coordinator, dir: &Path, name: &str) -> Uuid {
    c.add("http://127.0.0.1:9/a.bin", &dir.join(name), true).unwrap().id
}

fn order(c: &Coordinator) -> Vec<Uuid> {
    c.tasks().iter().map(|t| t.id).collect()
}

async fn until(c: &Coordinator, id: Uuid, what: &str, ready: impl Fn(&Task) -> bool) -> Task {
    for _ in 0..1500 {
        let task = c.get(id).unwrap();
        if ready(&task) {
            return task;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}: {:?}", c.get(id).unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn moving_swaps_positions_within_one_priority_and_is_saved() {
    let d = temp("move");
    let c = open(&d, TransferOptions::default()).await;
    let ids: Vec<Uuid> = ["a", "b", "c", "d"].iter().map(|n| queued(&c, &d, n)).collect();
    c.set_priority(ids[3], 1).unwrap();
    c.move_in_queue(ids[1], -1).unwrap();
    assert_eq!(order(&c), [ids[3], ids[1], ids[0], ids[2]]);
    // The ends do not wrap, and another priority is never crossed.
    c.move_in_queue(ids[1], -1).unwrap();
    c.move_in_queue(ids[3], 1).unwrap();
    assert_eq!(order(&c), [ids[3], ids[1], ids[0], ids[2]]);
    assert!(c.move_in_queue(ids[1], 2).is_err());
    assert!(c.set_priority(ids[1], 2).is_err());
    c.close().await;
    assert_eq!(order(&open(&d, TransferOptions::default()).await), [ids[3], ids[1], ids[0], ids[2]]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_all_stops_everything_and_resume_all_starts_it_again() {
    let d = temp("all");
    let c = open(&d, TransferOptions { maximum_concurrent_downloads: 1, ..Default::default() }).await;
    let server = serve(4 * MB, 20).await;
    let ids: Vec<Uuid> = ["a", "b"].iter().map(|n| c.add(&server.url(), &d.join(n), true).unwrap().id).collect();
    c.resume_all().unwrap();
    until(&c, ids[0], "progress", |t| t.committed >= MB).await;
    assert_eq!(c.get(ids[1]).unwrap().state, State::Queued);
    c.pause_all().await.unwrap();
    for id in &ids {
        assert_eq!(c.get(*id).unwrap().state, State::Paused);
    }
    // The queued one must not have slipped into the freed slot while pausing.
    assert!(c.get(ids[1]).unwrap().started_at.is_none());
    c.resume_all().unwrap();
    for id in &ids {
        c.wait_idle(*id).await;
        assert_eq!(c.get(*id).unwrap().state, State::Completed);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clear_history_removes_only_finished_idle_records_or_nothing() {
    let d = temp("clear");
    let c = open(&d, TransferOptions::default()).await;
    let server = serve(MB, 0).await;
    let done = c.add(&server.url(), &d.join("done"), false).unwrap().id;
    c.resume(done).unwrap();
    c.wait_idle(done).await;
    let cancelled = queued(&c, &d, "cancelled");
    c.pause(cancelled, true).await;
    let paused = queued(&c, &d, "paused");
    assert_eq!(c.clear_history(&[done, paused]).unwrap_err(), BUSY);
    assert_eq!(c.clear_history(&[done, Uuid::new_v4()]).unwrap_err(), BUSY);
    assert_eq!(c.tasks().len(), 3, "a refused selection removes nothing");
    let slow = serve(8 * MB, 20).await;
    let active = c.add(&slow.url(), &d.join("active"), false).unwrap().id;
    c.resume(active).unwrap();
    assert_eq!(c.clear_history(&[active]).unwrap_err(), BUSY);
    assert_eq!(c.clear_history(&[done, cancelled, done]).unwrap(), 2);
    assert!(d.join("done").exists(), "downloaded files are not history");
    c.close().await;
    assert_eq!(open(&d, TransferOptions::default()).await.tasks().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_expected_checksum_is_normalised_and_enforced() {
    let d = temp("sha");
    let c = open(&d, TransferOptions::default()).await;
    let server = serve(MB, 0).await;
    let id = c.add(&server.url(), &d.join("a.bin"), false).unwrap().id;
    for bad in ["abc", &"g".repeat(64)] {
        assert_eq!(c.set_expected_sha256(id, Some(bad)).unwrap_err(), "Enter a 64-character SHA-256 hex checksum.");
    }
    c.set_expected_sha256(id, Some(&format!("  {}  ", "AB".repeat(32)))).unwrap();
    assert_eq!(c.get(id).unwrap().expected_sha256, Some("ab".repeat(32)));
    c.set_expected_sha256(id, Some("  ")).unwrap();
    assert_eq!(c.get(id).unwrap().expected_sha256, None);
    c.set_expected_sha256(id, Some(&"ab".repeat(32))).unwrap();
    c.resume(id).unwrap();
    c.wait_idle(id).await;
    assert_eq!(c.get(id).unwrap().message, "The downloaded file failed SHA-256 checksum verification.");
    assert!(!d.join("a.bin").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn media_downloads_refuse_a_speed_cap() {
    let d = temp("media-cap");
    let c = open(&d, TransferOptions::default()).await;
    let id = queued(&c, &d, "v.mp4");
    c.close().await;
    {
        let store = Store::open(&d.join("store")).unwrap();
        let mut task = store.load().unwrap().remove(0);
        task.media_format = Some("mp4".into());
        store.save(&task).unwrap();
    }
    let c = open(&d, TransferOptions::default()).await;
    assert_eq!(c.set_speed_limit(id, 4096).unwrap_err(), "Speed caps currently apply to ordinary file downloads. Media tools manage their own bandwidth.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transport_settings_wait_until_active_downloads_finish() {
    let d = temp("configure");
    let one = TransferOptions { maximum_concurrent_downloads: 1, ..Default::default() };
    let c = open(&d, one.clone()).await;
    let server = serve(4 * MB, 20).await;
    let ids: Vec<Uuid> = ["a", "b"].iter().map(|n| c.add(&server.url(), &d.join(n), false).unwrap().id).collect();
    c.resume(ids[0]).unwrap();
    // Concurrency alone applies at once.
    c.configure(TransferOptions { maximum_concurrent_downloads: 2, ..one.clone() }).unwrap();
    assert!(!c.settings_pending());
    c.configure(one.clone()).unwrap();
    let changed = TransferOptions { maximum_concurrent_downloads: 2, maximum_connections_per_file: 1, ..one };
    c.configure(changed.clone()).unwrap();
    assert!(c.settings_pending());
    assert_eq!(c.options(), changed);
    c.resume(ids[1]).unwrap();
    assert_eq!(c.get(ids[1]).unwrap().state, State::Queued, "nothing new starts on the old settings");
    c.wait_idle(ids[0]).await;
    c.wait_idle(ids[1]).await;
    assert!(!c.settings_pending());
    assert_eq!(c.get(ids[1]).unwrap().state, State::Completed);
    assert!(c.get(ids[1]).unwrap().segments.is_empty());
    assert!(c.configure(TransferOptions { maximum_concurrent_downloads: 0, ..changed }).is_err());
}

fn night(minute: &Arc<AtomicU16>) -> (TransferOptions, Arc<dyn Fn() -> u16 + Send + Sync>) {
    let minute = minute.clone();
    let options = TransferOptions { schedule: Some(QueueSchedule { enabled: true, start_minute: 60, stop_minute: 120 }), ..Default::default() };
    (options, Arc::new(move || minute.load(Ordering::SeqCst)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_closed_window_holds_and_pauses_and_an_open_one_resumes() {
    let d = temp("schedule");
    let minute = Arc::new(AtomicU16::new(0));
    let (options, clock) = night(&minute);
    let c = Coordinator::open_with_clock(&d.join("store"), options, clock).await.unwrap();
    assert_eq!(c.schedule_status(), "Waiting for scheduled start");
    let server = serve(8 * MB, 20).await;
    let id = c.add(&server.url(), &d.join("a.bin"), false).unwrap().id;
    c.resume(id).unwrap();
    let held = c.get(id).unwrap();
    assert_eq!((held.state, held.message.as_str()), (State::Queued, "Waiting for the scheduled start. Keep Syphon open."));

    // The one-second loop notices the window opening by itself.
    minute.store(60, Ordering::SeqCst);
    until(&c, id, "progress", |t| t.committed >= MB).await;
    assert_eq!(c.schedule_status(), "Scheduled window open");

    minute.store(120, Ordering::SeqCst);
    c.refresh_schedule().await;
    // The one-second loop may have noticed first and still be pausing, so wait for the result.
    until(&c, id, "the pause", |t| t.state == State::Paused).await;

    minute.store(90, Ordering::SeqCst);
    c.refresh_schedule().await;
    until(&c, id, "the resume", |t| t.state != State::Paused).await;
    c.wait_idle(id).await;
    assert_eq!(c.get(id).unwrap().state, State::Completed);

    c.configure(TransferOptions::default()).unwrap();
    assert_eq!(c.schedule_status(), "Schedule off");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn opening_inside_the_window_resumes_paused_downloads() {
    let d = temp("reopen-window");
    let server = serve(MB, 0).await;
    let c = open(&d, TransferOptions::default()).await;
    let id = c.add(&server.url(), &d.join("a.bin"), true).unwrap().id;
    c.close().await;
    let (options, clock) = night(&Arc::new(AtomicU16::new(90)));
    let c = Coordinator::open_with_clock(&d.join("store"), options, clock).await.unwrap();
    c.wait_idle(id).await;
    assert_eq!(c.get(id).unwrap().state, State::Completed);
}
