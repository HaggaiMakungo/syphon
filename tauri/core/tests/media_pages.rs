use reqwest::Url;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use syphon_coordinator::media::*;
use syphon_coordinator::{Cookie, RequestContext};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("syphon-core-tests").join(format!("pages-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

/// A folder holding a stand-in `yt-dlp` and `node`, and the lookup that finds only them.
fn fake(name: &str, script: serde_json::Value) -> (PathBuf, Lookup) {
    let dir = temp(name);
    for tool in ["yt-dlp.exe", "node.exe"] {
        std::fs::copy(env!("CARGO_BIN_EXE_fake-media-tool"), dir.join(tool)).unwrap();
    }
    std::fs::write(dir.join("fake.json"), script.to_string()).unwrap();
    let lookup = Lookup { directory: Some(dir.clone()), base: dir.clone(), fixed: Vec::new(), path: Vec::new() };
    (dir, lookup)
}

fn calls(dir: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(dir.join("calls.jsonl")).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn context() -> RequestContext {
    let cookie = |name: &str, host_only, expires| Cookie { name: name.into(), value: "secret".into(), domain: ".example.com".into(), path: "/".into(), secure: true, host_only, expires };
    RequestContext {
        url: "https://example.com/watch".into(),
        referrer: Some("https://example.com/page?token=abc#x".into()),
        user_agent: Some("Browser/1".into()),
        cookies: vec![cookie("kept", false, Some(4_000_000_000.5)), cookie("host", true, None), cookie("old", false, Some(1.0))],
    }
}

const VIDEO: &str = r#"{"title":"A video","duration":10,"formats":[
 {"format_id":"a","vcodec":"none","acodec":"mp4a","ext":"m4a","filesize":100},
 {"format_id":"v1","vcodec":"avc1","acodec":"none","ext":"mp4","height":1080,"width":1920,"tbr":4000,"filesize":1000,"format_note":"1080p"},
 {"format_id":"v2","vcodec":"avc1","acodec":"none","ext":"mp4","height":1080,"width":1920,"tbr":5000,"format_note":"1080p"},
 {"format_id":"a b","vcodec":"avc1","acodec":"none","ext":"mp4","height":720,"tbr":1},
 {"format_id":"c","vcodec":"vp9","acodec":"none","ext":"webm","height":1920,"width":3840,"tbr":9000,"format_note":"2160p"},
 {"format_id":"t","vcodec":"images","ext":"mhtml","height":90}]}"#;

#[test]
fn known_video_pages_are_told_from_files() {
    for page in ["https://youtu.be/dQw4w9WgXcQ", "https://www.facebook.com/reel/1", "https://ok.ru/video/12", "https://fb.watch/abc", "https://vimeo.com/1"] {
        assert!(is_known_video_page(&url(page)), "{page}");
    }
    for other in ["https://example.com/a.mp4", "https://www.youtube.com/api/timedtext?v=1", "https://facebook.com/somebody", "https://ok.ru/video/x", "https://vimeo.com/a.pdf", "https://vimeo.com/"] {
        assert!(!is_known_video_page(&url(other)), "{other}");
    }
    assert!(is_caption_url(&url("https://www.youtube.com/api/timedtext?v=1")));
    assert!(is_page_candidate(&url("https://example.com/talk")) && !is_page_candidate(&url("https://example.com/v.m3u8")));
    assert!(is_youtube_playlist(&url("https://www.youtube.com/playlist?list=PL1")) && !is_youtube_playlist(&url("https://youtu.be/dQw4w9WgXcQ")));
}

#[test]
fn a_youtube_link_names_one_video() {
    const ONE: &str = "Choose an individual YouTube video, Shorts or embed link. Playlists and channels are not supported.";
    let id = |link: &str| youtube_video_id(&url(link));
    for link in ["https://youtu.be/dQw4w9WgXcQ", "https://www.youtube.com/shorts/dQw4w9WgXcQ", "https://m.youtube.com/watch?v=dQw4w9WgXcQ&list=x&v=dQw4w9WgXcQ"] {
        assert_eq!(id(link).unwrap(), "dQw4w9WgXcQ", "{link}");
    }
    assert_eq!(id("https://www.youtube.com/watch?v=dQw4w9WgXcQ&v=aaaaaaaaaaa").unwrap_err(), ONE);
    assert_eq!(id("https://www.youtube.com/@channel").unwrap_err(), ONE);
    assert_eq!(id("https://example.com/watch?v=dQw4w9WgXcQ").unwrap_err(), "Choose a YouTube video link.");
    assert_eq!(canonical_url(&url("https://youtu.be/dQw4w9WgXcQ?si=1")).unwrap().as_str(), "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
    assert_eq!(canonical_url(&url("https://a:b@vimeo.com/1")).unwrap_err(), "Links with embedded credentials are not allowed.");
    assert_eq!(placeholder_stem(&url("https://youtu.be/dQw4w9WgXcQ")), "youtube-dQw4w9WgXcQ");
    // SHA-256 of the address, as the C# app names it.
    assert!(placeholder_stem(&url("https://www.facebook.com/reel/1")).starts_with("facebook-"));
    let stem = placeholder_stem(&url("https://vimeo.com/1"));
    assert!(stem.starts_with("video-") && stem.len() == 18, "{stem}");
}

#[test]
fn page_formats_are_read_as_the_c_sharp_app_reads_them() {
    let info = parse_info(VIDEO, true).unwrap();
    let seen: Vec<_> = info.qualities.iter().map(|q| (q.youtube_format.as_deref().unwrap(), q.quality_height.unwrap(), q.estimated_bytes)).collect();
    assert_eq!(seen, [("c", 2160, Some(11_250_100)), ("v2", 1080, Some(6_250_100))]);
    assert_eq!(info.available_video_formats.unwrap(), ["v1", "v2", "c"]);
    assert!(info.has_audio && info.duration == Some(10.0));
    assert_eq!(info.message, "YouTube qualities detected. Choose a quality or extract audio.");
    assert_eq!(info.title.as_deref(), Some("A video"));
    assert_eq!(info.tags.unwrap()["title"], "A video");

    let error = |json: &str, youtube| parse_info(json, youtube).unwrap_err();
    assert_eq!(error(r#"{"has_drm":true}"#, true), "This video is encrypted or protected and cannot be downloaded.");
    assert_eq!(error(r#"{"is_live":true}"#, true), "YouTube live/upcoming videos are not supported. Choose an available on-demand video.");
    assert_eq!(error(r#"{"live_status":"post_live"}"#, false), "Video page live/upcoming videos are not supported. Choose an available on-demand video.");
    assert_eq!(error(r#"{"availability":"private"}"#, true), "This video requires an account or subscription. Syphon does not import video login sessions.");
    assert_eq!(error(r#"{}"#, true), "YouTube returned no downloadable formats. Choose an individual video link.");
    assert_eq!(error(r#"{"formats":[]}"#, false), "No unprotected video formats were available.");
    assert_eq!(error(r#"{"formats":[{"format_id":"x","has_drm":true}]}"#, false), "This video is encrypted or protected and cannot be downloaded.");
    assert_eq!(error("{}\n{}", true), "This page did not resolve to a single video. Use an individual video link.");
    let plain = parse_info(r#"{"formats":[{"format_id":"source"}]}"#, false).unwrap();
    assert_eq!((plain.qualities[0].codec.as_str(), plain.qualities[0].youtube_format.as_deref()), ("unknown", Some("source")));
    let many: Vec<_> = (0..40).map(|i| serde_json::json!({ "format_id": format!("f{i}"), "vcodec": format!("c{i}"), "height": 720 })).collect();
    assert_eq!(parse_info(&serde_json::json!({ "formats": many }).to_string(), true).unwrap().qualities.len(), 32);
}

#[test]
fn the_download_arguments_are_the_ones_the_c_sharp_app_uses() {
    assert_eq!(format_selector(Some("137"), "mp4").unwrap(), "137[acodec=none]+bestaudio[ext=m4a]/137[acodec=none]+bestaudio/137");
    assert_eq!(format_selector(None, "mp4").unwrap(), "bestvideo[ext=mp4]+bestaudio[ext=m4a]/best[ext=mp4]/bestvideo+bestaudio/best");
    assert_eq!(format_selector(Some("137"), "mp3").unwrap(), "bestaudio/best");
    assert_eq!(format_selector(Some("x;y"), "mp4").unwrap_err(), "Invalid YouTube format.");

    let target = url("https://example.com/watch");
    let context = context();
    let page = PageDownload {
        url: &target,
        format: "mp4",
        quality: Some("137"),
        part: Path::new(r"C:\d\100% .syphon-part"),
        node: Path::new(r"C:\t\node.exe"),
        ffmpeg: Path::new(r"C:\t\ffmpeg.exe"),
        context: Some(&context),
        cookies: Some(Path::new("jar.txt")),
        cover: true,
        duration_range: None,
        sleep_interval: None,
        clip: None,
    };
    let args = download_args(&page).unwrap();
    let joined = args.join(" ");
    assert_eq!(&args[args.len() - 2..], ["--", "https://example.com/watch"]);
    assert!(joined.starts_with("--ignore-config --no-config-locations --no-plugin-dirs --no-remote-components --no-js-runtimes --js-runtimes node:C:\\t\\node.exe --no-cache-dir --no-playlist --socket-timeout 10"), "{joined}");
    assert!(joined.contains("--cookies jar.txt --user-agent Browser/1 --referer https://example.com/ --no-overwrites --continue --part"), "{joined}");
    assert!(joined.contains(r"--ffmpeg-location C:\t "), "{joined}");
    assert!(joined.contains(r"--output C:\d\100%% .syphon-part.yt.%(ext)s"), "{joined}");
    assert!(joined.contains("--merge-output-format mp4 --remux-video mp4"));
    assert!(!joined.contains("token=abc"));

    assert!(!joined.contains("--download-sections") && !joined.contains("--downloader-args") && !joined.contains("--format-sort"), "{joined}");
    let clip = PageDownload { clip: Some(syphon_coordinator::Clip { start: 21.0, end: 51.5 }), ..page };
    let cut = download_args(&clip).unwrap().join(" ");
    assert!(cut.contains("--format 137[acodec=none][vcodec!^=?av01]+bestaudio[ext=m4a]/"), "{cut}");
    assert!(cut.contains("--format-sort res,vcodec:h264 --download-sections *21-51.5 --force-keyframes-at-cuts --downloader-args ffmpeg_o:-c:v libx264 -threads 6 -preset veryfast -crf 23 -pix_fmt yuv420p -c:a aac -b:a 128k "), "{cut}");
    assert!(cut.contains(" -progress pipe:1 -nostats --merge-output-format mp4 --remux-video mp4 -- https://example.com/watch"), "{cut}");
    let best = download_args(&PageDownload { quality: None, ..clip }).unwrap().join(" ");
    assert!(best.contains("--format bestvideo[vcodec!^=av01]+bestaudio[ext=m4a]/") && best.contains("/best[vcodec!^=?av01] "), "{best}");

    let youtube = url("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
    let audio = download_args(&PageDownload { url: &youtube, format: "opus", context: None, cookies: None, ..page }).unwrap().join(" ");
    assert!(audio.contains("--use-extractors youtube ") && !audio.contains("--cookies") && !audio.contains("--referer"), "{audio}");
    assert!(audio.contains("--extract-audio --audio-format opus --audio-quality 192K --postprocessor-args ExtractAudio+ffmpeg_o:-c:a opus -strict experimental -ac 2"), "{audio}");
    let mp3 = download_args(&PageDownload { format: "mp3", ..page }).unwrap().join(" ");
    assert!(mp3.contains("--audio-quality 192K --embed-thumbnail --convert-thumbnails jpg"), "{mp3}");
    assert_eq!(download_output(Path::new("x.part"), "mp3"), Path::new("x.part.yt.mp3"));
}

#[test]
fn the_cookie_file_is_private_and_removed() {
    let mut context = context();
    context.cookies[1].value = r#""se,cr et""#.into();
    let jar = CookieFile::new(&context).unwrap();
    let (file, folder) = (jar.path().to_path_buf(), jar.path().parent().unwrap().to_path_buf());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "# Netscape HTTP Cookie File\n.example.com\tTRUE\t/\tTRUE\t4000000000\tkept\tsecret\nexample.com\tFALSE\t/\tTRUE\t0\thost\t\"se,cr et\"\n"
    );
    let acl = std::process::Command::new("icacls").arg(&folder).output().unwrap();
    let acl = String::from_utf8_lossy(&acl.stdout);
    let user = std::env::var("USERNAME").unwrap();
    assert_eq!(acl.matches(":(").count(), 1, "{acl}");
    assert!(acl.to_lowercase().contains(&format!("\\{}:(oi)(ci)(f)", user.to_lowercase())), "{acl}");
    drop(jar);
    assert!(!folder.exists());
}

#[test]
fn only_this_downloads_scratch_files_are_removed() {
    let dir = temp("partials");
    let part = dir.join(".a.mp4.1234.syphon-part");
    let names = [".a.mp4.1234.syphon-part.yt.mp4.part", ".a.mp4.1234.syphon-part.YT.f1", ".a.mp4.1234.syphon-part", ".a.mp4.12345.syphon-part.yt.mp4", "a.mp4"];
    for name in names {
        std::fs::write(dir.join(name), "x").unwrap();
    }
    cleanup_partials(&part).unwrap();
    let left: Vec<_> = names.iter().filter(|n| dir.join(n).exists()).collect();
    assert_eq!(left, [&names[2], &names[3], &names[4]]);
    cleanup_partials(&dir.join("gone").join("x.part")).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_inspected_with_yt_dlp() {
    let (dir, lookup) = fake("inspect", serde_json::json!({ "stdout": VIDEO.replace('\n', "") }));
    let page = url("https://youtu.be/dQw4w9WgXcQ");
    let cancel = Default::default();
    let info = inspect_page(&lookup, &page, None, &cancel).await.unwrap();
    assert_eq!(info.qualities.len(), 2);
    // The second answer comes from the minute-long cache.
    assert_eq!(inspect_page(&lookup, &page, None, &cancel).await.unwrap(), info);
    let seen = calls(&dir);
    assert_eq!(seen.len(), 1);
    let args = seen[0].join(" ");
    assert!(args.contains("--use-extractors youtube"), "{args}");
    assert!(args.ends_with("--skip-download --print %(.{id,title,artist,album,track_number,release_year,live_status,is_live,duration,availability,has_drm,formats})j -- https://www.youtube.com/watch?v=dQw4w9WgXcQ"), "{args}");

    // With a sign-in nothing is cached, and the cookie file is gone afterwards.
    let signed = context();
    let site = url("https://example.com/watch");
    inspect_page(&lookup, &site, Some(&signed), &cancel).await.unwrap();
    inspect_page(&lookup, &site, Some(&signed), &cancel).await.unwrap();
    let seen = calls(&dir);
    assert_eq!(seen.len(), 3);
    let jar = &seen[2][seen[2].iter().position(|a| a == "--cookies").unwrap() + 1];
    assert!(!Path::new(jar).exists());
    assert!(!seen[2].join(" ").contains("--use-extractors") && !seen[2].join(" ").contains("secret"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_public_video_is_found_without_a_sign_in_that_fails() {
    let refused = |text: &str| serde_json::json!({ "stderr": text, "exit": 1 });
    let site = url("https://x.com/u/status/1");
    let script = |signed: serde_json::Value| serde_json::json!({ "stdout": VIDEO.replace('\n', ""), "signed_in": signed });
    let (dir, lookup) = fake("public", script(refused("ERROR: [twitter] 1: Could not authenticate you")));
    let (info, signed) = inspect_signed(&lookup, &site, Some(&context()), &Default::default()).await.unwrap();
    assert_eq!((info.qualities.len(), signed, calls(&dir).len()), (2, false, 2));
    // A sign-in that works is kept.
    let (dir, lookup) = fake("signed", script(serde_json::Value::Null));
    assert!(inspect_signed(&lookup, &site, Some(&context()), &Default::default()).await.unwrap().1);
    assert_eq!(calls(&dir).len(), 1);
    // Trying again at once would not help a busy site, or one that suspects a robot.
    for text in ["ERROR: HTTP Error 503", "ERROR: HTTP Error 429", "ERROR: Sign in to confirm you're not a bot"] {
        let (dir, lookup) = fake("busy", script(refused(text)));
        inspect_signed(&lookup, &site, Some(&context()), &Default::default()).await.unwrap_err();
        assert_eq!(calls(&dir).len(), 1, "{text}");
    }
    // When both fail, the answer to the sign-in is the one that matters.
    let (_, lookup) = fake("private", serde_json::json!({ "stderr": "ERROR: login required", "exit": 1, "signed_in": refused("ERROR: Video unavailable") }));
    assert_eq!(inspect_signed(&lookup, &site, Some(&context()), &Default::default()).await.unwrap_err().category, "unavailable");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_inspection_gives_a_fixed_explanation() {
    let (_, lookup) = fake("refused", serde_json::json!({ "stderr": "ERROR: HTTP Error 503: secret-token", "exit": 1 }));
    let error = inspect_page(&lookup, &url("https://vimeo.com/9"), None, &Default::default()).await.unwrap_err();
    assert!(error.transient() && !error.message.contains("secret-token"), "{error:?}");
    let empty = Lookup { directory: None, base: temp("none"), fixed: Vec::new(), path: Vec::new() };
    let error = inspect_page(&empty, &url("https://vimeo.com/9"), None, &Default::default()).await.unwrap_err();
    assert_eq!(error.message, "Video page support needs yt-dlp. Run install-youtube.ps1 in the Syphon folder.");
}

fn probe_tags(file: &Path) -> serde_json::Value {
    let probe = Lookup::from_environment().find(Tool::Ffprobe).unwrap();
    let done = std::process::Command::new(probe).args(["-v", "error", "-show_entries", "format_tags", "-of", "json"]).arg(file).output().unwrap();
    serde_json::from_slice::<serde_json::Value>(&done.stdout).unwrap()["format"]["tags"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn tags_are_written_clean_and_never_fail_the_download() {
    let lookup = Lookup::from_environment();
    let dir = temp("tags");
    let file = dir.join("song.part");
    let made = std::process::Command::new(lookup.find(Tool::Ffmpeg).unwrap())
        .args(["-v", "error", "-f", "lavfi", "-i", "sine", "-t", "1", "-c:a", "libmp3lame", "-f", "mp3"])
        .arg(&file)
        .status()
        .unwrap();
    assert!(made.success());
    let tags: BTreeMap<String, String> = [("title".to_string(), "A\u{1}\u{200b}B".to_string()), ("artist".to_string(), "C".to_string())].into();
    apply_tags(&lookup, &file, Some(&tags), &Default::default()).await;
    assert_eq!((probe_tags(&file)["title"].as_str(), probe_tags(&file)["artist"].as_str()), (Some("AB"), Some("C")));
    apply_tags(&lookup, &file, None, &Default::default()).await;
    assert_eq!(probe_tags(&file)["title"], "AB");

    std::fs::write(&file, b"not audio").unwrap();
    apply_tags(&lookup, &file, Some(&tags), &Default::default()).await;
    assert_eq!(std::fs::read(&file).unwrap(), b"not audio");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn a_gif_is_fetched_as_a_small_video() {
    let target = url("https://example.com/watch");
    let page = PageDownload { url: &target, format: "gif", quality: None, part: Path::new("x.part"), node: Path::new("node.exe"), ffmpeg: Path::new("ffmpeg.exe"), context: None, cookies: None, cover: true, duration_range: None, sleep_interval: None, clip: None };
    let args = download_args(&page).unwrap().join(" ");
    assert!(args.contains(" --format bestvideo[vcodec!^=av01]/best[vcodec!^=?av01] "), "{args}");
    assert!(args.contains(" --format-sort res:480,vcodec:h264 --merge-output-format mp4 --remux-video mp4 -- "), "{args}");
    assert!(!args.contains("--extract-audio"), "{args}");
}
