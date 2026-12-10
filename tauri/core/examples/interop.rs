// Driver for ci/interop.ps1 and ci/handoff.ps1: one coordinator action per run, reported on stdout.
//   download <store> <url> <file> [connections] | resume <store> | open <store> | hold <store>
//   serve <store> <pipe> <downloads> | site <folder> <port>
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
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
