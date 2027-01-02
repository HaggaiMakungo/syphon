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
        assert_eq!((t.received, t.committed, t.publication_pending), (total, total, false));
        // An idle connection may have split a range.
        assert!(t.segments.len() >= segments && (segments > 0 || t.segments.is_empty()));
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
    assert_eq!(c.add("https://www.youtube.com/playlist?list=PL1", &d.join("v.mp4"), false).unwrap_err(), NEEDS_CURRENT);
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
        t.youtube_format = Some("137".into());
        t.spotify_track = Some(serde_json::from_value(json!({ "Title": "x", "Artist": "y", "DurationMs": 1, "Artwork": "https://i.scdn.co/image/0123456789abcdef" })).unwrap());
    });
    let signed = saved(&d, "s.bin", State::Paused, |t| t.requires_browser_context = true);
    fs::write(d.join(".v.mp4.part"), b"partial").unwrap();
    let c = open(&d).await;
    let sign_in = "Open the original page and use Syphon This to refresh browser sign-in before resuming.";
    assert_eq!(c.resume(signed).unwrap_err(), sign_in);
    assert_eq!(c.restart(signed, None).unwrap_err(), sign_in);
    let t = c.get(media).unwrap();
    assert_eq!((t.state, t.media_format.as_deref(), t.youtube_format.as_deref()), (State::Paused, Some("mp4"), Some("137")));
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
    assert_eq!((t.state, t.restart_required, t.message.as_str()), (State::Failed, false, "The download folder is not available. Reconnect the drive, then Resume."));
    // Retry neither restarts nor discards anything; it reports the same until the drive is back.
    assert!(c.retry_failed(id).unwrap());
    let t = finish(&c, id).await;
    assert_eq!((t.state, t.restart_required, t.committed, t.message.as_str()), (State::Failed, false, 100, "The download folder is not available. Reconnect the drive, then Resume."));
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

