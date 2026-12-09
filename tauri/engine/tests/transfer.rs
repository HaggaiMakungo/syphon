use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use syphon_engine::testserver::{expected_sha256, start, Behavior};
use syphon_engine::{transfer, Block, Checkpoint, DownloadError, Failure, Options, Sink};
use tokio_util::sync::CancellationToken;

const MB: u64 = 1024 * 1024;

fn fast() -> Options {
    Options { retry_base_delay: Duration::from_millis(20), retry_max_delay: Duration::from_millis(100), segmentation_threshold: MB, ..Options::default() }
}

fn part(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("syphon-transfer-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join(".a.part")
}

fn segment_path(part: &Path, index: u32) -> PathBuf {
    PathBuf::from(format!("{}.{index}", part.display()))
}

/// Every committed byte must already be in the file, covered by blocks whose hashes match.
fn assert_backed(path: &Path, committed: u64, blocks: &[Block]) {
    let bytes = std::fs::read(path).unwrap_or_default();
    assert!(bytes.len() as u64 >= committed, "{path:?}: {} on disk, {committed} committed", bytes.len());
    let mut position = 0u64;
    for b in blocks {
        assert_eq!(b.offset, position);
        assert!(b.length > 0 && b.length <= 2 * 1024 * 1024);
        let end = position + u64::from(b.length);
        assert_eq!(hex::encode(Sha256::digest(&bytes[position as usize..end as usize])), b.sha256);
        position = end;
    }
    assert_eq!(position, committed);
}

struct Recorder {
    part: PathBuf,
    last: Mutex<Checkpoint>,
    commits: AtomicU64,
    fail_from: u64,
    cancel_after: u64,
    cancel: CancellationToken,
}

impl Recorder {
    fn new(part: &Path) -> Self {
        Self { part: part.into(), last: Mutex::default(), commits: AtomicU64::new(0), fail_from: u64::MAX, cancel_after: u64::MAX, cancel: CancellationToken::new() }
    }
}

impl Sink for Recorder {
    fn commit(&self, c: &Checkpoint) -> std::io::Result<()> {
        if self.commits.fetch_add(1, Ordering::SeqCst) >= self.fail_from {
            return Err(std::io::Error::other("database unavailable"));
        }
        if c.segments.is_empty() {
            assert_backed(&self.part, c.committed, &c.blocks);
        } else {
            assert_eq!(c.committed, c.segments.iter().map(|s| s.committed).sum::<u64>());
            for s in &c.segments {
                assert_backed(&segment_path(&self.part, s.index), s.committed, &s.blocks);
            }
        }
        *self.last.lock().unwrap() = c.clone();
        if c.committed >= self.cancel_after {
            self.cancel.cancel();
        }
        Ok(())
    }
    fn progress(&self, _received: u64, _connections: u32) {}
}

async fn run(url: &str, part: &Path, from: Checkpoint, opts: &Options, sink: &Arc<Recorder>) -> Result<Checkpoint, DownloadError> {
    transfer(url, part, from, opts, sink.clone(), sink.cancel.clone()).await
}

fn joined(part: &Path, c: &Checkpoint) -> Vec<u8> {
    if c.segments.is_empty() {
        return std::fs::read(part).unwrap();
    }
    let mut ordered = c.segments.clone();
    ordered.sort_by_key(|s| s.start);
    ordered.iter().flat_map(|s| std::fs::read(segment_path(part, s.index)).unwrap()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_commit_is_backed_by_flushed_bytes() {
    for (name, total, connections) in [("segments", 12 * MB + 5, 4usize), ("single", 5 * MB + 5, 1)] {
        let server = start(Behavior::new(total), 0).await;
        let part = part(name);
        let sink = Arc::new(Recorder::new(&part));
        let done = run(&server.url(), &part, Checkpoint::default(), &Options { connections, ..fast() }, &sink).await.unwrap();
        assert_eq!((done.committed, done.total), (total, Some(total)), "{name}");
        assert_eq!(done.segments.len(), if connections == 1 { 0 } else { 4 }, "{name}");
        assert_eq!(done.etag.as_deref(), Some("\"v1\""));
        assert_eq!(*sink.last.lock().unwrap(), done, "{name}: the last commit is the returned checkpoint");
        assert_eq!(hex::encode(Sha256::digest(joined(&part, &done))), expected_sha256(total), "{name}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_returns_after_a_final_commit_and_resume_refetches_nothing() {
    for (name, connections) in [("cancel-segments", 4usize), ("cancel-single", 1)] {
        let total = 24 * MB;
        let server = start(Behavior::new(total), 0).await;
        let part = part(name);
        let opts = Options { connections, ..fast() };
        let mut first = Recorder::new(&part);
        first.cancel_after = 4 * MB;
        let first = Arc::new(first);
        let error = run(&server.url(), &part, Checkpoint::default(), &opts, &first).await.unwrap_err();
        assert_eq!(error.failure, Failure::Cancelled, "{name}");
        let saved = first.last.lock().unwrap().clone();
        assert!(saved.committed >= 4 * MB && saved.committed < total, "{name}: {}", saved.committed);
        // Everything written was committed: no unrecorded tail.
        assert_eq!(joined(&part, &saved).len() as u64, saved.committed, "{name}");

        tokio::time::sleep(Duration::from_millis(500)).await; // let the server finish writing to the dropped client
        let before = server.served.load(Ordering::SeqCst);
        let second = Arc::new(Recorder::new(&part));
        let done = run(&server.url(), &part, saved.clone(), &opts, &second).await.unwrap();
        assert_eq!(server.served.load(Ordering::SeqCst) - before, total - saved.committed, "{name}");
        assert_eq!(hex::encode(Sha256::digest(joined(&part, &done))), expected_sha256(total), "{name}");
    }
}

async fn partial(name: &str) -> (syphon_engine::testserver::Server, PathBuf, Checkpoint) {
    let server = start(Behavior::new(8 * MB), 0).await;
    let part = part(name);
    let mut sink = Recorder::new(&part);
    sink.cancel_after = MB;
    let sink = Arc::new(sink);
    let _ = run(&server.url(), &part, Checkpoint::default(), &Options { connections: 1, ..fast() }, &sink).await;
    let saved = sink.last.lock().unwrap().clone();
    assert!(saved.committed >= MB);
    (server, part, saved)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_with_changed_etag_is_server_changed() {
    let (server, part, mut saved) = partial("changed").await;
    saved.etag = Some("\"older\"".into());
    let error = run(&server.url(), &part, saved, &fast(), &Arc::new(Recorder::new(&part))).await.unwrap_err();
    assert_eq!(error.failure, Failure::ServerChanged);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_without_strong_etag_is_a_restart_error() {
    let (server, part, mut saved) = partial("no-etag").await;
    saved.etag = None;
    let error = run(&server.url(), &part, saved, &fast(), &Arc::new(Recorder::new(&part))).await.unwrap_err();
    assert_eq!(error.failure, Failure::ServerChanged);
    assert_eq!(error.message, "This server did not provide a strong file identity and size. Restart required.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_over_a_changed_part_file_is_refused() {
    let (server, part, saved) = partial("tampered").await;
    std::fs::OpenOptions::new().write(true).open(&part).unwrap().set_len(saved.committed - 1).unwrap();
    let error = run(&server.url(), &part, saved, &fast(), &Arc::new(Recorder::new(&part))).await.unwrap_err();
    assert_eq!(error.message, "The partial file changed. Restart required.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sink_error_stops_the_transfer() {
    for (name, connections) in [("sink-segments", 4usize), ("sink-single", 1)] {
        let total = 16 * MB;
        let server = start(Behavior::new(total), 0).await;
        let part = part(name);
        let mut sink = Recorder::new(&part);
        sink.fail_from = 2;
        let sink = Arc::new(sink);
        let error = run(&server.url(), &part, Checkpoint::default(), &Options { connections, ..fast() }, &sink).await.unwrap_err();
        assert_eq!(error.failure, Failure::FileSystem, "{name}");
        assert!(joined_len(&part) < total, "{name}: kept downloading after the database failed");
    }
}

fn joined_len(part: &Path) -> u64 {
    std::fs::read_dir(part.parent().unwrap()).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_servers_sha256_header_is_captured() {
    // base64 of 32 bytes of 0xAB, in the structured-field form and the legacy one.
    let encoded = "q6urq6urq6urq6urq6urq6urq6urq6urq6urq6urq6s=";
    let expected = "ab".repeat(32);
    for (name, header, connections, wanted) in [
        ("digest-segments", format!("sha-512=:AAAA:, sha-256=:{encoded}:"), 4usize, Some(expected.clone())),
        ("digest-single", format!("SHA-256={encoded}"), 1, Some(expected.clone())),
        ("digest-short", "sha-256=:AAAA:".to_string(), 1, None),
    ] {
        let mut behavior = Behavior::new(2 * MB);
        behavior.repr_digest = Some(header);
        let server = start(behavior, 0).await;
        let part = part(name);
        let sink = Arc::new(Recorder::new(&part));
        let done = run(&server.url(), &part, Checkpoint::default(), &Options { connections, ..fast() }, &sink).await.unwrap();
        assert_eq!(done.server_sha256, wanted, "{name}");
    }
}
