//! Header previews for the browser's offer, and the category folders.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use syphon_coordinator::*;
use syphon_engine::testserver::{start, Behavior, Server};
use tokio_util::sync::CancellationToken;
use url::Url;
use uuid::Uuid;

const SERVER: &str = "Server preview; actual filename, size and resume support are checked when downloading.";
const LATER: &str = "Media details will be resolved when downloading.";
const UNAVAILABLE: &str = "Preview unavailable. You can still queue this link.";

async fn serve(change: impl FnOnce(&mut Behavior)) -> Server {
    let mut behavior = Behavior::new(5000);
    change(&mut behavior);
    start(behavior, 0).await
}

async fn preview(link: &str) -> Result<Preview, String> {
    read_preview(&Url::parse(link).unwrap(), CancellationToken::new()).await
}

fn shows(preview: &Preview) -> (&str, Option<u64>, &str) {
    (&preview.filename, preview.bytes, &preview.message)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_served_file_shows_the_servers_name_and_size_from_headers_alone() {
    let server = serve(|b| b.disposition = Some("attachment; filename=\"..\\a?b.zip\"".into())).await;
    assert_eq!(shows(&preview(&server.url()).await.unwrap()), ("a_b.zip", Some(5000), SERVER));
    let heads = server.heads.lock().unwrap().clone();
    assert!(heads.len() == 1 && heads[0].starts_with("HEAD ") && !heads[0].to_lowercase().contains("cookie"), "{heads:?}");
    assert_eq!(server.served.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn media_links_make_no_request() {
    let server = serve(|_| {}).await;
    let manifest = format!("http://{}/talk.m3u8", server.addr);
    assert_eq!(shows(&preview(&manifest).await.unwrap()), ("talk.mp4", None, LATER));
    assert_eq!(preview("https://www.youtube.com/watch?v=abcdefghijk").await.unwrap().message, LATER);
    assert_eq!(server.requests.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_refuses_or_stalls_leaves_the_link_queueable() {
    let missing = serve(|b| b.status = Some(404)).await;
    assert_eq!(shows(&preview(&missing.url()).await.unwrap()), ("file.bin", None, UNAVAILABLE));

    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let link = format!("http://{}/slow.bin", silent.local_addr().unwrap());
    let started = Instant::now();
    assert_eq!(shows(&preview(&link).await.unwrap()), ("slow.bin", None, UNAVAILABLE));
    assert!((Duration::from_secs(3)..Duration::from_secs(6)).contains(&started.elapsed()), "{:?}", started.elapsed());

    let stopped = CancellationToken::new();
    stopped.cancel();
    assert!(read_preview(&Url::parse(&link).unwrap(), stopped).await.is_err());
    assert_eq!(preview("http://user@127.0.0.1/x").await.unwrap_err(), "Use a link without embedded credentials.");
}

#[test]
fn files_are_sorted_by_what_they_are() {
    let names = ["a.mkv", "a.flac", "a.PNG", "a.pdf", "a.msi", "a.tgz", "a.xyz"];
    assert_eq!(names.map(|n| category(n, None)), CATEGORIES.map(|c| c));
    assert_eq!(CATEGORIES, ["Videos", "Music", "Images", "Documents", "Programs", "Compressed", "Misc"]);
    assert_eq!(category("a.mp4", Some("MP3")), "Music");
    assert_eq!(category("noextension", None), "Misc");
    let root: PathBuf = std::env::temp_dir().join("syphon-core-tests").join(format!("categories-{}", Uuid::new_v4().simple()));
    ensure_category_folders(&root).unwrap();
    assert!(CATEGORIES.iter().all(|c| root.join(c).is_dir()));
    fs::remove_dir_all(root).unwrap();
}
