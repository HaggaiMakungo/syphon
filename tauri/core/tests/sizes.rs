//! The size of a download whose server does not say it up front.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use syphon_coordinator::media::estimate_from_playback;
use syphon_coordinator::*;
use syphon_engine::testserver::{expected_sha256, start, Behavior, Server};
use syphon_engine::{probe_size, Options};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MB: u64 = 1024 * 1024;
const TOTAL: u64 = 5 * MB;
const FROM_METADATA: &str = "Server size metadata; the source did not supply a matching strong file identity.";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("sizes-{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A server whose whole-file answer has no length, slowly enough to be watched.
async fn unsized_server(change: impl FnOnce(&mut Behavior)) -> Server {
    let mut behavior = Behavior::new(TOTAL);
    (behavior.no_length, behavior.chunk_delay) = (true, Some(Duration::from_millis(25)));
    change(&mut behavior);
    start(behavior, 0).await
}

async fn begin(name: &str, server: &Server) -> (Coordinator, Uuid) {
    let dir = temp(name);
    let c = Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap();
    let id = c.add(&server.url(), &dir.join("a.bin"), false).unwrap().id;
    c.resume(id).unwrap();
    (c, id)
}

async fn until(c: &Coordinator, id: Uuid, what: &str, done: impl Fn(&Task) -> bool) -> Task {
    let started = Instant::now();
    loop {
        let task = c.get(id).unwrap();
        if done(&task) {
            return task;
        }
        assert!(started.elapsed() < Duration::from_secs(20) && !matches!(task.state, State::Completed | State::Failed), "waiting for {what}: {task:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn finish(c: &Coordinator, id: Uuid) -> Task {
    c.wait_idle(id).await;
    let task = c.get(id).unwrap();
    assert_eq!((task.state, task.sha256.clone()), (State::Completed, Some(expected_sha256(TOTAL))), "{task:?}");
    assert_eq!((task.total, task.estimated_total, task.size_estimate_source.clone()), (Some(TOTAL), None, None));
    task
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_size_confirmed_by_the_same_identity_becomes_the_total() {
    let server = unsized_server(|_| {}).await;
    let (c, id) = begin("confirmed", &server).await;
    let t = until(&c, id, "the total", |t| t.total.is_some()).await;
    assert_eq!((t.state, t.total, t.estimated_total), (State::Downloading, Some(TOTAL), None));
    finish(&c, id).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unconfirmed_size_is_only_an_estimate() {
    let server = unsized_server(|b| b.etag = None).await;
    let (c, id) = begin("estimate", &server).await;
    let t = until(&c, id, "an estimate", |t| t.estimated_total.is_some()).await;
    assert_eq!((t.total, t.estimated_total, t.size_estimate_source.as_deref()), (None, Some(TOTAL), Some(FROM_METADATA)));
    finish(&c, id).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_probe_that_hangs_does_not_delay_the_download() {
    // Waiting for the probe would take two seconds every time; a busy computer is only slow sometimes.
    let mut quickest = Duration::MAX;
    for _ in 0..3 {
        let server = unsized_server(|b| (b.etag, b.chunk_delay, b.hang_later_probes) = (None, None, true)).await;
        let started = Instant::now();
        let (c, id) = begin("hang", &server).await;
        c.wait_idle(id).await;
        assert_eq!(c.get(id).unwrap().state, State::Completed);
        quickest = quickest.min(started.elapsed());
        if quickest < Duration::from_millis(1800) {
            return;
        }
    }
    panic!("{quickest:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_confirmed_size_lets_a_paused_download_carry_on() {
    let server = unsized_server(|_| {}).await;
    let (c, id) = begin("pause", &server).await;
    until(&c, id, "a megabyte", |t| t.total.is_some() && t.committed >= MB).await;
    c.pause(id, false).await;
    let t = c.get(id).unwrap();
    assert_eq!((t.state, t.message.as_str(), t.restart_required, t.total), (State::Paused, "Paused. Progress saved.", false, Some(TOTAL)));
    c.resume(id).unwrap();
    finish(&c, id).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_body_that_stops_short_of_the_confirmed_size_is_continued() {
    let server = unsized_server(|b| b.cut_full = Some(3 * MB)).await;
    let (c, id) = begin("short", &server).await;
    finish(&c, id).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_probe_redirected_elsewhere_carries_no_cookie() {
    let target = start(Behavior::new(TOTAL), 0).await;
    let mut behavior = Behavior::new(TOTAL);
    behavior.redirect = Some(target.url());
    let first = start(behavior, 0).await;
    let cookie = syphon_engine::Cookie { name: "session".into(), value: "secret".into(), domain: "127.0.0.1".into(), path: "/".into(), secure: false, host_only: true, expires: None };
    let context = syphon_engine::RequestContext { url: first.url(), referrer: None, user_agent: None, cookies: vec![cookie] };
    let options = Options { context: Some(Arc::new(context)), ..Options::default() };

    let found = probe_size(&first.url(), &target.url(), Some("\"v1\""), &options, CancellationToken::new()).await;
    assert_eq!(found, Some((TOTAL, true)));
    assert!(first.heads.lock().unwrap()[0].to_lowercase().contains("cookie: session=secret"));
    assert!(!target.heads.lock().unwrap()[0].to_lowercase().contains("cookie"));

    // A different file identity, or another link than the one being downloaded, tells nothing.
    assert_eq!(probe_size(&first.url(), &target.url(), Some("\"v2\""), &options, CancellationToken::new()).await, None);
    assert_eq!(probe_size(&first.url(), &first.url(), None, &options, CancellationToken::new()).await, None);
}

#[test]
fn playback_gives_an_estimate_once_there_is_enough_of_it() {
    assert_eq!(estimate_from_playback(Some(100.0), MB, 20.0), Some(TOTAL));
    assert_eq!(estimate_from_playback(Some(100.0), 100 * 1024, 20.0), None);
    assert_eq!(estimate_from_playback(Some(100.0), MB, 5.0), None);
    assert_eq!(estimate_from_playback(Some(100.0), MB, 120.0), None);
    assert_eq!(estimate_from_playback(None, MB, 20.0), None);
}
