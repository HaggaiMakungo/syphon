// testserver <megabytes> [port] [ranges|noranges] [delay-ms]: serves /file.bin with ranges and a strong ETag.
#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mb: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(100);
    let port: u16 = args.next().and_then(|a| a.parse().ok()).unwrap_or(8765);
    let total = mb * 1024 * 1024;
    let mut behavior = syphon_engine::testserver::Behavior::new(total);
    behavior.ranges = args.next().as_deref() != Some("noranges");
    // Throttle: a pause between 64 KiB chunks, per connection.
    behavior.chunk_delay = args.next().and_then(|a| a.parse().ok()).map(std::time::Duration::from_millis);
    let server = syphon_engine::testserver::start(behavior, port).await;
    println!("serving {} MB at {} sha256={}", mb, server.url(), syphon_engine::testserver::expected_sha256(total));
    std::future::pending::<()>().await;
}
