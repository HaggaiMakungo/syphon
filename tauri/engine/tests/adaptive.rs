use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use syphon_engine::testserver::{expected_sha256, start, Behavior, Server};
use syphon_engine::{transfer, Checkpoint, DownloadError, Limiter, Options, Sink};
use tokio_util::sync::CancellationToken;

const MB: u64 = 1024 * 1024;

fn fast() -> Options {
    Options { retry_base_delay: Duration::from_millis(100), retry_max_delay: Duration::from_millis(200), segmentation_threshold: MB, max_retries: 0, ..Options::default() }
}

fn part(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("syphon-adaptive-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join(".a.part")
}

#[derive(Default)]
struct Quiet(Mutex<Checkpoint>);

impl Sink for Quiet {
    fn commit(&self, c: &Checkpoint) -> std::io::Result<()> {
        *self.0.lock().unwrap() = c.clone();
        Ok(())
    }
    fn progress(&self, _received: u64, _connections: u32) {}
}

async fn run(url: String, part: PathBuf, opts: Options) -> Result<Checkpoint, DownloadError> {
    transfer(&url, &part, Checkpoint::default(), &opts, Arc::new(Quiet::default()), CancellationToken::new()).await
}

async fn serve(total: u64, change: impl FnOnce(&mut Behavior)) -> Server {
    let mut behavior = Behavior::new(total);
    change(&mut behavior);
    start(behavior, 0).await
}

fn assert_whole(part: &PathBuf, done: &Checkpoint, total: u64) {
    assert_eq!(done.committed, total);
    let mut segments = done.segments.clone();
    segments.sort_by_key(|s| s.start);
    let mut end = 0;
    for s in &segments {
        assert_eq!((s.start, s.committed), (end, s.length), "coverage must stay exact");
        end += s.length;
    }
    assert!(done.segments.is_empty() || end == total);
    assert_eq!(hex::encode(Sha256::digest(std::fs::read(part).unwrap())), expected_sha256(total));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn starts_with_two_connections_and_grows_after_progress() {
    // 64 KiB every 100 ms per connection, so 256 KiB of progress takes 400 ms.
    let server = serve(8 * MB, |b| b.chunk_delay = Some(Duration::from_millis(100))).await;
    let file = part("grow");
    let running = tokio::spawn(run(server.url(), file.clone(), Options { adaptive: true, ..fast() }));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(server.live.load(Ordering::SeqCst), 2, "two connections until they show progress");
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(server.live.load(Ordering::SeqCst), 4);
    let done = running.await.unwrap().unwrap();
    assert_whole(&file, &done, 8 * MB);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_connection_lowers_the_count_and_the_file_still_completes() {
    let server = serve(16 * MB, |b| {
        b.max_live = Some(2);
        b.chunk_delay = Some(Duration::from_millis(5));
    })
    .await;
    let file = part("refused");
    // A refusal that finds nothing else in flight falls back to an ordinary retry.
    let done = run(server.url(), file.clone(), Options { adaptive: true, max_retries: 3, ..fast() }).await.unwrap();
    assert_whole(&file, &done, 16 * MB);
    // Having been refused, it settles on fewer connections instead of asking again and again.
    let refused = server.refused.load(Ordering::SeqCst);
    assert!((1..=4).contains(&refused), "{refused}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_idle_connection_splits_the_slowest_range() {
    // The range starting at byte 0 crawls; the other three finish and help it.
    let server = serve(32 * MB, |b| b.slow_range = Some((0, Duration::from_millis(150)))).await;
    let file = part("steal");
    let done = run(server.url(), file.clone(), fast()).await.unwrap();
    assert_whole(&file, &done, 32 * MB);
    assert!(done.segments.len() > 4 && done.segments.len() <= 64, "{}", done.segments.len());
    for s in done.segments.iter().filter(|s| s.index >= 4 && s.start < 8 * MB) {
        assert_eq!(s.start % 65536, 0, "split on a 64 KiB boundary: {}", s.start);
    }
    let slow = done.segments.iter().find(|s| s.index == 0).unwrap();
    assert!(slow.length < 8 * MB, "the slow range was relieved of its far half: {}", slow.length);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_range_is_retried_by_itself_while_others_progress() {
    for (name, retries, succeeds) in [("range-retry", 1, true), ("range-none", 0, false)] {
        let server = serve(16 * MB, |b| {
            b.cut_after = Some(MB / 2);
            b.cut_times = 1;
            b.chunk_delay = Some(Duration::from_millis(5));
        })
        .await;
        let file = part(name);
        let result = run(server.url(), file.clone(), Options { range_retries: retries, ..fast() }).await;
        match result {
            Ok(done) => {
                assert!(succeeds, "{name}");
                assert_whole(&file, &done, 16 * MB);
            }
            Err(e) => assert!(!succeeds && e.transient, "{name}: {e}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_speed_limit_is_kept() {
    for (name, connections) in [("limit-single", 1), ("limit-segments", 4)] {
        // Never too fast; a busy computer may be too slow, but not every time.
        let mut quickest = Duration::MAX;
        for _ in 0..3 {
            let server = serve(MB, |_| {}).await;
            let limiter = Arc::new(Limiter::new());
            let id = uuid::Uuid::new_v4();
            limiter.set_task(id, 512 * 1024).unwrap();
            let file = part(name);
            let started = Instant::now();
            let opts = Options { connections, segmentation_threshold: 65536, limiter: Some((limiter, id)), ..fast() };
            let done = run(server.url(), file.clone(), opts).await.unwrap();
            let took = started.elapsed();
            assert!(took >= Duration::from_millis(1800), "{name}: {took:?}");
            assert_whole(&file, &done, MB);
            quickest = quickest.min(took);
            if quickest < Duration::from_secs(8) {
                break;
            }
        }
        assert!(quickest < Duration::from_secs(8), "{name}: {quickest:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_global_limit_covers_every_task_and_rates_are_validated() {
    let limiter = Limiter::new();
    for rate in [1, 1023, 1024 * 1024 * 1024 + 1] {
        assert_eq!(limiter.set_global(rate).unwrap_err().message, "Choose Unlimited (0), or a speed between 1 KB/s and 1 GB/s.");
    }
    limiter.set_global(100 * 1024).unwrap();
    let limiter = Arc::new(limiter);
    let started = Instant::now();
    let takers: Vec<_> = (0..2)
        .map(|_| {
            let limiter = limiter.clone();
            tokio::spawn(async move {
                let (id, mut left) = (uuid::Uuid::new_v4(), 50 * 1024);
                while left > 0 {
                    left -= limiter.take(id, left).await;
                }
            })
        })
        .collect();
    for taker in takers {
        taker.await.unwrap();
    }
    assert!(started.elapsed() >= Duration::from_millis(900), "{:?}", started.elapsed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_more_than_four_requests_run_against_one_server() {
    let server = serve(8 * MB, |b| b.chunk_delay = Some(Duration::from_millis(5))).await;
    let limiter = Arc::new(Limiter::new());
    let tasks: Vec<_> = ["origin-a", "origin-b"]
        .into_iter()
        .map(|name| {
            let opts = Options { limiter: Some((limiter.clone(), uuid::Uuid::new_v4())), connections_per_origin: 4, ..fast() };
            let file = part(name);
            (file.clone(), tokio::spawn(run(server.url(), file, opts)))
        })
        .collect();
    for (file, task) in tasks {
        assert_whole(&file, &task.await.unwrap().unwrap(), 8 * MB);
    }
    let peak = server.peak.load(Ordering::SeqCst);
    assert!(peak <= 4, "{peak}");
}
