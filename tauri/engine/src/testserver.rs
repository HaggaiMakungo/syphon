//! Minimal HTTP/1.1 test server with deterministic content and injectable faults.
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone)]
pub struct Behavior {
    pub total: u64,
    pub ranges: bool,
    pub etag: Option<String>,
    /// Append the request number to the ETag so each response disagrees with the last.
    pub etag_changes: bool,
    /// Drop the connection after this many body bytes, for the first `cut_times` ranged requests past byte 0.
    pub cut_after: Option<u64>,
    pub cut_times: u64,
    /// Answer the first N ranged requests past byte 0 with 503.
    pub fail_503: u64,
    pub retry_after: Option<u64>,
    /// Sent as the `Repr-Digest` header.
    pub repr_digest: Option<String>,
    /// Pause between 64 KiB body chunks, to keep a transfer in flight.
    pub chunk_delay: Option<std::time::Duration>,
    /// Answer every request with this status and no body.
    pub status: Option<u16>,
    /// Answer the first N requests of any kind with 503.
    pub busy: u64,
    /// Refuse with 503 while this many bodies are already being sent.
    pub max_live: Option<u64>,
    /// Ranges starting at this offset pause this long between chunks.
    pub slow_range: Option<(u64, std::time::Duration)>,
    /// Answer every request with a 302 to this location.
    pub redirect: Option<String>,
    /// Sent as the `Content-Disposition` header.
    pub disposition: Option<String>,
    pub content_type: Option<String>,
    /// Serve the files of this folder by path, with ranges, in place of the made-up content.
    pub folder: Option<std::path::PathBuf>,
    /// Send the whole file with no length, ending it by closing.
    pub no_length: bool,
    /// Stop the first such body after this many bytes.
    pub cut_full: Option<u64>,
    /// Leave every one-byte range request after the first unanswered for ten seconds.
    pub hang_later_probes: bool,
    /// Make a different file of the same length.
    pub salt: u8,
}
impl Behavior {
    pub fn new(total: u64) -> Self {
        Self { total, ranges: true, etag: Some("\"v1\"".into()), etag_changes: false, cut_after: None, cut_times: 0, fail_503: 0, retry_after: None, repr_digest: None, chunk_delay: None, status: None, max_live: None, slow_range: None, busy: 0, redirect: None, disposition: None, content_type: None, folder: None, no_length: false, cut_full: None, hang_later_probes: false, salt: 0 }
    }

    pub fn folder(folder: std::path::PathBuf) -> Self {
        Self { folder: Some(folder), ..Self::new(0) }
    }
}

pub struct Server {
    pub addr: std::net::SocketAddr,
    /// Body bytes written to clients.
    pub served: Arc<AtomicU64>,
    pub requests: Arc<AtomicU64>,
    /// The request line and headers of every request.
    pub heads: Arc<Mutex<Vec<String>>>,
    /// Bodies being sent now, the most at once, and requests refused by `max_live`.
    pub live: Arc<AtomicU64>,
    pub peak: Arc<AtomicU64>,
    pub refused: Arc<AtomicU64>,
}
impl Server {
    pub fn url(&self) -> String {
        format!("http://{}/file.bin", self.addr)
    }
}

#[inline]
pub fn byte_at(i: u64) -> u8 {
    (i.wrapping_mul(31).wrapping_add(7) % 251) as u8
}

pub fn expected_sha256(total: u64) -> String {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut i = 0;
    while i < total {
        let n = (total - i).min(buf.len() as u64) as usize;
        for (k, b) in buf[..n].iter_mut().enumerate() {
            *b = byte_at(i + k as u64);
        }
        hasher.update(&buf[..n]);
        i += n as u64;
    }
    hex::encode(hasher.finalize())
}

pub async fn start(behavior: Behavior, port: u16) -> Server {
    let listener = TcpListener::bind((std::env::var("SYPHON_TEST_BIND").unwrap_or_else(|_| "127.0.0.1".into()).as_str(), port)).await.expect("bind");
    let addr = listener.local_addr().unwrap();
    let served = Arc::new(AtomicU64::new(0));
    let requests = Arc::new(AtomicU64::new(0));
    let cuts = Arc::new(Mutex::new(0u64));
    let fails = Arc::new(Mutex::new(0u64));
    let load = Load::default();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let (s, r, l, h) = (served.clone(), requests.clone(), load.clone(), heads.clone());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { return };
            let (b, s, r, cuts, fails, l) = (behavior.clone(), s.clone(), r.clone(), cuts.clone(), fails.clone(), l.clone());
            let h = h.clone();
            tokio::spawn(async move {
                let _ = handle(stream, b, s, r, cuts, fails, l, h).await;
            });
        }
    });
    Server { addr, served, requests, heads, live: load.live, peak: load.peak, refused: load.refused }
}

