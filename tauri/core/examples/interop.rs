// Driver for ci/interop.ps1 and ci/handoff.ps1: one coordinator action per run, reported on stdout.
//   download <store> <url> <file> [connections] | resume <store> | open <store> | hold <store>
//   serve <store> <pipe> <downloads> | site <folder> <port>
//   collection <folder> <port> | groups <store>
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use syphon_coordinator::media::{inspect_playlist, Lookup};
use syphon_coordinator::{MusicMatch, Spotify};
use tokio_util::sync::CancellationToken;
use url::Url;
use syphon_coordinator::{BoxFuture, Coordinator, Desktop, DuplicateOffer, Offer, Receiver, Resolution, State, TransferOptions};
#[cfg(windows)]
use syphon_coordinator::serve;
use uuid::Uuid;

/// There is no window here to ask.
struct Declines;
impl Desktop for Declines {
    fn activate(&self) {}
    fn duplicate(&self, _: DuplicateOffer) -> BoxFuture<'_, Resolution> {
        Box::pin(async { Resolution::SaveNumbered })
    }
    fn confirm(&self, _: Offer) -> BoxFuture<'_, bool> {
        Box::pin(async { false })
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (command, store) = (args[0].as_str(), Path::new(&args[1]));
    // Serves a folder until killed; there is no store to open.
    if command == "site" {
        let port = args[2].parse().expect("port");
        let _server = syphon_engine::testserver::start(syphon_engine::testserver::Behavior::folder(store.to_path_buf()), port).await;
        println!("serving");
        return std::future::pending().await;
    }
    if command == "collection" {
        return collection(store, args[2].parse().expect("port")).await;
    }
    let mut options = TransferOptions::default();
    if let Some(connections) = args.get(4).and_then(|c| c.parse().ok()) {
        options.maximum_connections_per_file = connections;
    }
    let coordinator = match Coordinator::open(store, options).await {
        Ok(coordinator) => coordinator,
        Err(error) => {
            println!("refused {error}");
            std::process::exit(2);
        }
    };
    match command {
        "download" => {
            let task = coordinator.add(&args[2], Path::new(&args[3]), false).expect("add");
            coordinator.resume(task.id).expect("resume");
            follow(&coordinator, task.id).await;
        }
        "resume" => {
            let task = coordinator.tasks().remove(0);
            coordinator.resume(task.id).expect("resume");
            follow(&coordinator, task.id).await;
        }
        // Answers browser requests until killed.
        #[cfg(windows)]
        "serve" => {
            let receiver = Receiver::new(Ok(coordinator.clone()), args[3].clone().into(), Arc::new(Declines));
            let _server = serve(&args[2], Arc::new(receiver)).expect("serve");
            println!("serving");
            std::future::pending::<()>().await;
        }
        "hold" => {
            println!("open");
            std::future::pending::<()>().await;
        }
        // Each task's place in its playlist or album, for comparing across engines.
        "groups" => {
            for task in coordinator.tasks() {
                let group = serde_json::json!([task.destination, task.youtube_playlist, task.spotify_collection, task.spotify_track]);
                println!("group {group}");
            }
            println!("open");
        }
        _ => println!("open"),
    }
    coordinator.close().await;
}

/// Prints committed bytes until the download settles.
async fn follow(coordinator: &Coordinator, id: Uuid) {
    loop {
        let task = coordinator.get(id).expect("task");
        println!("committed {}", task.committed);
        if matches!(task.state, State::Completed | State::Failed | State::Paused | State::Cancelled) {
            println!("finished {:?} {}", task.state, task.message);
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A two-video playlist and a one-track Spotify album, both downloaded to the end. yt-dlp is
/// whatever `SYPHON_MEDIA_DIRECTORY` holds; Spotify and its artwork are the site on `port`.
async fn collection(folder: &Path, port: u16) {
    let site = Url::parse(&format!("http://127.0.0.1:{port}/")).expect("site");
    let coordinator = Coordinator::open(&folder.join("store"), TransferOptions::default()).await.expect("store");
    coordinator.use_spotify(Spotify::local(site.clone(), site.clone()));
    let (cancel, root) = (CancellationToken::new(), folder.join("downloads"));

    let link = Url::parse("https://www.youtube.com/playlist?list=PL1").expect("link");
    let playlist = inspect_playlist(&Lookup::from_environment(), &link, &cancel).await.expect("playlist");
    let mut queued = coordinator.queue_playlist(&playlist, &playlist.videos, &root, "mp3", true).expect("queue playlist");

    let link = "https://open.spotify.com/album/2222222222222222222222";
    let album = Spotify::local(site.clone(), site).read_album(link, &cancel).await.expect("album");
    let first = &album.tracks[0];
    let track = serde_json::from_value(serde_json::json!({ "Title": first.title, "Artist": first.artist, "DurationMs": first.duration_ms,
        "Artwork": album.artwork, "Album": album.title, "SpotifyUrl": first.url }))
    .expect("track");
    let video = Url::parse("https://www.youtube.com/watch?v=abcdefghijk").expect("video");
    let matched = MusicMatch { track, video, video_title: "Upload".into(), video_seconds: first.duration_ms as f64 / 1000.0 };
    queued.extend(coordinator.queue_spotify_collection(&album, &[matched], &[], link, &root, "mp3", true).expect("queue album"));

    for task in queued {
        coordinator.wait_idle(task.id).await;
        let task = coordinator.get(task.id).expect("task");
        println!("finished {:?} {} {}", task.state, task.destination.display(), task.message);
    }
    coordinator.close().await;
    println!("done");
}
