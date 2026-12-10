use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use syphon_engine::{download, Options};
use tokio_util::sync::CancellationToken;

// syphon-dl <url> <destination> [connections]
#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("Usage: syphon-dl <http-or-https-url> <destination-file> [connections]");
        std::process::exit(2);
    }
    let mut opts = Options::default();
    if let Some(n) = args.get(2).and_then(|a| a.parse().ok()) {
        opts.connections = n;
    }
    let cancel = CancellationToken::new();
    let c = cancel.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        c.cancel();
    });
    let started = Instant::now();
    let progress = Arc::new(|p: syphon_engine::Progress| {
        if let Some(t) = p.total {
            eprint!("\r{:>5.1}%  {} / {} bytes", p.received as f64 * 100.0 / t.max(1) as f64, p.received, t);
        }
    });
    match download(&args[0], &PathBuf::from(&args[1]), &opts, cancel, progress).await {
        Ok(o) => {
            eprintln!();
            println!("Saved: {}", o.path.display());
            println!("Bytes: {}", o.bytes);
            println!("SHA-256: {}", o.sha256);
            println!("Connections: {}  Resumed: {} bytes  Time: {:.2}s", o.connections, o.resumed_bytes, started.elapsed().as_secs_f64());
        }
        Err(e) => {
            eprintln!("\n{e}");
            std::process::exit(if matches!(e.failure, syphon_engine::Failure::Cancelled) { 130 } else { 1 });
        }
    }
}
