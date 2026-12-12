#![cfg(windows)]
use serde_json::json;
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};
use syphon_coordinator::media::Lookup;
use syphon_coordinator::*;
use syphon_host::transport::{connect, Conn};
use syphon_host::{read_frame, write_frame, BrowserReply, BrowserRequest};
use uuid::Uuid;

/// Takes `0` to answer the confirm sheet, with no.
struct Slow(Duration);
impl Desktop for Slow {
    fn activate(&self) {}
    fn duplicate(&self, _: DuplicateOffer) -> BoxFuture<'_, Resolution> {
        Box::pin(async { Resolution::SaveNumbered })
    }
    fn confirm(&self, _: Offer) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            tokio::time::sleep(self.0).await;
            false
        })
    }
}

async fn receiver(confirm_takes: Duration) -> Arc<Receiver> {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("pipe-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let coordinator = Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap();
    Arc::new(Receiver::new(Ok(coordinator), dir.join("in"), Arc::new(Slow(confirm_takes))))
}

fn name() -> String {
    format!("Syphon.Test.{}", Uuid::new_v4().simple())
}

/// Connects as the native host does, which also checks who owns the other end.
async fn client(name: &str) -> Conn {
    let name = name.to_string();
    let this = std::env::current_exe().unwrap().to_string_lossy().into_owned();
    tokio::task::spawn_blocking(move || connect(&name, Instant::now() + Duration::from_secs(5), &this).unwrap()).await.unwrap()
}

/// Sends bytes and returns what came back before the server closed.
async fn exchange(mut pipe: Conn, bytes: Vec<u8>) -> Option<BrowserReply> {
    tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || {
            pipe.write_all(&bytes).unwrap();
            read_frame(&mut pipe).ok()
        }),
    )
    .await
    .expect("the server neither answered nor closed")
    .unwrap()
}

fn framed(message: serde_json::Value) -> Vec<u8> {
    let request: BrowserRequest = serde_json::from_value(message).unwrap();
    let mut bytes = Vec::new();
    write_frame(&mut bytes, &request).unwrap();
    bytes
}

async fn ping(name: &str) -> String {
    let id = Uuid::new_v4();
    let reply = exchange(client(name).await, framed(json!({ "version": 1, "action": "ping", "requestId": id }))).await.unwrap();
    assert_eq!(reply.request_id, id);
    reply.status
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_are_answered_one_connection_each() {
    let name = name();
    let server = serve(&name, receiver(Duration::ZERO).await).unwrap();
    for _ in 0..6 {
        assert_eq!(ping(&name).await, "ready");
    }
    server.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_has_one_owner() {
    let name = name();
    let first = serve(&name, receiver(Duration::ZERO).await).unwrap();
    assert!(serve(&name, receiver(Duration::ZERO).await).is_err());
    assert_eq!(ping(&name).await, "ready");
    first.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn silent_clients_are_dropped_to_make_room() {
    let name = name();
    let server = serve_within(&name, receiver(Duration::ZERO).await, Duration::from_millis(500)).unwrap();
    let mut idle = Vec::new();
    for _ in 0..4 {
        idle.push(client(&name).await);
    }
    assert_eq!(ping(&name).await, "ready");
    server.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bad_frame_closes_the_connection_and_nothing_else() {
    let name = name();
    let server = serve_within(&name, receiver(Duration::ZERO).await, Duration::from_millis(500)).unwrap();
    let oversize = 20000u32.to_le_bytes().to_vec();
    let truncated = [10u32.to_le_bytes().to_vec(), b"abc".to_vec()].concat();
    let not_json = [3u32.to_le_bytes().to_vec(), b"abc".to_vec()].concat();
    for bytes in [oversize, truncated, not_json, vec![0, 0, 0, 0]] {
        assert!(exchange(client(&name).await, bytes).await.is_none());
        assert_eq!(ping(&name).await, "ready");
    }
    server.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_with_options_waits_longer_for_the_person() {
    let name = name();
    let server = serve_within(&name, receiver(Duration::from_millis(900)).await, Duration::from_millis(300)).unwrap();
    let message = json!({ "version": 1, "action": "download", "requestId": Uuid::new_v4(), "url": "http://127.0.0.1:9/a", "showOptions": true });
    assert_eq!(exchange(client(&name).await, framed(message)).await.unwrap().status, "cancelled");
    server.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn close_does_not_wait_for_an_idle_client() {
    let name = name();
    let server = serve(&name, receiver(Duration::ZERO).await).unwrap();
    let idle = client(&name).await;
    assert_eq!(ping(&name).await, "ready");
    tokio::time::timeout(Duration::from_secs(2), server.close()).await.unwrap();
    drop(idle);
}

#[test]
fn the_app_has_its_own_pipe_beside_the_current_one() {
    let current = syphon_host::transport::default_pipe_name().unwrap();
    assert!(current.starts_with("Syphon.Browser."));
    assert_eq!(default_pipe_name().unwrap(), format!("{current}.Rust"));
    // The native host reaches the app with no pipe name in its settings: both must mean the same pipe.
    assert_eq!(syphon_host::transport::rust_pipe_name().unwrap(), default_pipe_name().unwrap());
}

/// `media-inspect` has its own 45 seconds, whatever the ordinary wait is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_media_inspection_is_given_time() {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("pipe-tools-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["yt-dlp.exe", "node.exe"] {
        std::fs::copy(env!("CARGO_BIN_EXE_fake-media-tool"), dir.join(name)).unwrap();
    }
    let info = json!({ "title": "Slow", "duration": 10, "formats": [{ "format_id": "18", "vcodec": "avc1", "acodec": "mp4a", "ext": "mp4", "height": 360, "width": 640 }] });
    std::fs::write(dir.join("fake.json"), json!({ "stdout": info.to_string(), "sleep_ms": 1500 }).to_string()).unwrap();
    let coordinator = Coordinator::open(&dir.join("store"), TransferOptions::default()).await.unwrap();
    coordinator.use_media_tools(Lookup { directory: Some(dir.clone()), ..Lookup::from_environment() });
    let receiver = Arc::new(Receiver::new(Ok(coordinator), dir.join("in"), Arc::new(Slow(Duration::ZERO))));
    let name = name();
    let server = serve_within(&name, receiver, Duration::from_millis(300)).unwrap();
    let message = json!({ "version": 1, "action": "media-inspect", "requestId": Uuid::new_v4(), "url": "https://youtu.be/dQw4w9WgXcQ" });
    assert_eq!(exchange(client(&name).await, framed(message)).await.unwrap().status, "ready");
    server.close().await;
}
