use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use syphon_engine::testserver::{expected_sha256, start, Behavior, Server};
use syphon_engine::{transfer, Checkpoint, Cookie, DownloadError, Failure, Options, RequestContext, ResponseInfo, Sink};
use tokio_util::sync::CancellationToken;

const MB: u64 = 1024 * 1024;

fn part(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("syphon-transfer-ctx-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join(".a.part")
}

#[derive(Default)]
struct Seen {
    responses: Mutex<Vec<ResponseInfo>>,
    refuse: bool,
}
impl Sink for Seen {
    fn commit(&self, _: &Checkpoint) -> std::io::Result<()> {
        Ok(())
    }
    fn progress(&self, _: u64, _: u32) {}
    fn response(&self, info: &ResponseInfo) -> Result<(), DownloadError> {
        self.responses.lock().unwrap().push(info.clone());
        if self.refuse {
            return Err(DownloadError::new(Failure::UnexpectedResponse, "not a file"));
        }
        Ok(())
    }
}

fn cookie(name: &str, value: &str, path: &str) -> Cookie {
    Cookie { name: name.into(), value: value.into(), domain: "127.0.0.1".into(), path: path.into(), secure: false, host_only: true, expires: None }
}

fn signed_in(url: &str) -> Arc<RequestContext> {
    let referrer = url.replace("file.bin", "page?q=1#frag");
    Arc::new(RequestContext { url: url.into(), referrer: Some(referrer), user_agent: Some("Browser/9".into()), cookies: vec![cookie("session", "topsecret", "/")] })
}

fn options(context: Option<Arc<RequestContext>>, connections: usize) -> Options {
    Options { context, connections, segmentation_threshold: MB, retry_base_delay: Duration::from_millis(20), max_retries: 1, ..Options::default() }
}

async fn run(url: &str, part: &Path, opts: &Options, sink: Arc<Seen>) -> Result<Checkpoint, DownloadError> {
    transfer(url, part, Checkpoint::default(), opts, sink, CancellationToken::new()).await
}

async fn serve(total: u64, change: impl FnOnce(&mut Behavior)) -> Server {
    let mut behavior = Behavior::new(total);
    change(&mut behavior);
    start(behavior, 0).await
}

fn heads(server: &Server) -> Vec<String> {
    server.heads.lock().unwrap().iter().map(|h| h.to_lowercase()).collect()
}

fn hash(path: &Path) -> String {
    hex::encode(Sha256::digest(std::fs::read(path).unwrap()))
}

#[test]
fn cookies_follow_path_scheme_expiry_and_origin() {
    let mut secure = cookie("secure", "s", "/");
    secure.secure = true;
    let mut expired = cookie("old", "o", "/");
    expired.expires = Some(1.0);
    let mut later = cookie("later", "l", "/");
    later.expires = Some(4e9);
    let context = RequestContext {
        url: "http://127.0.0.1/docs/a".into(),
        referrer: None,
        user_agent: None,
        cookies: vec![cookie("root", "r", "/"), secure, expired, later, cookie("docs", "d", "/docs"), cookie("slash", "x", "/docs/"), cookie("doc", "n", "/doc")],
    };
    let header = |target: &str| context.cookie_header(&target.parse().unwrap());
    assert_eq!(header("http://127.0.0.1/docs/a"), "slash=x; docs=d; root=r; later=l");
    assert_eq!(header("http://127.0.0.1/docsx"), "root=r; later=l");
    // Another port, host or scheme is another origin.
    assert_eq!(header("http://127.0.0.1:81/docs/a"), "");
    assert_eq!(header("http://localhost/docs/a"), "");
    assert_eq!(header("https://127.0.0.1/docs/a"), "");
    let https = RequestContext { url: "https://127.0.0.1/".into(), ..context.clone() };
    assert_eq!(https.cookie_header(&"https://127.0.0.1/".parse().unwrap()), "root=r; secure=s; later=l");
}

#[test]
fn debug_output_holds_no_sign_in_values() {
    let context = signed_in("http://127.0.0.1/private-link/file.bin");
    let text = format!("{context:?} {:?}", options(Some(context.clone()), 1));
    for secret in ["topsecret", "private-link", "Browser/9"] {
        assert!(!text.contains(secret), "{text}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_request_to_the_site_carries_the_sign_in() {
    let server = serve(4 * MB, |_| {}).await;
    let part = part("site");
    run(&server.url(), &part, &options(Some(signed_in(&server.url())), 4), Arc::default()).await.unwrap();
    assert_eq!(hash(&part), expected_sha256(4 * MB));
    let heads = heads(&server);
    assert!(heads.len() >= 5, "a probe and four segments, got {}", heads.len());
    let referrer = format!("referer: http://{}/page?q=1\r\n", server.addr);
    for head in heads {
        assert!(head.contains("cookie: session=topsecret\r\n"), "{head}");
        assert!(head.contains("user-agent: browser/9\r\n"), "{head}");
        assert!(head.contains(&referrer), "{head}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redirect_to_another_origin_gets_none_of_it() {
    let target = serve(4 * MB, |_| {}).await;
    let location = target.url();
    let site = serve(0, |b| b.redirect = Some(location)).await;
    let part = part("redirect");
    let sink = Arc::new(Seen::default());
    let done = run(&site.url(), &part, &options(Some(signed_in(&site.url())), 4), sink.clone()).await.unwrap();
    assert_eq!(hash(&part), expected_sha256(4 * MB));
    assert_eq!(done.effective_url.as_deref(), Some(target.url().as_str()));
    assert_eq!(sink.responses.lock().unwrap()[0].url, target.url());
    assert!(heads(&site)[0].contains("cookie: session=topsecret"));
    for head in heads(&target) {
        assert!(!head.contains("cookie:") && !head.contains("referer:") && !head.contains("browser/9"), "{head}");
        assert!(head.contains("user-agent: syphon/0.1\r\n"), "{head}");
        assert!(head.contains("range: bytes="), "{head}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_eleventh_redirect_is_refused() {
    let server = serve(0, |b| b.redirect = Some("/again".into())).await;
    let error = run(&server.url(), &part("loop"), &options(None, 4), Arc::default()).await.unwrap_err();
    assert_eq!(error.message, "The server returned an invalid or excessive redirect chain.");
    assert_eq!(server.requests.load(std::sync::atomic::Ordering::SeqCst), 11);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_response_is_reported_before_its_bytes_and_can_be_refused() {
    for (name, ranges, connections) in [("split", true, 4), ("one", true, 1), ("stream", false, 4)] {
        let server = serve(4 * MB, |b| {
            b.ranges = ranges;
            b.disposition = Some("attachment; filename=\"é.bin\"".into());
            b.content_type = Some("text/html; charset=utf-8".into());
        })
        .await;
        let part = part(name);
        let sink = Arc::new(Seen { refuse: true, ..Seen::default() });
        let error = run(&server.url(), &part, &options(None, connections), sink.clone()).await.unwrap_err();
        assert_eq!(error.message, "not a file", "{name}");
        assert_eq!(std::fs::metadata(&part).map_or(0, |m| m.len()), 0, "{name}");
        let seen = sink.responses.lock().unwrap();
        assert_eq!(seen[0].disposition.as_deref(), Some("attachment; filename=\"é.bin\""), "{name}");
        assert_eq!(seen[0].content_type.as_deref(), Some("text/html; charset=utf-8"), "{name}");
        assert_eq!(seen[0].url, server.url(), "{name}");
    }
}
