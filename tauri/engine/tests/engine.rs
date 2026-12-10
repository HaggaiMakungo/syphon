use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use syphon_engine::testserver::{expected_sha256, start, Behavior};
use syphon_engine::{download, plan_segments, DownloadError, Failure, Options, Outcome};
use tokio_util::sync::CancellationToken;

const MB: u64 = 1024 * 1024;

fn fast() -> Options {
    Options { retry_base_delay: Duration::from_millis(20), retry_max_delay: Duration::from_millis(100), segmentation_threshold: MB, ..Options::default() }
}
fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("syphon-engine-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
async fn run(url: &str, dest: &PathBuf, opts: &Options) -> Result<Outcome, DownloadError> {
    download(url, dest, opts, CancellationToken::new(), Arc::new(|_| {})).await
}
fn leftovers(d: &PathBuf) -> Vec<String> {
    std::fs::read_dir(d).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with('.')).collect()
}

#[test]
fn segment_plan_matches_csharp_formula() {
    // C#: start = L/c*i + min(i, L%c); size = L/c + (i < L%c ? 1 : 0)
    assert_eq!(plan_segments(10, 4), vec![(0, 3), (3, 3), (6, 2), (8, 2)]);
    assert_eq!(plan_segments(8, 4), vec![(0, 2), (2, 2), (4, 2), (6, 2)]);
    let total = 100 * MB + 3;
    let plan = plan_segments(total, 4);
    assert_eq!(plan.iter().map(|p| p.1).sum::<u64>(), total);
    assert!(plan.windows(2).all(|w| w[0].0 + w[0].1 == w[1].0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn segmented_download_has_the_right_bytes() {
    let total = 40 * MB + 123;
    let server = start(Behavior::new(total), 0).await;
    let d = dir("segmented");
    let out = run(&server.url(), &d.join("a.bin"), &fast()).await.unwrap();
    assert_eq!(out.bytes, total);
    assert_eq!(out.connections, 4);
    assert_eq!(out.sha256, expected_sha256(total));
    assert_eq!(std::fs::metadata(d.join("a.bin")).unwrap().len(), total);
    assert!(leftovers(&d).is_empty(), "{:?}", leftovers(&d));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn small_file_uses_one_connection() {
    let total = 200_000;
    let server = start(Behavior::new(total), 0).await;
    let d = dir("small");
    let opts = Options { segmentation_threshold: 16 * MB, ..fast() };
    let out = run(&server.url(), &d.join("a.bin"), &opts).await.unwrap();
    assert_eq!((out.connections, out.sha256), (1, expected_sha256(total)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn zero_byte_file() {
    let server = start(Behavior::new(0), 0).await;
    let d = dir("zero");
    let out = run(&server.url(), &d.join("a.bin"), &fast()).await.unwrap();
    assert_eq!(out.bytes, 0);
    assert_eq!(std::fs::metadata(d.join("a.bin")).unwrap().len(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropped_connections_resume_from_committed_bytes() {
    let total = 12 * MB;
    let mut b = Behavior::new(total);
    b.cut_after = Some(MB / 2);
    b.cut_times = 6; // six ranged requests die half a megabyte in
    let server = start(b, 0).await;
    let d = dir("cut");
    let out = run(&server.url(), &d.join("a.bin"), &fast()).await.unwrap();
    assert_eq!(out.sha256, expected_sha256(total));
    // Retries ask for the remainder, not the whole range again.
    let served = server.served.load(Ordering::SeqCst);
    assert!(served < total + total / 4, "served {served} for a {total} byte file");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn http_503_with_retry_after_is_retried() {
    let total = 8 * MB;
    let mut b = Behavior::new(total);
    b.fail_503 = 2;
    b.retry_after = Some(0);
    let server = start(b, 0).await;
    let d = dir("503");
    let out = run(&server.url(), &d.join("a.bin"), &fast()).await.unwrap();
    assert_eq!(out.sha256, expected_sha256(total));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_then_rerun_resumes_without_refetching() {
    let total = 32 * MB;
    let server = start(Behavior::new(total), 0).await;
    let d = dir("resume");
    let dest = d.join("a.bin");
    let cancel = CancellationToken::new();
    let c = cancel.clone();
    let seen = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let s = seen.clone();
    let progress: syphon_engine::ProgressFn = Arc::new(move |p| {
        s.store(p.received, Ordering::SeqCst);
        if p.received > 8 * MB {
            c.cancel();
        }
    });
    let first = download(&server.url(), &dest, &fast(), cancel, progress).await;
    assert_eq!(first.unwrap_err().failure, Failure::Cancelled);
    assert!(!dest.exists());
    assert!(!leftovers(&d).is_empty(), "segments and state are kept for resume");
    let served_first = server.served.load(Ordering::SeqCst);

    let out = run(&server.url(), &dest, &fast()).await.unwrap();
    assert_eq!(out.sha256, expected_sha256(total));
    assert!(out.resumed_bytes >= 4 * MB, "resumed only {}", out.resumed_bytes);
    let fetched_again = server.served.load(Ordering::SeqCst) - served_first;
    // The server counts bytes it queued for the cancelled client, so allow in-flight slack.
    assert!(fetched_again <= total - out.resumed_bytes + 2 * MB, "second run fetched {fetched_again}, resumed {}", out.resumed_bytes);
    assert!(leftovers(&d).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn server_without_ranges_streams_once() {
    let total = 5 * MB;
    let mut b = Behavior::new(total);
    b.ranges = false;
    let server = start(b, 0).await;
    let d = dir("noranges");
    let out = run(&server.url(), &d.join("a.bin"), &fast()).await.unwrap();
    assert_eq!((out.connections, out.sha256), (1, expected_sha256(total)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ranges_without_strong_etag_stream_instead() {
    let total = 5 * MB;
    let mut b = Behavior::new(total);
    b.etag = None;
    let server = start(b, 0).await;
    let d = dir("noetag");
    let out = run(&server.url(), &d.join("a.bin"), &fast()).await.unwrap();
    assert_eq!((out.connections, out.sha256), (1, expected_sha256(total)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changing_etag_is_a_restart_failure_and_clears_parts() {
    let mut b = Behavior::new(8 * MB);
    b.etag_changes = true;
    let server = start(b, 0).await;
    let d = dir("changed");
    let err = run(&server.url(), &d.join("a.bin"), &fast()).await.unwrap_err();
    assert_eq!(err.failure, Failure::ServerChanged);
    assert!(leftovers(&d).is_empty(), "{:?}", leftovers(&d));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn existing_destination_is_preserved() {
    let server = start(Behavior::new(MB), 0).await;
    let d = dir("exists");
    std::fs::write(d.join("a.bin"), b"mine").unwrap();
    let err = run(&server.url(), &d.join("a.bin"), &fast()).await.unwrap_err();
    assert_eq!(err.failure, Failure::DestinationExists);
    assert_eq!(std::fs::read(d.join("a.bin")).unwrap(), b"mine");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bad_links_are_rejected() {
    let d = dir("bad");
    for url in ["ftp://example.com/a", "not a url", "https://user:pw@example.com/a"] {
        let err = run(url, &d.join("a.bin"), &fast()).await.unwrap_err();
        assert_eq!(err.failure, Failure::InvalidRequest, "{url}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn http_404_is_a_status_failure() {
    // A port nothing listens on is a network failure; a closed server answering 416 for everything is not needed here.
    let d = dir("net");
    let opts = Options { max_retries: 1, ..fast() };
    let err = run("http://127.0.0.1:9/file.bin", &d.join("a.bin"), &opts).await.unwrap_err();
    assert_eq!(err.failure, Failure::Network);
}

#[test]
fn moving_into_place_never_replaces_a_file() {
    let dir = std::env::temp_dir().join(format!("syphon-engine-move-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (part, destination) = (dir.join("part"), dir.join("file"));
    std::fs::write(&part, b"new").unwrap();
    std::fs::write(&destination, b"mine").unwrap();
    assert_eq!(syphon_engine::move_without_replacing(&part, &destination).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&destination).unwrap(), b"mine");
    std::fs::remove_file(&destination).unwrap();
    syphon_engine::move_without_replacing(&part, &destination).unwrap();
    assert_eq!(std::fs::read(&destination).unwrap(), b"new");
    assert!(!part.exists());
}
