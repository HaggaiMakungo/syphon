use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use syphon_coordinator::*;
use syphon_engine::testserver::{expected_sha256, start, Behavior, Server};
use uuid::Uuid;

const MB: u64 = 1024 * 1024;
const NEEDS_CURRENT: &str = "This download needs the current Syphon app for now.";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn options() -> TransferOptions {
    TransferOptions { retry_base_delay: Duration::from_millis(20), retry_maximum_delay: Duration::from_millis(100), ..Default::default() }
}

async fn open(dir: &Path) -> Coordinator {
    Coordinator::open(&dir.join("store"), options()).await.unwrap()
}

async fn serve(total: u64, delay_ms: u64) -> Server {
    let mut behavior = Behavior::new(total);
    behavior.chunk_delay = (delay_ms > 0).then(|| Duration::from_millis(delay_ms));
    start(behavior, 0).await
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

fn add(c: &Coordinator, server: &Server, destination: &Path) -> Uuid {
    c.add(&server.url(), destination, false).unwrap().id
}

async fn finish(c: &Coordinator, id: Uuid) -> Task {
    c.wait_idle(id).await;
    c.get(id).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn download_completes_with_matching_hash() {
    for (name, total, segments) in [("small", 3 * MB, 0usize), ("large", 20 * MB, 4)] {
        let d = temp(name);
        let c = open(&d).await;
        let server = serve(total, 0).await;
        let id = add(&c, &server, &d.join("a.bin"));
        assert_eq!(c.get(id).unwrap().state, State::Queued);
        c.resume(id).unwrap();
        let t = finish(&c, id).await;
        assert_eq!((t.state, t.message.as_str()), (State::Completed, "Download complete."), "{name}: {t:?}");
        assert_eq!(t.sha256.as_deref(), Some(expected_sha256(total).as_str()));
        assert_eq!((t.received, t.committed, t.segments.len(), t.publication_pending), (total, total, segments, false));
        assert_eq!(fs::metadata(&t.destination).unwrap().len(), total);
        assert!(t.started_at.is_some() && t.finished_at.is_some() && t.active_seconds > 0.0);
        assert!(t.created_at.as_deref().unwrap().ends_with("+00:00"));
        assert_eq!(fs::read_dir(&d).unwrap().count(), 2, "only the file and the store folder are left");
        c.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn third_download_waits_for_a_slot() {
    let d = temp("slots");
    let c = open(&d).await;
    let server = serve(6 * MB, 20).await;
    let ids: Vec<Uuid> = (0..3).map(|i| add(&c, &server, &d.join(format!("{i}.bin")))).collect();
    for id in &ids {
        c.resume(*id).unwrap();
    }
    for id in &ids[..2] {
        until(&c, *id, "downloading", |t| t.state == State::Downloading).await;
    }
    let third = c.get(ids[2]).unwrap();
    assert_eq!((third.state, third.message.as_str()), (State::Queued, "Waiting for a download slot…"));
    for id in ids {
        assert_eq!(finish(&c, id).await.state, State::Completed);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn higher_priority_starts_first() {
    let d = temp("priority");
    let c = Coordinator::open(&d.join("store"), TransferOptions { maximum_concurrent_downloads: 1, ..options() }).await.unwrap();
    let server = serve(2 * MB, 10).await;
    let ids: Vec<Uuid> = (0..3).map(|i| add(&c, &server, &d.join(format!("{i}.bin")))).collect();
    c.set_priority(ids[2], 1).unwrap();
    for id in &ids {
        c.resume(*id).unwrap();
    }
    // The first was admitted when it was resumed; the priority item overtakes the second.
    assert_eq!(c.tasks()[0].id, ids[2]);
    for id in &ids {
        c.wait_idle(*id).await;
    }
    let started = |id| c.get(id).unwrap().started_at.unwrap();
    assert!(started(ids[2]) < started(ids[1]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_keeps_progress_and_resume_finishes() {
    let d = temp("pause");
    let c = open(&d).await;
    let server = serve(8 * MB, 20).await;
    let id = add(&c, &server, &d.join("a.bin"));
    c.resume(id).unwrap();
    until(&c, id, "2 MiB", |t| t.committed >= 2 * MB).await;
    c.pause(id, false).await;
    let paused = c.get(id).unwrap();
    assert_eq!((paused.state, paused.message.as_str(), paused.restart_required), (State::Paused, "Paused. Progress saved.", false));
    assert!(paused.committed >= 2 * MB && paused.committed < 8 * MB);
    assert_eq!(fs::metadata(&paused.part_path).unwrap().len(), paused.committed);
    c.resume(id).unwrap();
    let done = finish(&c, id).await;
    assert_eq!((done.state, done.sha256), (State::Completed, Some(expected_sha256(8 * MB))), "{}", done.message);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_retains_partial_data() {
    let d = temp("cancel");
    let c = open(&d).await;
    let server = serve(8 * MB, 20).await;
    let id = add(&c, &server, &d.join("a.bin"));
    c.resume(id).unwrap();
    until(&c, id, "1 MiB", |t| t.committed >= MB).await;
    c.pause(id, true).await;
    let t = c.get(id).unwrap();
    assert_eq!((t.state, t.message.as_str()), (State::Cancelled, "Cancelled. Partial data retained."));
    assert!(t.part_path.exists() && t.finished_at.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_discards_only_this_tasks_data() {
    let d = temp("restart");
    let c = open(&d).await;
    let server = serve(8 * MB, 20).await;
    let (a, b) = (add(&c, &server, &d.join("a.bin")), add(&c, &server, &d.join("b.bin")));
    for id in [a, b] {
        c.resume(id).unwrap();
        until(&c, id, "1 MiB", |t| t.committed >= MB).await;
    }
    assert_eq!(c.restart(a, None).unwrap_err(), "Pause the download before restarting it.");
    c.pause(a, false).await;
    c.pause(b, false).await;
    let other = c.get(b).unwrap();
    c.restart(a, Some(true)).unwrap();
    assert!(c.get(a).unwrap().single_connection);
    let t = finish(&c, a).await;
    assert_eq!((t.state, t.sha256), (State::Completed, Some(expected_sha256(8 * MB))), "{}", t.message);
    assert_eq!(fs::metadata(&other.part_path).unwrap().len(), other.committed);
    assert_eq!(c.restart(a, None).unwrap_err(), "This download is already complete.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remove_never_deletes_the_destination() {
    let d = temp("remove");
    let c = open(&d).await;
    let server = serve(2 * MB, 0).await;
    let done = add(&c, &server, &d.join("done.bin"));
    c.resume(done).unwrap();
    c.wait_idle(done).await;
    let slow = serve(8 * MB, 20).await;
    let active = add(&c, &slow, &d.join("active.bin"));
    c.resume(active).unwrap();
    let running = until(&c, active, "1 MiB", |t| t.committed >= MB).await;
    c.remove(done, true).await.unwrap();
    c.remove(active, true).await.unwrap();
    assert!(d.join("done.bin").exists() && !running.part_path.exists());
    assert!(c.tasks().is_empty() && c.get(active).is_none());
    c.close().await;
    assert!(open(&d).await.tasks().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn duplicate_destination_and_bad_links_are_refused() {
    let d = temp("duplicate");
    let c = open(&d).await;
    c.add("https://example.com/a", &d.join("a.bin"), false).unwrap();
    let again = c.add("https://example.com/b", &d.join("A.BIN"), false).unwrap_err();
    assert_eq!(again, "A task already uses this destination. Select it to resume or choose a different filename.");
    assert!(c.add("ftp://example.com/a", &d.join("c.bin"), false).is_err());
    assert_eq!(c.add("https://www.youtube.com/watch?v=dQw4w9WgXcQ", &d.join("v.mp4"), false).unwrap_err(), NEEDS_CURRENT);
    let paused = c.add("https://example.com/a", &d.join("p.bin"), true).unwrap();
    assert_eq!((paused.state, paused.message.as_str()), (State::Paused, "Added to queue. Select Resume to start."));
    assert!(paused.part_path.file_name().unwrap().to_str().unwrap().ends_with(&format!(".{}.syphon-part", paused.id.simple())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_existing_destination_fails_the_task() {
    let d = temp("exists");
    let c = open(&d).await;
    let server = serve(MB, 0).await;
    let id = add(&c, &server, &d.join("a.bin"));
    fs::write(d.join("a.bin"), b"mine").unwrap();
    c.resume(id).unwrap();
    let t = finish(&c, id).await;
    assert_eq!((t.state, t.message.as_str()), (State::Failed, "The destination already exists. Choose a different filename."));
    assert_eq!(fs::read(d.join("a.bin")).unwrap(), b"mine");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_checksum_mismatch_is_never_published() {
    let d = temp("checksum");
    let c = open(&d).await;
    let mut behavior = Behavior::new(MB);
    behavior.repr_digest = Some("sha-256=:q6urq6urq6urq6urq6urq6urq6urq6urq6urq6urq6s=:".into());
    let server = start(behavior, 0).await;
    let id = add(&c, &server, &d.join("a.bin"));
    c.resume(id).unwrap();
    let t = finish(&c, id).await;
    assert_eq!((t.state, t.restart_required, t.message.as_str()), (State::Failed, true, "The downloaded file failed SHA-256 checksum verification."));
    assert!(!d.join("a.bin").exists());
    assert_eq!(c.resume(id).unwrap_err(), t.message);
}

/// A record written straight to the store, as the C# app would have left it.
fn saved(dir: &Path, name: &str, state: State, change: impl FnOnce(&mut Task)) -> Uuid {
    let mut task: Task = serde_json::from_value(json!({
        "Id": Uuid::new_v4(), "Url": format!("https://example.com/{name}"),
        "Destination": dir.join(name), "PartPath": dir.join(format!(".{name}.part"))
    }))
    .unwrap();
    task.state = state;
    change(&mut task);
    Store::open(&dir.join("store")).unwrap().save(&task).unwrap();
    task.id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reopen_turns_queued_into_paused() {
    let d = temp("reopen");
    let ids: Vec<Uuid> = [State::Queued, State::RetryWaiting, State::Downloading].iter().enumerate().map(|(i, s)| saved(&d, &format!("{i}.bin"), *s, |_| {})).collect();
    let c = open(&d).await;
    for id in &ids {
        assert_eq!(c.get(*id).unwrap().state, State::Paused);
    }
    assert_eq!(c.get(ids[0]).unwrap().message, "Paused after reopening. Resume when ready.");
    let order: Vec<u64> = c.tasks().iter().map(|t| t.queue_order).collect();
    assert_eq!(order, [1, 2, 3]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn media_and_signed_in_tasks_are_preserved_and_refused() {
    let d = temp("preserved");
    let media = saved(&d, "v.mp4", State::Downloading, |t| {
        t.media_format = Some("mp4".into());
        t.extra.insert("YoutubeFormat".into(), json!("137"));
    });
    let signed = saved(&d, "s.bin", State::Paused, |t| t.requires_browser_context = true);
    fs::write(d.join(".v.mp4.part"), b"partial").unwrap();
    let c = open(&d).await;
    for id in [media, signed] {
        assert_eq!(c.resume(id).unwrap_err(), NEEDS_CURRENT);
        assert_eq!(c.restart(id, None).unwrap_err(), NEEDS_CURRENT);
    }
    let t = c.get(media).unwrap();
    assert_eq!((t.state, t.media_format.as_deref(), &t.extra["YoutubeFormat"]), (State::Paused, Some("mp4"), &json!("137")));
    assert_eq!(fs::read(d.join(".v.mp4.part")).unwrap(), b"partial");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unreachable_destination_fails_the_task_not_open() {
    let d = temp("unplugged");
    // A path below a file can never exist, like a folder on a drive that has gone.
    fs::write(d.join("gone"), b"").unwrap();
    let id = saved(&d, "a.bin", State::Paused, |t| {
        t.destination = d.join("gone").join("a.bin");
        t.part_path = d.join("gone").join(".a.bin.part");
        t.committed = 100;
        t.total = Some(200);
    });
    let c = open(&d).await;
    let t = c.get(id).unwrap();
    assert_eq!((t.state, t.message.as_str()), (State::Failed, "The partial file is missing. Restart required."));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn close_pauses_active_work_and_releases_the_store() {
    let d = temp("close");
    let c = open(&d).await;
    let server = serve(8 * MB, 20).await;
    let id = add(&c, &server, &d.join("a.bin"));
    let changes = c.changes();
    c.resume(id).unwrap();
    until(&c, id, "1 MiB", |t| t.committed >= MB).await;
    assert!(changes.has_changed().unwrap());
    c.close().await;
    assert!(c.resume(id).is_err());
    let again = open(&d).await;
    assert_eq!(again.get(id).unwrap().state, State::Paused);
}