async fn handle(mut stream: TcpStream, b: Behavior, served: Arc<AtomicU64>, requests: Arc<AtomicU64>, cuts: Arc<Mutex<u64>>, fails: Arc<Mutex<u64>>, load: Load, heads: Arc<Mutex<Vec<String>>>) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).await? == 0 {
            return Ok(());
        }
        head.push(byte[0]);
        if head.len() > 16384 {
            return Ok(());
        }
    }
    let n = requests.fetch_add(1, Ordering::SeqCst) + 1;
    let text = String::from_utf8_lossy(&head).to_string();
    heads.lock().unwrap().push(text.clone());
    let range = text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case("range").then(|| v.trim().to_string())
    });
    let parsed = range.as_deref().and_then(|r| r.strip_prefix("bytes=")).and_then(|r| {
        let (a, z) = r.split_once('-')?;
        // "bytes=N-" means everything from N, which is how the C# engine resumes.
        let z = if z.is_empty() { b.total.saturating_sub(1) } else { z.parse::<u64>().ok()? };
        Some((a.parse::<u64>().ok()?, z))
    });
    let etag = b.etag.as_ref().map(|t| if b.etag_changes { format!("{}", t.replace('"', &format!("\"r{n}-"))) } else { t.clone() });
    let etag_line = etag.map(|t| format!("ETag: {t}\r\n")).unwrap_or_default();

    if let Some(code) = b.status.or((n <= b.busy).then_some(503)) {
        stream.write_all(format!("HTTP/1.1 {code} Refused\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await?;
        return Ok(());
    }

    if let Some(location) = &b.redirect {
        stream.write_all(format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await?;
        return Ok(());
    }

    if b.hang_later_probes && n > 1 && range.as_deref() == Some("bytes=0-0") {
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        return Ok(());
    }

    if let Some(folder) = &b.folder {
        return serve_file(stream, folder, &text, range.as_deref(), b.chunk_delay, &served).await;
    }

    let (status, from, to) = match parsed {
        Some((a, z)) if b.ranges => {
            if total_invalid(a, z, b.total) {
                let msg = format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", b.total);
                stream.write_all(msg.as_bytes()).await?;
                return Ok(());
            }
            let fail = a > 0 && {
                let mut f = fails.lock().unwrap();
                if *f < b.fail_503 { *f += 1; true } else { false }
            };
            if fail {
                let ra = b.retry_after.map(|s| format!("Retry-After: {s}\r\n")).unwrap_or_default();
                let msg = format!("HTTP/1.1 503 Service Unavailable\r\n{ra}Content-Length: 0\r\nConnection: close\r\n\r\n");
                stream.write_all(msg.as_bytes()).await?;
                return Ok(());
            }
            (206, a, z)
        }
        _ => (200, 0, b.total.saturating_sub(1)),
    };
    let len = if b.total == 0 { 0 } else { to - from + 1 };
    let unsized_body = b.no_length && parsed.is_none();
    let length_line = if unsized_body { String::new() } else { format!("Content-Length: {len}\r\n") };
    let mut headers = format!("HTTP/1.1 {} {}\r\n{}{}Connection: close\r\n", status, if status == 206 { "Partial Content" } else { "OK" }, etag_line, length_line);
    if b.ranges {
        headers.push_str("Accept-Ranges: bytes\r\n");
    }
    if status == 206 {
        headers.push_str(&format!("Content-Range: bytes {from}-{to}/{}\r\n", b.total));
    }
    if let Some(digest) = &b.repr_digest {
        headers.push_str(&format!("Repr-Digest: {digest}\r\n"));
    }
    if let Some(disposition) = &b.disposition {
        headers.push_str(&format!("Content-Disposition: {disposition}\r\n"));
    }
    if let Some(content_type) = &b.content_type {
        headers.push_str(&format!("Content-Type: {content_type}\r\n"));
    }
    let now = load.live.fetch_add(1, Ordering::SeqCst) + 1;
    let sending = Sending(load.live.clone());
    if b.max_live.is_some_and(|max| now > max) {
        load.refused.fetch_add(1, Ordering::SeqCst);
        stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
        return Ok(());
    }
    load.peak.fetch_max(now, Ordering::SeqCst);
    headers.push_str("\r\n");
    stream.write_all(headers.as_bytes()).await?;
    if text.starts_with("HEAD ") {
        return stream.shutdown().await;
    }

    let cut = match (b.cut_after, parsed) {
        (Some(limit), Some((a, _))) if a > 0 => {
            let mut c = cuts.lock().unwrap();
            if *c < b.cut_times {
                *c += 1;
                Some(limit)
            } else {
                None
            }
        }
        _ => b.cut_full.filter(|_| unsized_body).filter(|_| {
            let mut c = cuts.lock().unwrap();
            let first = *c == 0;
            *c += 1;
            first
        }),
    };
    let mut sent = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    while sent < len {
        let chunk = (len - sent).min(buf.len() as u64);
        let chunk = cut.map_or(chunk, |c| chunk.min(c.saturating_sub(sent)));
        if chunk == 0 {
            return Ok(()); // drop the socket mid-body
        }
        for (k, v) in buf[..chunk as usize].iter_mut().enumerate() {
            *v = byte_at(from + sent + k as u64) ^ b.salt;
        }
        stream.write_all(&buf[..chunk as usize]).await?;
        served.fetch_add(chunk, Ordering::Relaxed);
        sent += chunk;
        let slow = b.slow_range.filter(|(at, _)| status == 206 && from == *at && len > 1).map(|(_, delay)| delay);
        // No pause after the last chunk: the client has it all, and may already be asking again.
        if let Some(delay) = slow.or(b.chunk_delay).filter(|_| sent < len) {
            tokio::time::sleep(delay).await;
        }
    }
    drop(sending);
    stream.flush().await?;
    stream.shutdown().await?;
    // Lingering close: wait for the client to finish reading so Windows never resets with unread data in flight.
    let mut sink = [0u8; 64];
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), stream.read(&mut sink)).await;
    Ok(())
}

