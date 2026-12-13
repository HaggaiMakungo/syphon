//! A new link for a half-done download is taken only when it is the same file.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use syphon_coordinator::*;
use syphon_engine::testserver::{expected_sha256, start, Behavior, Server};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MB: u64 = 1024 * 1024;
const TOTAL: u64 = 8 * MB;
const DIFFERENT: &str = "The new link points to different file data. Saved progress was kept; choose another link or restart fresh.";
const NOT_SAME: &str = "The new link does not identify the same resumable file. Saved progress was kept; choose another link or restart fresh.";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("links-{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

async fn serve(change: impl FnOnce(&mut Behavior)) -> Server {
    let mut behavior = Behavior::new(TOTAL);
    change(&mut behavior);
    start(behavior, 0).await
}

/// A download paused with at least a quarter of the file saved, in one piece or several.
async fn half_done(name: &str, segmented: bool) -> (Coordinator, Uuid, Server) {
    let dir = temp(name);
    let options = TransferOptions { segmentation_threshold: if segmented { MB } else { 64 * MB }, ..TransferOptions::default() };
    let c = Coordinator::open(&dir.join("store"), options).await.unwrap();
    let old = serve(|b| b.chunk_delay = Some(Duration::from_millis(20))).await;
    let id = c.add(&old.url(), &dir.join("a.bin"), false).unwrap().id;
    c.resume(id).unwrap();
    let started = Instant::now();
    while c.get(id).unwrap().committed < 2 * MB {
        assert!(started.elapsed() < Duration::from_secs(20), "{:?}", c.get(id));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    c.pause(id, false).await;
    assert_eq!(c.get(id).unwrap().segments.is_empty(), !segmented);
    (c, id, old)
}

async fn replace(c: &Coordinator, id: Uuid, url: &str) -> Result<(), String> {
    c.replace_link(id, url, CancellationToken::new()).await
}

fn unchanged(c: &Coordinator, before: &Task, part: &[u8]) {
    let now = c.get(before.id).unwrap();
    assert_eq!((&now.url, now.committed, now.state, &now.message), (&before.url, before.committed, before.state, &before.message));
    assert_eq!(fs::read(&before.part_path).unwrap(), part);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_file_at_a_new_link_keeps_its_progress() {
    for segmented in [false, true] {
        let (c, id, _old) = half_done("same", segmented).await;
        let committed = c.get(id).unwrap().committed;
        let new = serve(|_| {}).await;
        replace(&c, id, &new.url()).await.unwrap();
        let t = c.get(id).unwrap();
        assert_eq!((t.url.as_str(), t.committed, t.state, t.message.as_str()), (new.url().as_str(), committed, State::Paused, "New link checked against saved data. Resume when ready."), "{segmented}");
        c.resume(id).unwrap();
        c.wait_idle(id).await;
        let t = c.get(id).unwrap();
        assert_eq!((t.state, t.sha256), (State::Completed, Some(expected_sha256(TOTAL))), "{}", t.message);
        // Only samples of the saved part are read again, so the rest is all the new link must send.
        assert!(new.served.load(std::sync::atomic::Ordering::SeqCst) >= TOTAL - committed);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_file_is_refused_and_everything_stays() {
    for segmented in [false, true] {
        let (c, id, _old) = half_done("other", segmented).await;
        let before = c.get(id).unwrap();
        let part = fs::read(&before.part_path).unwrap();

        let different = serve(|b| b.salt = 1).await;
        assert_eq!(replace(&c, id, &different.url()).await.unwrap_err(), DIFFERENT, "{segmented}");
        let renamed = serve(|b| b.etag = Some("\"v2\"".into())).await;
        assert_eq!(replace(&c, id, &renamed.url()).await.unwrap_err(), NOT_SAME);
        unchanged(&c, &before, &part);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_else_happens_while_a_link_is_checked() {
    let (c, id, _old) = half_done("cancel", false).await;
    let before = c.get(id).unwrap();
    let part = fs::read(&before.part_path).unwrap();
    let slow = serve(|b| b.chunk_delay = Some(Duration::from_millis(200))).await;
    let (cancel, checker, url) = (CancellationToken::new(), c.clone(), slow.url());
    let token = cancel.clone();
    let check = tokio::spawn(async move { checker.replace_link(id, &url, token).await });
    tokio::time::sleep(Duration::from_millis(300)).await;

    assert_eq!(c.resume(id).unwrap_err(), "This download's new link is being checked.");
    assert_eq!(c.restart(id, None).unwrap_err(), "Wait for the download link check to finish.");
    assert_eq!(c.remove(id, true).await.unwrap_err(), "Wait for the download link check to finish.");
    assert_eq!(replace(&c, id, &slow.url()).await.unwrap_err(), "This download's new link is already being checked.");
    c.resume_all().unwrap();
    assert_eq!(c.get(id).unwrap().state, State::Paused);

    cancel.cancel();
    assert_eq!(check.await.unwrap().unwrap_err(), "Link check cancelled. Your existing link and progress were kept.");
    unchanged(&c, &before, &part);
    c.remove(id, true).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_paused_file_takes_a_direct_link() {
    let dir = temp("refused");
    let c = Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap();
    let new = serve(|_| {}).await;

    let video = c.add("https://www.youtube.com/watch?v=abcdefghijk", &dir.join("v.mp4"), true).unwrap().id;
    assert_eq!(replace(&c, video, &new.url()).await.unwrap_err(), "Pause an unfinished ordinary file download before updating its link.");

    let file = c.add("http://127.0.0.1:9/gone.bin", &dir.join("a.bin"), true).unwrap().id;
    assert_eq!(replace(&c, file, "https://www.youtube.com/watch?v=abcdefghijk").await.unwrap_err(), "Use a fresh direct file link.");
    assert_eq!(replace(&c, file, "not a link").await.unwrap_err(), "Paste a fresh HTTP or HTTPS file link.");
    let missing = serve(|b| b.status = Some(404)).await;
    assert_eq!(replace(&c, file, &missing.url()).await.unwrap_err(), "The new link could not be opened. Check that it is a direct download link and that you are signed in.");
    assert_eq!(replace(&c, file, "http://127.0.0.1:9/still-gone.bin").await.unwrap_err(), "The link could not be checked. Your existing link and progress were kept.");

    // With nothing saved yet, any file that answers will do.
    replace(&c, file, &new.url()).await.unwrap();
    let t = c.get(file).unwrap();
    assert_eq!((t.url.as_str(), t.message.as_str()), (new.url().as_str(), "Download link updated. Resume when ready."));
    c.resume(file).unwrap();
    c.wait_idle(file).await;
    assert_eq!(c.get(file).unwrap().sha256, Some(expected_sha256(TOTAL)));
    assert_eq!(replace(&c, file, &new.url()).await.unwrap_err(), "Pause an unfinished ordinary file download before updating its link.");
}

/// Checking a link reads a few saved blocks, not everything saved.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_samples_of_the_saved_data_are_read_again() {
    for segmented in [false, true] {
        let (c, id, _old) = half_done("samples", segmented).await;
        let new = serve(|_| {}).await;
        replace(&c, id, &new.url()).await.unwrap();
        let read = new.served.load(std::sync::atomic::Ordering::SeqCst);
        assert!(read <= 4 * 2 * MB + 1, "{read}");
    }
}

/// A site that ignores ranges can only start again, and only when asked to.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_site_that_cannot_resume_starts_again_only_when_asked() {
    let (c, id, _old) = half_done("noranges", false).await;
    let before = c.get(id).unwrap();
    let part = fs::read(&before.part_path).unwrap();
    let plain = serve(|b| b.ranges = false).await;
    assert_eq!(replace(&c, id, &plain.url()).await.unwrap_err(), LINK_CANNOT_RESUME);
    unchanged(&c, &before, &part);

    c.restart_with_link(id, &plain.url(), None).unwrap();
    c.wait_idle(id).await;
    let t = c.get(id).unwrap();
    assert_eq!((t.state, t.url, t.sha256), (State::Completed, plain.url(), Some(expected_sha256(TOTAL))), "{}", t.message);
}