async fn behaving(total: u64, change: impl FnOnce(&mut Behavior)) -> Server {
    let mut behavior = Behavior::new(total);
    change(&mut behavior);
    start(behavior, 0).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_busy_server_waits_without_holding_a_slot() {
    let d = temp("retry");
    // Far longer than the second download needs, even on a slow computer.
    let wait = Duration::from_secs(60);
    let one = TransferOptions { maximum_concurrent_downloads: 1, retry_base_delay: wait, retry_maximum_delay: wait, ..options() };
    let c = Coordinator::open(&d.join("store"), one).await.unwrap();
    // The very first request is refused, so the whole attempt fails.
    let busy = behaving(3 * MB, |b| b.busy = 1).await;
    let other = serve(MB, 0).await;
    let first = add(&c, &busy, &d.join("a.bin"));
    c.resume(first).unwrap();
    let waiting = until(&c, first, "a retry", |t| t.state == State::RetryWaiting).await;
    assert_eq!(waiting.message, "Connection interrupted or server busy. Retry 1 of 5 scheduled.");
    assert!(waiting.retry_at.is_some() && waiting.retry_count == 1);
    let second = add(&c, &other, &d.join("b.bin"));
    c.resume(second).unwrap();
    assert_eq!(finish(&c, second).await.state, State::Completed);
    assert_eq!(c.get(first).unwrap().state, State::RetryWaiting, "the second finished while the first waited");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_busy_server_is_tried_again_by_itself_and_completes() {
    let d = temp("retry-completes");
    let c = Coordinator::open(&d.join("store"), TransferOptions { segmentation_threshold: MB, ..options() }).await.unwrap();
    let busy = behaving(3 * MB, |b| b.busy = 1).await;
    let id = add(&c, &busy, &d.join("a.bin"));
    c.resume(id).unwrap();
    let done = finish(&c, id).await;
    assert_eq!((done.state, done.retry_count, done.sha256), (State::Completed, 1, Some(expected_sha256(3 * MB))), "{}", done.message);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retries_run_out_and_a_waiting_download_can_be_paused() {
    let d = temp("exhaust");
    let c = Coordinator::open(&d.join("store"), TransferOptions { maximum_retries: 2, ..options() }).await.unwrap();
    // Nothing listens here, so every attempt is a network failure.
    let id = c.add("http://127.0.0.1:9/a.bin", &d.join("a.bin"), false).unwrap().id;
    c.resume(id).unwrap();
    let t = finish(&c, id).await;
    assert_eq!((t.state, t.retry_count, t.failure_code.as_deref()), (State::Failed, 2, Some("network")), "{t:?}");
    assert_eq!(t.message, "The connection is still unavailable after retrying. Resume to try again.");
    assert!(t.diagnostic.as_deref().unwrap().starts_with("Network: "));
    c.close().await;

    let long = TransferOptions { retry_base_delay: Duration::from_secs(60), retry_maximum_delay: Duration::from_secs(60), ..options() };
    let c = Coordinator::open(&d.join("store"), long).await.unwrap();
    c.resume(id).unwrap();
    until(&c, id, "a retry", |t| t.state == State::RetryWaiting).await;
    c.pause(id, false).await;
    let paused = c.get(id).unwrap();
    assert_eq!((paused.state, paused.retry_at), (State::Paused, None));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_untrusted_secure_connection_is_not_retried() {
    let d = temp("tls");
    let c = open(&d).await;
    // Answers a TLS hello with plain text.
    let plain = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}/a.bin", plain.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in plain.incoming().flatten() {
            use std::io::{Read, Write};
            let _ = stream.read(&mut [0; 1024]);
            let _ = stream.write_all(b"HTTP/1.1 400 Bad Request

");
            // Closing with unread bytes would reset the connection instead.
            while stream.read(&mut [0; 1024]).is_ok_and(|n| n > 0) {}
        }
    });
    let id = c.add(&url, &d.join("a.bin"), false).unwrap().id;
    c.resume(id).unwrap();
    let t = finish(&c, id).await;
    assert_eq!((t.state, t.retry_count, t.failure_code.as_deref()), (State::Failed, 0, Some("tls")), "{t:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_link_asks_for_a_fresh_one_instead_of_retrying() {
    let d = temp("forbidden");
    let c = open(&d).await;
    let server = behaving(MB, |b| b.status = Some(403)).await;
    let id = add(&c, &server, &d.join("a.bin"));
    assert!(!c.retry_failed(id).unwrap(), "only failed downloads are retried");
    c.resume(id).unwrap();
    let t = finish(&c, id).await;
    assert_eq!((t.state, t.retry_count, t.failure_code.as_deref()), (State::Failed, 0, Some("http-403")), "{t:?}");
    assert_eq!(t.message, "This link needs permission or may have expired. Get a fresh download link.");
    assert_eq!(t.diagnostic.as_deref(), Some("HTTP 403"));
    assert_eq!(
        c.retry_failed(id).unwrap_err(),
        "The source needs permission or the saved link has expired. Open the original page, sign in if needed, then send a fresh link with Syphon This. Enable browser sign-in in the extension when the site requires it."
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retry_failed_resumes_a_download_the_server_dropped() {
    let d = temp("again");
    let c = Coordinator::open(&d.join("store"), TransferOptions { maximum_retries: 0, segmentation_threshold: MB, ..options() }).await.unwrap();
    let server = behaving(3 * MB, |b| b.busy = 1).await;
    let id = add(&c, &server, &d.join("a.bin"));
    c.resume(id).unwrap();
    assert_eq!(finish(&c, id).await.state, State::Failed);
    assert!(c.retry_failed(id).unwrap());
    assert_eq!(finish(&c, id).await.state, State::Completed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_too_big_for_the_drive_stops_before_filling_it() {
    let d = temp("space");
    let c = open(&d).await;
    let server = serve(1 << 55, 0).await;
    let id = add(&c, &server, &d.join("a.bin"));
    c.resume(id).unwrap();
    let t = finish(&c, id).await;
    assert_eq!((t.state, t.failure_code.as_deref()), (State::Failed, Some("disk-full")), "{t:?}");
    assert!(t.message.starts_with("Not enough disk space."), "{}", t.message);
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn finished_files_are_marked_unless_turned_off() {
    for (name, enabled) in [("marked", true), ("unmarked", false)] {
        let d = temp(name);
        let c = Coordinator::open(&d.join("store"), TransferOptions { mark_of_the_web_enabled: enabled, ..options() }).await.unwrap();
        let server = serve(MB, 0).await;
        let id = add(&c, &server, &d.join("a.bin"));
        c.resume(id).unwrap();
        assert_eq!(finish(&c, id).await.state, State::Completed);
        let mark = fs::read_to_string(format!("{}:Zone.Identifier", d.join("a.bin").display()));
        assert_eq!(mark.is_ok_and(|m| m.contains("ZoneId=3")), enabled);
    }
}

fn part_files(dir: &Path) -> usize {
    fs::read_dir(dir).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains(".syphon-part")).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_split_download_keeps_one_part_file() {
    let d = temp("onefile");
    let c = open(&d).await;
    let server = serve(20 * MB, 20).await;
    let id = add(&c, &server, &d.join("a.bin"));
    c.resume(id).unwrap();
    until(&c, id, "2 MiB", |t| t.committed >= 2 * MB).await;
    assert_eq!(part_files(&d), 1);
    c.pause(id, false).await;
    let paused = c.get(id).unwrap();
    assert!(paused.single_file && paused.segments.len() >= 4);
    c.resume(id).unwrap();
    let done = finish(&c, id).await;
    assert_eq!((done.state, done.sha256), (State::Completed, Some(expected_sha256(20 * MB))), "{}", done.message);
    assert_eq!(part_files(&d), 0);
    c.restart(id, None).unwrap_err();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_split_download_from_the_current_app_still_finishes() {
    let d = temp("legacy");
    let total = 12 * MB;
    let server = serve(total, 0).await;
    let id = saved(&d, "a.bin", State::Paused, |t| {
        t.url = server.url();
        t.effective_url = Some(server.url());
        t.etag = Some("\"v1\"".into());
        t.total = Some(total);
        t.segments = (0..4).map(|i| Segment { index: i, start: u64::from(i) * 3 * MB, length: 3 * MB, committed: 0, blocks: Vec::new() }).collect();
    });
    let c = open(&d).await;
    c.resume(id).unwrap();
    let done = finish(&c, id).await;
    assert_eq!((done.state, done.single_file, done.sha256), (State::Completed, false, Some(expected_sha256(total))), "{}", done.message);
    assert_eq!(part_files(&d), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_task_speed_limit_is_saved_and_kept() {
    let d = temp("speed");
    let c = open(&d).await;
    let server = serve(MB, 0).await;
    let id = add(&c, &server, &d.join("a.bin"));
    assert_eq!(c.set_speed_limit(id, 10).unwrap_err(), "Choose Unlimited (0), or a speed between 1 KB/s and 1 GB/s.");
    c.set_speed_limit(id, 512 * 1024).unwrap();
    c.close().await;
    // The limit applies again after reopening.
    let c = open(&d).await;
    assert_eq!(c.get(id).unwrap().speed_limit_bytes_per_second, 512 * 1024);
    let started = std::time::Instant::now();
    c.resume(id).unwrap();
    assert_eq!(finish(&c, id).await.state, State::Completed);
    assert!(started.elapsed() >= Duration::from_millis(1800), "{:?}", started.elapsed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_global_speed_limit_from_the_options_is_kept() {
    let d = temp("global-speed");
    let c = Coordinator::open(&d.join("store"), TransferOptions { global_bytes_per_second: 512 * 1024, ..options() }).await.unwrap();
    let server = serve(MB, 0).await;
    let id = add(&c, &server, &d.join("a.bin"));
    let started = std::time::Instant::now();
    c.resume(id).unwrap();
    assert_eq!(finish(&c, id).await.state, State::Completed);
    assert!(started.elapsed() >= Duration::from_millis(1800), "{:?}", started.elapsed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_allows_two_connections_still_completes() {
    let d = temp("two-only");
    let c = open(&d).await;
    let server = behaving(20 * MB, |b| {
        b.max_live = Some(2);
        b.chunk_delay = Some(Duration::from_millis(3));
    })
    .await;
    let id = add(&c, &server, &d.join("a.bin"));
    c.resume(id).unwrap();
    let done = finish(&c, id).await;
    assert_eq!((done.state, done.sha256), (State::Completed, Some(expected_sha256(20 * MB))), "{}", done.message);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_still_waiting_for_its_server_name_takes_it_on_resume() {
    let d = temp("server-name");
    fs::write(d.join("get.php"), b"mine").unwrap();
    let server = serve_as(MB, "attachment; filename=real.bin").await;
    let url = server.url();
    let id = saved(&d, "get.php", State::Paused, |t| {
        t.url = url;
        t.resolve_filename_from_response = true;
    });
    let c = open(&d).await;
    c.resume(id).unwrap();
    let t = finish(&c, id).await;
    assert_eq!((t.state, &t.destination), (State::Completed, &d.join("real.bin")), "{t:?}");
    assert_eq!(fs::read(d.join("get.php")).unwrap(), b"mine");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fully_received_file_without_its_hash_is_finished_not_fetched_again() {
    let d = temp("all-received");
    let server = serve(MB, 0).await;
    let bytes: Vec<u8> = (0..MB).map(syphon_engine::testserver::byte_at).collect();
    let id = saved(&d, "a.bin", State::Paused, |t| {
        t.url = server.url();
        t.effective_url = Some(server.url());
        t.etag = Some("\"v1\"".into());
        (t.total, t.committed) = (Some(MB), MB);
        t.blocks = vec![Block { offset: 0, length: MB as u32, sha256: hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes)) }];
        fs::write(&t.part_path, &bytes).unwrap();
    });
    let c = open(&d).await;
    c.resume(id).unwrap();
    let t = finish(&c, id).await;
    assert_eq!((t.state, t.message.as_str()), (State::Completed, "Download complete."), "{t:?}");
    assert_eq!(fs::read(d.join("a.bin")).unwrap(), bytes);
    assert_eq!(server.requests.load(std::sync::atomic::Ordering::SeqCst), 0, "nothing is fetched again");
}

async fn serve_as(total: u64, disposition: &str) -> Server {
    let mut behavior = Behavior::new(total);
    behavior.disposition = Some(disposition.into());
    start(behavior, 0).await
}

async fn fetch(c: &Coordinator, url: &str, folder: &Path) -> Task {
    let id = c.add_link(url, folder, None).unwrap().id;
    c.resume(id).unwrap();
    finish(c, id).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_is_saved_under_the_name_the_server_gives() {
    for (name, total) in [("one", MB), ("split", 20 * MB)] {
        let d = temp(name);
        let c = open(&d).await;
        let server = serve_as(total, "attachment; filename=\"report.pdf\"").await;
        let url = format!("http://{}/get?id=1", server.addr);
        let added = c.add_link(&url, &d, None).unwrap();
        // Its folder starts under Misc from the bare link leaf, then updates to the server filename's category.
        let sorted = d.join("Misc");
        assert_eq!(added.destination, sorted.join("get"));
        c.resume(added.id).unwrap();
        let first = finish(&c, added.id).await;
        assert_eq!((first.state, &first.destination), (State::Completed, &d.join("Documents").join("report.pdf")), "{first:?}");
        assert!(!first.resolve_filename_from_response);
        assert_eq!(first.part_path, added.part_path);
        let second = fetch(&c, &url, &d).await;
        assert_eq!(second.destination, d.join("Documents").join("report (2).pdf"), "{second:?}");
        assert_eq!(second.sha256, first.sha256);
        assert_eq!(fs::metadata(d.join("Documents").join("report.pdf")).unwrap().len(), total);
        c.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hostile_server_name_stays_in_the_folder() {
    let d = temp("hostile");
    let folder = d.join("in");
    fs::create_dir_all(&folder).unwrap();
    let c = open(&d).await;
    for (given, category, expected) in [("..\\..\\evil.exe", "Programs", "evil.exe"), ("CON", "Misc", "_CON"), ("C:\\x:y?.txt", "Documents", "x_y_.txt")] {
        let server = serve_as(MB, &format!("attachment; filename=\"{given}\"")).await;
        let t = fetch(&c, &server.url(), &folder).await;
        assert_eq!((t.state, &t.destination), (State::Completed, &folder.join(category).join(expected)), "{t:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_a_header_the_final_link_names_the_file() {
    let d = temp("final-leaf");
    let c = open(&d).await;
    let target = serve(MB, 0).await;
    let mut behavior = Behavior::new(0);
    behavior.redirect = Some(target.url());
    let site = start(behavior, 0).await;
    let t = fetch(&c, &format!("http://{}/get", site.addr), &d).await;
    assert_eq!((t.state, &t.destination), (State::Completed, &d.join("Misc").join("file.bin")), "{t:?}");
    // Neither gives a name: the one from the first link stays.
    let bare = format!("http://{}/", target.addr);
    let t = fetch(&c, &bare, &d).await;
    assert_eq!(t.destination, d.join("Misc").join("download.bin"), "{t:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_link_twice_at_once_makes_two_numbered_files() {
    let d = temp("twice");
    let c = open(&d).await;
    let mut behavior = Behavior::new(4 * MB);
    behavior.chunk_delay = Some(Duration::from_millis(10));
    let server = start(behavior, 0).await;
    let ids: Vec<Uuid> = (0..2).map(|_| c.add_link(&server.url(), &d, None).unwrap().id).collect();
    for id in &ids {
        c.resume(*id).unwrap();
    }
    let mut names = Vec::new();
    for id in ids {
        let t = finish(&c, id).await;
        assert_eq!(t.state, State::Completed, "{t:?}");
        names.push(t.destination);
    }
    assert_ne!(names[0], names[1]);
    assert!(names.iter().all(|n| n.exists()), "{names:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chosen_name_is_kept() {
    let d = temp("chosen");
    let c = open(&d).await;
    let server = serve_as(MB, "attachment; filename=other.bin").await;
    let id = c.add_link(&server.url(), &d, Some("..\\given.bin")).unwrap().id;
    c.resume(id).unwrap();
    let t = finish(&c, id).await;
    assert_eq!((t.state, &t.destination), (State::Completed, &d.join("Misc").join("given.bin")), "{t:?}");
    assert_eq!(c.add_link("https://www.youtube.com/playlist?list=PL1", &d, None).unwrap_err(), NEEDS_CURRENT);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_video_page_is_recorded_as_a_media_download() {
    let d = temp("page");
    let c = open(&d).await;
    let t = c.add("https://youtu.be/dQw4w9WgXcQ?si=1", &d.join("clip.bin"), true).unwrap();
    assert_eq!((t.url.as_str(), t.media_format.as_deref()), ("https://www.youtube.com/watch?v=dQw4w9WgXcQ", Some("mp4")));
    assert_eq!(t.destination, d.join("clip.mp4"));
    let linked = c.add_link("https://youtu.be/dQw4w9WgXcQ", &d, None).unwrap();
    assert_eq!(linked.destination, d.join("youtube-dQw4w9WgXcQ.mp4"));
    assert!(!linked.resolve_filename_from_response);
    let named = c.add_link("https://youtu.be/dQw4w9WgXcQ", &d, Some("talk.webm")).unwrap();
    assert_eq!(named.destination, d.join("talk.mp4"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn new_downloads_use_one_connection_while_that_is_preferred() {
    let d = temp("single-by-default");
    let c = open(&d).await;
    assert!(!c.add_link("http://127.0.0.1:9/a.bin", &d, None).unwrap().single_connection);
    c.prefer_single_connection(true);
    assert!(c.add_link("http://127.0.0.1:9/b.bin", &d, None).unwrap().single_connection);
    assert!(c.add("http://127.0.0.1:9/c.bin", &d.join("c.bin"), true).unwrap().single_connection);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_leaves_failed_and_cancelled_alone_and_pauses_queued_and_retrying() {
    let d = temp("pause-failed");
    let c = Coordinator::open(&d.join("store"), TransferOptions::default()).await.unwrap();
    let gone = start(Behavior { status: Some(403), ..Behavior::new(1024) }, 0).await;
    let failed_id = add(&c, &gone, &d.join("gone.bin"));
    c.resume(failed_id).unwrap();
    let failed = finish(&c, failed_id).await;
    assert_eq!(failed.state, State::Failed);
    let reason = failed.message.clone();

    c.pause(failed_id, false).await;
    assert_eq!((c.get(failed_id).unwrap().state, c.get(failed_id).unwrap().message), (State::Failed, reason.clone()));
    c.pause(failed_id, true).await;
    assert_eq!((c.get(failed_id).unwrap().state, c.get(failed_id).unwrap().message), (State::Failed, reason));

    // Queued -> Cancelled -> Paused (leaves Cancelled alone).
    let queued_id = add(&c, &gone, &d.join("queued.bin"));
    c.pause(queued_id, false).await;
    assert_eq!(c.get(queued_id).unwrap().state, State::Paused);
    c.pause(queued_id, true).await;
    let cancelled = c.get(queued_id).unwrap();
    assert_eq!(cancelled.state, State::Cancelled);
    c.pause(queued_id, false).await;
    assert_eq!((c.get(queued_id).unwrap().state, c.get(queued_id).unwrap().message), (State::Cancelled, cancelled.message));

    let retrying_srv = start(Behavior { busy: 5, ..Behavior::new(1024) }, 0).await;
    let retry_id = add(&c, &retrying_srv, &d.join("retry.bin"));
    c.resume(retry_id).unwrap();
    until(&c, retry_id, "RetryWaiting", |t| t.state == State::RetryWaiting).await;
    c.pause(retry_id, false).await;
    assert_eq!(c.get(retry_id).unwrap().state, State::Paused);
}