async fn serve_file(mut stream: TcpStream, folder: &std::path::Path, head: &str, range: Option<&str>, delay: Option<std::time::Duration>, served: &AtomicU64) -> std::io::Result<()> {
    let target = head.split(' ').nth(1).unwrap_or("/");
    let name = target.split('?').next().unwrap_or_default().trim_start_matches('/');
    let safe = !name.contains("..") && !name.contains(['\\', ':']);
    let Some(content) = safe.then(|| std::fs::read(folder.join(name)).ok()).flatten() else {
        return stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
    };
    let total = content.len() as u64;
    let asked = range.and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.split_once('-')).and_then(|(a, z)| {
        let z = if z.is_empty() { total.saturating_sub(1) } else { z.parse::<u64>().ok()?.min(total.saturating_sub(1)) };
        Some((a.parse::<u64>().ok()?, z))
    });
    let asked = asked.filter(|(a, z)| *a < total && a <= z);
    let (from, to) = asked.unwrap_or((0, total.saturating_sub(1)));
    let length = if total == 0 { 0 } else { to - from + 1 };
    let kind = match name.rsplit('.').next().unwrap_or_default() {
        "m3u8" => "application/vnd.apple.mpegurl",
        "mpd" => "application/dash+xml",
        "ts" => "video/mp2t",
        "mp4" => "video/mp4",
        "vtt" => "text/vtt",
        _ => "application/octet-stream",
    };
    let status = if asked.is_some() { format!("206 Partial Content\r\nContent-Range: bytes {from}-{to}/{total}") } else { "200 OK".into() };
    stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nAccept-Ranges: bytes\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n").as_bytes()).await?;
    let body = content.get(from as usize..(from + length) as usize).unwrap_or_default();
    for (at, chunk) in body.chunks(16 * 1024).enumerate() {
        if let Some(delay) = delay.filter(|_| at > 0) {
            tokio::time::sleep(delay).await;
        }
        stream.write_all(chunk).await?;
        served.fetch_add(chunk.len() as u64, Ordering::Relaxed);
    }
    stream.shutdown().await?;
    let mut sink = [0u8; 64];
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), stream.read(&mut sink)).await;
    Ok(())
}

#[derive(Clone, Default)]
struct Load {
    live: Arc<AtomicU64>,
    peak: Arc<AtomicU64>,
    refused: Arc<AtomicU64>,
}

/// Counts a body as live until it is sent or the client goes away.
struct Sending(Arc<AtomicU64>);
impl Drop for Sending {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn total_invalid(a: u64, z: u64, total: u64) -> bool {
    a >= total || z < a || z >= total
}
