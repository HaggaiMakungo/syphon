// Driver for ci/interop.ps1: one coordinator action per run, reported on stdout.
//   download <store> <url> <file> [connections] | resume <store> | open <store> | hold <store>
use std::path::Path;
use std::time::Duration;
use syphon_coordinator::{Coordinator, State, TransferOptions};
use uuid::Uuid;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (command, store) = (args[0].as_str(), Path::new(&args[1]));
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
